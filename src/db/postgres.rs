use futures_util::TryStreamExt;
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, Column, Either, PgConnection, Row, ValueRef};

use super::{FilterOp, QueryOutcome, RowPage, RowView, SortOrder, TableRef};

const LIST_TABLES_SQL: &str = "\
    SELECT table_schema, table_name \
    FROM information_schema.tables \
    WHERE table_type = 'BASE TABLE' \
      AND table_schema NOT IN ('pg_catalog', 'information_schema') \
      AND table_schema NOT LIKE 'pg_toast%' \
      AND table_schema NOT LIKE 'pg_temp%' \
    ORDER BY table_schema, table_name";

/// Lists user tables (excluding system schemas), ordered by schema and name.
pub async fn list_tables(conn: &mut PgConnection) -> Result<Vec<TableRef>, sqlx::Error> {
    let rows: Vec<(String, String)> = sqlx::query_as(LIST_TABLES_SQL).fetch_all(conn).await?;
    Ok(rows
        .into_iter()
        .map(|(schema, name)| TableRef { schema, name })
        .collect())
}

const LIST_COLUMNS_SQL: &str = "\
    SELECT column_name \
    FROM information_schema.columns \
    WHERE table_schema = $1 AND table_name = $2 \
    ORDER BY ordinal_position";

/// Fetches up to `limit` rows of `table`, skipping the first `offset`.
/// Values are cast to `text` in SQL so any PostgreSQL type can be displayed.
/// `view` adds an optional filter (a bound parameter) and sort column. The primary
/// key always ends the ORDER BY, so pages stay stable even after updates move rows
/// on disk; tables without one keep server order unless a sort is chosen.
pub async fn fetch_rows(
    conn: &mut PgConnection,
    table: &TableRef,
    view: &RowView,
    limit: i64,
    offset: i64,
) -> Result<RowPage, sqlx::Error> {
    let columns: Vec<String> = sqlx::query_scalar(LIST_COLUMNS_SQL)
        .bind(&table.schema)
        .bind(&table.name)
        .fetch_all(&mut *conn)
        .await?;

    if columns.is_empty() {
        return Ok(RowPage {
            columns,
            rows: Vec::new(),
        });
    }

    let select_list = columns
        .iter()
        .map(|c| format!("{}::text", quote_ident(c)))
        .collect::<Vec<_>>()
        .join(", ");
    let info = table_columns(&mut *conn, table).await?;
    let find = |name: &str| {
        info.iter()
            .find(|c| c.name == name)
            .ok_or_else(|| sqlx::Error::ColumnNotFound(name.to_string()))
    };
    // Every column reference is qualified with the table alias: a bare name would bind
    // to the `::text` output column of the same name, comparing and sorting as text.
    let qualified = |name: &str| format!("t.{}", quote_ident(name));
    // The column as compared and sorted, and the type its filter value is cast to.
    // `bit` without a length means bit(1), so bit(n) (and each element of bit(n)[])
    // compares as `bit varying`; json has no equality or ordering operators, so it
    // compares and sorts as jsonb. jsonb cannot hold the escape `\u0000`, and casting one
    // such row would fail the whole query, so both sides replace it with `\ufffd` (the
    // replacement character) first. Trade-off: NUL then compares equal to U+FFFD, and a
    // literal backslash followed by "u0000" (`\\u0000`) reads as `\\ufffd`; every other
    // value keeps its exact, key-order and whitespace-insensitive jsonb semantics.
    // `character` without a length means char(1) and would cut the filter value to one
    // character, so char(n) values compare as `character varying` (trailing blanks of the
    // stored value are ignored, as in PostgreSQL's own char comparisons).
    let comparable = |column: &ColumnInfo| match column.base_type.as_str() {
        "bit" => (qualified(&column.name), "bit varying".to_string()),
        "character" => (qualified(&column.name), "character varying".to_string()),
        "character[]" => (
            format!("{}::character varying[]", qualified(&column.name)),
            "character varying[]".to_string(),
        ),
        "bit[]" => (
            format!("{}::bit varying[]", qualified(&column.name)),
            "bit varying[]".to_string(),
        ),
        "json" => (
            json_as_jsonb(&format!("{}::text", qualified(&column.name))),
            "jsonb".to_string(),
        ),
        _ => (qualified(&column.name), column.base_type.clone()),
    };

    // Conditions joined with AND; each value is bound as $3, $4, … in order.
    let mut values = Vec::new();
    let mut conditions = Vec::with_capacity(view.filters.len());
    for filter in &view.filters {
        let column = find(&filter.column)?;
        let col = qualified(&column.name);
        let (compared, compared_type) = comparable(column);
        let param = format!("${}", values.len() + 3);
        // Only json columns can hold \u0000; a jsonb column keeps PostgreSQL's own error.
        let cast = || match column.base_type.as_str() {
            "json" => json_as_jsonb(&param),
            _ => format!("CAST({param} AS {compared_type})"),
        };
        conditions.push(match filter.op {
            FilterOp::Equals => format!("{compared} = {}", cast()),
            FilterOp::NotEquals => format!("{compared} <> {}", cast()),
            FilterOp::GreaterThan => format!("{compared} > {}", cast()),
            FilterOp::LessThan => format!("{compared} < {}", cast()),
            FilterOp::Contains => format!("{col}::text ILIKE '%' || {param} || '%' ESCAPE E'\\\\'"),
            FilterOp::IsNull => format!("{col} IS NULL"),
            FilterOp::IsNotNull => format!("{col} IS NOT NULL"),
        });
        if filter.op.takes_value() {
            values.push(match filter.op {
                FilterOp::Contains => escape_like(&filter.value),
                _ => filter.value.clone(),
            });
        }
    }
    let where_clause = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };

    let mut order = Vec::new();
    if let Some((name, direction)) = &view.sort {
        let column = find(name)?;
        let direction = match direction {
            SortOrder::Ascending => "ASC",
            SortOrder::Descending => "DESC",
        };
        order.push(format!("{} {direction}", comparable(column).0));
    }
    order.extend(
        info.iter()
            .filter(|c| c.is_primary_key)
            .map(|c| qualified(&c.name)),
    );
    let order_by = if order.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {}", order.join(", "))
    };
    let sql = format!(
        "SELECT {select_list} FROM {} AS t{where_clause}{order_by} LIMIT $1 OFFSET $2",
        quoted_table(table)
    );

    // Audited: identifiers are escaped by `quote_ident`; values are bound parameters.
    // Type names come from the server's own `format_type`.
    let mut query = sqlx::query(AssertSqlSafe(sql)).bind(limit).bind(offset);
    for value in values {
        query = query.bind(value);
    }
    let rows = query
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(|row| {
            (0..columns.len())
                .map(|ix| row.try_get::<Option<String>, _>(ix))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(RowPage { columns, rows })
}

/// Escapes `\`, `%` and `_` so a LIKE pattern matches the text literally. The query uses
/// `ESCAPE E'\\'`, which means one backslash whatever `standard_conforming_strings` is.
fn escape_like(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// The SQL expression converting `json_text` (a json value as text) to jsonb, with the
/// escape `\u0000`, which jsonb rejects, read as `\ufffd`. E-strings keep the backslash
/// whatever `standard_conforming_strings` is.
fn json_as_jsonb(json_text: &str) -> String {
    format!("replace({json_text}, E'\\\\u0000', E'\\\\ufffd')::jsonb")
}

/// Quotes a SQL identifier so names with spaces, capitals or quotes are safe.
pub fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::quote_ident;

    #[test]
    fn quote_ident_wraps_and_escapes_double_quotes() {
        assert_eq!(quote_ident("users"), "\"users\"");
        assert_eq!(quote_ident("My Table"), "\"My Table\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    }
}

/// Runs user SQL (one or more statements) and returns at most `max_rows` rows
/// of the last statement that produced rows.
///
/// Uses the simple query protocol, where PostgreSQL sends every value as text,
/// so results of any type display without per-type decoding.
pub async fn run_query(
    conn: &mut PgConnection,
    sql: &str,
    max_rows: usize,
) -> Result<QueryOutcome, sqlx::Error> {
    let mut outcome = QueryOutcome::default();
    let mut statement_done = false;

    // Audited: this is the user's own SQL from the editor; running it is the feature.
    let mut stream = sqlx::raw_sql(AssertSqlSafe(sql.to_owned())).fetch_many(&mut *conn);
    while let Some(item) = stream.try_next().await? {
        match item {
            Either::Left(result) => {
                outcome.rows_affected += result.rows_affected();
                statement_done = true;
            }
            Either::Right(row) => {
                if statement_done {
                    // A later statement returned rows: show its result set instead.
                    outcome.page = RowPage::default();
                    outcome.truncated = false;
                    statement_done = false;
                }
                if outcome.page.columns.is_empty() {
                    outcome.page.columns =
                        row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                if outcome.page.rows.len() < max_rows {
                    outcome.page.rows.push(row_as_text(&row)?);
                } else {
                    outcome.truncated = true;
                }
            }
        }
    }
    Ok(outcome)
}

fn row_as_text(row: &PgRow) -> Result<Vec<Option<String>>, sqlx::Error> {
    (0..row.columns().len())
        .map(|ix| {
            let value = row.try_get_raw(ix)?;
            if value.is_null() {
                Ok(None)
            } else {
                value
                    .as_str()
                    .map(|v| Some(v.to_string()))
                    .map_err(sqlx::Error::Decode)
            }
        })
        .collect()
}

/// Column metadata used for editing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    /// Full type, e.g. `character varying(5)`.
    pub data_type: String,
    /// Type without its modifier, e.g. `character varying`. Values are cast to this
    /// so the column assignment (not the cast) enforces length and precision limits.
    pub base_type: String,
    pub is_primary_key: bool,
}

/// Changes to one row. `key` holds the row's current primary-key values as text,
/// in the order the key columns appear in the table; a `None` value sets NULL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowEdit {
    pub key: Vec<String>,
    pub values: Vec<(String, Option<String>)>,
}

#[derive(Debug)]
pub enum EditError {
    NoPrimaryKey,
    UnknownColumn(String),
    KeyLength {
        given: usize,
        expected: usize,
    },
    RowNotFound,
    /// An edited row was missing after this save's deletions ran, so one of them
    /// (for example through ON DELETE CASCADE) may have removed it.
    RowRemovedByDelete,
    Database(sqlx::Error),
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPrimaryKey => write!(f, "Table has no primary key; editing is disabled"),
            Self::UnknownColumn(name) => write!(f, "Unknown column \"{name}\""),
            Self::KeyLength { given, expected } => write!(
                f,
                "Row key has {given} values but the primary key has {expected} columns"
            ),
            Self::RowNotFound => write!(
                f,
                "Row no longer exists or its key changed; no changes were saved"
            ),
            Self::RowRemovedByDelete => write!(
                f,
                "Row no longer exists: a row deleted in this save may have removed it \
                 (ON DELETE CASCADE); no changes were saved"
            ),
            Self::Database(err) => write!(f, "{}", super::errors::describe(err)),
        }
    }
}

impl std::error::Error for EditError {}

impl From<sqlx::Error> for EditError {
    fn from(err: sqlx::Error) -> Self {
        Self::Database(err)
    }
}

fn quoted_table(table: &TableRef) -> String {
    format!(
        "{}.{}",
        quote_ident(&table.schema),
        quote_ident(&table.name)
    )
}

/// Columns of `table` in table order, with their SQL types (as `format_type` prints them)
/// and whether they belong to the primary key (INCLUDE columns do not).
pub async fn table_columns(
    conn: &mut PgConnection,
    table: &TableRef,
) -> Result<Vec<ColumnInfo>, sqlx::Error> {
    let rows: Vec<(String, String, String, bool)> = sqlx::query_as(
        // For a domain, `base_type` is the bottom base type under every domain level: an
        // explicit cast to a domain would apply its length limit by truncating, while
        // assigning the base value to the column checks the limit and raises an error.
        // It also has the base type's operators, which a domain over a domain lacks.
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), \
                (WITH RECURSIVE chain(oid, typtype, typbasetype) AS ( \
                     SELECT t.oid, t.typtype, t.typbasetype FROM pg_type t \
                     WHERE t.oid = a.atttypid \
                     UNION ALL \
                     SELECT t.oid, t.typtype, t.typbasetype FROM pg_type t \
                     JOIN chain c ON t.oid = c.typbasetype WHERE c.typtype = 'd') \
                 SELECT format_type(oid, NULL) FROM chain WHERE typtype <> 'd'), \
                coalesce(a.attnum = ANY((i.indkey::int2[])[0:i.indnkeyatts - 1]), false) \
         FROM pg_attribute a \
         LEFT JOIN pg_index i ON i.indrelid = a.attrelid AND i.indisprimary \
         WHERE a.attrelid = $1::regclass AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
    )
    .bind(quoted_table(table))
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(name, data_type, base_type, is_primary_key)| ColumnInfo {
            name,
            data_type,
            base_type,
            is_primary_key,
        })
        .collect())
}

/// The type a saved value is cast to before it is assigned to a column of `base_type`.
/// A bare `character` or `bit` means length 1, so the cast would truncate (or reject)
/// the value before the column could check it; their varying forms keep the full value
/// and leave the column's own length check to pad, or to raise an error.
fn assignment_type(base_type: &str) -> &str {
    match base_type {
        "character" => "character varying",
        "character[]" => "character varying[]",
        "bit" => "bit varying",
        "bit[]" => "bit varying[]",
        other => other,
    }
}

/// Apply row edits in one transaction; see [`apply_changes`].
pub async fn apply_edits(
    conn: &mut PgConnection,
    table: &TableRef,
    edits: &[RowEdit],
) -> Result<Vec<Vec<Option<String>>>, EditError> {
    let changes = TableChanges {
        updates: edits.to_vec(),
        ..Default::default()
    };
    Ok(apply_changes(conn, table, &changes).await?.updated)
}

/// A column as shown in the structure view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDetail {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    /// The default expression as PostgreSQL prints it.
    pub default: Option<String>,
    pub is_primary_key: bool,
    pub comment: Option<String>,
    /// The table and column a single-column foreign key on this column points to.
    pub references: Option<(TableRef, String)>,
    /// Some index (primary key included) covers this column.
    pub indexed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexInfo {
    pub name: String,
    /// Full `CREATE INDEX` statement from `pg_get_indexdef`.
    pub definition: String,
    pub is_unique: bool,
    pub is_primary: bool,
    /// Key columns or expressions, quoted as PostgreSQL prints them.
    pub columns: Vec<String>,
    /// Access method: btree, hash, gin, gist, …
    pub method: String,
    /// The WHERE condition of a partial index.
    pub predicate: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKeyInfo {
    pub name: String,
    /// Constraint text from `pg_get_constraintdef`, e.g. `FOREIGN KEY (a) REFERENCES t(id)`.
    pub definition: String,
    pub columns: Vec<String>,
    pub target: TableRef,
    pub target_columns: Vec<String>,
    /// ON DELETE / ON UPDATE action; `None` for the default NO ACTION.
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

/// A foreign key in another table that points to this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingKey {
    pub name: String,
    pub table: TableRef,
    pub columns: Vec<String>,
    pub target_columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableStructure {
    pub columns: Vec<ColumnDetail>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub referenced_by: Vec<IncomingKey>,
}

/// Column names of a constraint's key array (`conkey` / `confkey`) in key order.
const KEY_NAMES: &str = "ARRAY(SELECT a.attname::text FROM unnest(c.{key}) WITH ORDINALITY k(attnum, ord) \
     JOIN pg_attribute a ON a.attrelid = c.{rel} AND a.attnum = k.attnum ORDER BY k.ord)";

fn key_names(key: &str, rel: &str) -> String {
    KEY_NAMES.replace("{key}", key).replace("{rel}", rel)
}

/// ON DELETE / ON UPDATE code from pg_constraint; NO ACTION ('a') is the default.
fn referential_action(code: &str) -> Option<String> {
    match code {
        "r" => Some("RESTRICT"),
        "c" => Some("CASCADE"),
        "n" => Some("SET NULL"),
        "d" => Some("SET DEFAULT"),
        _ => None,
    }
    .map(str::to_string)
}

/// Columns, indexes, foreign keys and incoming references of `table`, read from the catalog.
// The row tuples mirror each SELECT column by column; aliases would only hide that.
#[allow(clippy::type_complexity)]
pub async fn table_structure(
    conn: &mut PgConnection,
    table: &TableRef,
) -> Result<TableStructure, sqlx::Error> {
    let relation = quoted_table(table);

    type ColumnRow = (
        String,
        String,
        bool,
        Option<String>,
        bool,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );
    let columns: Vec<ColumnRow> = sqlx::query_as(
        "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
                pg_get_expr(d.adbin, d.adrelid), \
                coalesce(a.attnum = ANY((i.indkey::int2[])[0:i.indnkeyatts - 1]), false), \
                col_description(a.attrelid, a.attnum), \
                fk.schema, fk.name, fk.column, \
                EXISTS (SELECT 1 FROM pg_index x WHERE x.indrelid = a.attrelid AND a.attnum = ANY(x.indkey::int2[])) \
         FROM pg_attribute a \
         LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
         LEFT JOIN pg_index i ON i.indrelid = a.attrelid AND i.indisprimary \
         LEFT JOIN LATERAL ( \
             SELECT rn.nspname::text AS schema, rc.relname::text AS name, ra.attname::text AS column \
             FROM pg_constraint c \
             JOIN pg_class rc ON rc.oid = c.confrelid \
             JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
             JOIN pg_attribute ra ON ra.attrelid = c.confrelid AND ra.attnum = c.confkey[1] \
             WHERE c.conrelid = a.attrelid AND c.contype = 'f' AND c.conkey = ARRAY[a.attnum] \
             ORDER BY c.conname LIMIT 1 \
         ) fk ON true \
         WHERE a.attrelid = $1::regclass AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
    )
    .bind(&relation)
    .fetch_all(&mut *conn)
    .await?;

    let indexes: Vec<(String, String, bool, bool, Vec<String>, String, Option<String>)> = sqlx::query_as(
        "SELECT c.relname::text, pg_get_indexdef(i.indexrelid), i.indisunique, i.indisprimary, \
                ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) FROM generate_series(1, i.indnkeyatts) k ORDER BY k), \
                am.amname::text, pg_get_expr(i.indpred, i.indrelid, true) \
         FROM pg_index i JOIN pg_class c ON c.oid = i.indexrelid JOIN pg_am am ON am.oid = c.relam \
         WHERE i.indrelid = $1::regclass \
         ORDER BY i.indisprimary DESC, c.relname",
    )
    .bind(&relation)
    .fetch_all(&mut *conn)
    .await?;

    let foreign_keys: Vec<(String, String, Vec<String>, String, String, Vec<String>, String, String)> = sqlx::query_as(
        AssertSqlSafe(format!(
            "SELECT c.conname::text, pg_get_constraintdef(c.oid), {}, rn.nspname::text, rc.relname::text, {}, \
                    c.confdeltype::text, c.confupdtype::text \
             FROM pg_constraint c \
             JOIN pg_class rc ON rc.oid = c.confrelid \
             JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
             WHERE c.conrelid = $1::regclass AND c.contype = 'f' ORDER BY c.conname",
            key_names("conkey", "conrelid"),
            key_names("confkey", "confrelid"),
        )),
    )
    .bind(&relation)
    .fetch_all(&mut *conn)
    .await?;

    let referenced_by: Vec<(String, String, String, Vec<String>, Vec<String>)> =
        sqlx::query_as(AssertSqlSafe(format!(
            "SELECT c.conname::text, sn.nspname::text, sc.relname::text, {}, {} \
             FROM pg_constraint c \
             JOIN pg_class sc ON sc.oid = c.conrelid \
             JOIN pg_namespace sn ON sn.oid = sc.relnamespace \
             WHERE c.confrelid = $1::regclass AND c.contype = 'f' \
             ORDER BY sn.nspname, sc.relname, c.conname",
            key_names("conkey", "conrelid"),
            key_names("confkey", "confrelid"),
        )))
        .bind(&relation)
        .fetch_all(&mut *conn)
        .await?;

    Ok(TableStructure {
        columns: columns
            .into_iter()
            .map(
                |(
                    name,
                    data_type,
                    nullable,
                    default,
                    is_primary_key,
                    comment,
                    fk_schema,
                    fk_table,
                    fk_column,
                    indexed,
                )| {
                    let references = match (fk_schema, fk_table, fk_column) {
                        (Some(schema), Some(name), Some(column)) => {
                            Some((TableRef { schema, name }, column))
                        }
                        _ => None,
                    };
                    ColumnDetail {
                        name,
                        data_type,
                        nullable,
                        default,
                        is_primary_key,
                        comment,
                        references,
                        indexed,
                    }
                },
            )
            .collect(),
        indexes: indexes
            .into_iter()
            .map(
                |(name, definition, is_unique, is_primary, columns, method, predicate)| IndexInfo {
                    name,
                    definition,
                    is_unique,
                    is_primary,
                    columns,
                    method,
                    predicate,
                },
            )
            .collect(),
        foreign_keys: foreign_keys
            .into_iter()
            .map(
                |(
                    name,
                    definition,
                    columns,
                    schema,
                    table,
                    target_columns,
                    on_delete,
                    on_update,
                )| ForeignKeyInfo {
                    name,
                    definition,
                    columns,
                    target: TableRef {
                        schema,
                        name: table,
                    },
                    target_columns,
                    on_delete: referential_action(&on_delete),
                    on_update: referential_action(&on_update),
                },
            )
            .collect(),
        referenced_by: referenced_by
            .into_iter()
            .map(
                |(name, schema, table, columns, target_columns)| IncomingKey {
                    name,
                    table: TableRef {
                        schema,
                        name: table,
                    },
                    columns,
                    target_columns,
                },
            )
            .collect(),
    })
}

/// A new row. Omitted columns take their DEFAULT; a `None` value inserts NULL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowInsert {
    pub values: Vec<(String, Option<String>)>,
}

/// Everything to save for one table, applied in one transaction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableChanges {
    pub updates: Vec<RowEdit>,
    /// Primary-key values (as text) of rows to delete.
    pub deletes: Vec<Vec<String>>,
    pub inserts: Vec<RowInsert>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangesResult {
    /// Per update, the stored values of its edited columns.
    pub updated: Vec<Vec<Option<String>>>,
    pub deleted: u64,
    /// Per insert, the whole stored row as text, in table column order.
    pub inserted: Vec<Vec<Option<String>>>,
}

/// Apply deletes, then updates, then inserts in one transaction, so an update may take
/// the key of a row deleted in the same save. Rows are located by
/// primary key and every update or delete must hit exactly one row; any failure rolls
/// everything back. Values are cast to the column type without its modifier (see
/// [`assignment_type`]), so the column assignment enforces length and precision limits
/// instead of truncating.
pub async fn apply_changes(
    conn: &mut PgConnection,
    table: &TableRef,
    changes: &TableChanges,
) -> Result<ChangesResult, EditError> {
    use sqlx::Connection as _;

    let mut tx = conn.begin().await?;
    // Read the schema inside the transaction so types and key match what we write.
    let columns = table_columns(&mut tx, table).await?;
    let keys: Vec<&ColumnInfo> = columns.iter().filter(|c| c.is_primary_key).collect();
    if keys.is_empty() {
        return Err(EditError::NoPrimaryKey);
    }
    let find = |name: &str| {
        columns
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| EditError::UnknownColumn(name.to_string()))
    };
    let check_key = |key: &[String]| {
        if key.len() == keys.len() {
            Ok(())
        } else {
            Err(EditError::KeyLength {
                given: key.len(),
                expected: keys.len(),
            })
        }
    };
    // `WHERE` matching the primary key, with parameters starting after `offset`.
    let key_condition = |offset: usize| {
        keys.iter()
            .enumerate()
            .map(|(ix, key)| {
                format!(
                    "{} = CAST(${} AS {})",
                    quote_ident(&key.name),
                    offset + ix + 1,
                    key.data_type
                )
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let target = quoted_table(table);
    let mut result = ChangesResult::default();

    // Audited for every statement below: identifiers go through `quote_ident`, type
    // names come from the server's own `format_type`, and every value is bound.
    for key in &changes.deletes {
        check_key(key)?;
        let sql = format!("DELETE FROM {target} WHERE {}", key_condition(0));
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for value in key {
            query = query.bind(value.as_str());
        }
        match query.execute(&mut *tx).await?.rows_affected() {
            1 => result.deleted += 1,
            _ => return Err(EditError::RowNotFound),
        }
    }

    for edit in &changes.updates {
        check_key(&edit.key)?;
        if edit.values.is_empty() {
            result.updated.push(Vec::new());
            continue;
        }
        let mut sets = Vec::with_capacity(edit.values.len());
        let mut returning = Vec::with_capacity(edit.values.len());
        for (ix, (name, _)) in edit.values.iter().enumerate() {
            let column = find(name)?;
            let ident = quote_ident(&column.name);
            sets.push(format!(
                "{ident} = CAST(${} AS {})",
                ix + 1,
                assignment_type(&column.base_type)
            ));
            returning.push(format!("{ident}::text"));
        }
        let sql = format!(
            "UPDATE {target} SET {} WHERE {} RETURNING {}",
            sets.join(", "),
            key_condition(edit.values.len()),
            returning.join(", "),
        );
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for (_, value) in &edit.values {
            query = query.bind(value.as_deref());
        }
        for value in &edit.key {
            query = query.bind(value.as_str());
        }
        // Dropping `tx` on an early return rolls every change back.
        let rows = query.fetch_all(&mut *tx).await?;
        let [row] = rows.as_slice() else {
            return Err(if changes.deletes.is_empty() {
                EditError::RowNotFound
            } else {
                EditError::RowRemovedByDelete
            });
        };
        let values = (0..edit.values.len())
            .map(|ix| row.try_get::<Option<String>, _>(ix))
            .collect::<Result<_, _>>()?;
        result.updated.push(values);
    }

    let returning_all = columns
        .iter()
        .map(|c| format!("{}::text", quote_ident(&c.name)))
        .collect::<Vec<_>>()
        .join(", ");
    for insert in &changes.inserts {
        let sql = if insert.values.is_empty() {
            format!("INSERT INTO {target} DEFAULT VALUES RETURNING {returning_all}")
        } else {
            let mut names = Vec::with_capacity(insert.values.len());
            let mut params = Vec::with_capacity(insert.values.len());
            for (ix, (name, _)) in insert.values.iter().enumerate() {
                let column = find(name)?;
                names.push(quote_ident(&column.name));
                params.push(format!(
                    "CAST(${} AS {})",
                    ix + 1,
                    assignment_type(&column.base_type)
                ));
            }
            format!(
                "INSERT INTO {target} ({}) VALUES ({}) RETURNING {returning_all}",
                names.join(", "),
                params.join(", ")
            )
        };
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for (_, value) in &insert.values {
            query = query.bind(value.as_deref());
        }
        let row = query.fetch_one(&mut *tx).await?;
        let values = (0..columns.len())
            .map(|ix| row.try_get::<Option<String>, _>(ix))
            .collect::<Result<_, _>>()?;
        result.inserted.push(values);
    }

    tx.commit().await?;
    Ok(result)
}

/// Write every row of `table` under `view` (filter and sort) as CSV, reading it from
/// the server `page_size` rows at a time. Returns the number of rows written.
pub async fn export_table_csv<W: std::io::Write>(
    conn: &mut PgConnection,
    table: &TableRef,
    view: &RowView,
    page_size: i64,
    out: &mut W,
) -> Result<u64, String> {
    let io_error = |err: std::io::Error| format!("cannot write the file: {err}");
    let mut offset = 0;
    loop {
        let page = fetch_rows(conn, table, view, page_size, offset)
            .await
            .map_err(|err| super::errors::describe(&err))?;
        if offset == 0 {
            crate::export::write_header(out, &page.columns).map_err(io_error)?;
        }
        for row in &page.rows {
            crate::export::write_row(out, row.iter().map(|v| v.as_deref())).map_err(io_error)?;
        }
        offset += page.rows.len() as i64;
        if (page.rows.len() as i64) < page_size {
            break;
        }
    }
    out.flush().map_err(io_error)?;
    Ok(offset as u64)
}

/// Like `export_table_csv`, as a JSON array of objects typed by the table's column types.
pub async fn export_table_json<W: std::io::Write>(
    conn: &mut PgConnection,
    table: &TableRef,
    view: &RowView,
    page_size: i64,
    out: &mut W,
) -> Result<u64, String> {
    let io_error = |err: std::io::Error| format!("cannot write the file: {err}");
    let info = table_columns(conn, table)
        .await
        .map_err(|err| super::errors::describe(&err))?;
    let mut json = crate::export::JsonRows::begin(out).map_err(io_error)?;
    let mut offset = 0;
    loop {
        let page = fetch_rows(conn, table, view, page_size, offset)
            .await
            .map_err(|err| super::errors::describe(&err))?;
        let types: Vec<Option<String>> = page
            .columns
            .iter()
            .map(|name| {
                info.iter()
                    .find(|c| c.name == *name)
                    .map(|c| c.data_type.clone())
            })
            .collect();
        json.rows(out, &page.columns, &types, &page.rows)
            .map_err(io_error)?;
        offset += page.rows.len() as i64;
        if (page.rows.len() as i64) < page_size {
            break;
        }
    }
    let written = json.finish(out).map_err(io_error)?;
    out.flush().map_err(io_error)?;
    Ok(written)
}

/// Every (schema, table, column) of user tables and views, for autocompletion.
/// Same schemas as `list_tables`; columns in table order.
pub async fn schema_columns(
    conn: &mut PgConnection,
) -> Result<Vec<(String, String, String)>, sqlx::Error> {
    sqlx::query_as(
        "SELECT table_schema::text, table_name::text, column_name::text \
         FROM information_schema.columns \
         WHERE table_schema NOT IN ('pg_catalog', 'information_schema') \
           AND table_schema NOT LIKE 'pg_toast%' AND table_schema NOT LIKE 'pg_temp%' \
         ORDER BY table_schema, table_name, ordinal_position",
    )
    .fetch_all(conn)
    .await
}

/// Run editor SQL like [`run_query`], stopping it early if `cancel` fires.
///
/// Cancelling sends `pg_cancel_backend` from a second connection. The query's own
/// connection stays checked out until that request has been sent and the query has
/// returned, so the backend cannot have moved on to another caller's statement: a
/// cancel that arrives after the query finished hits an idle backend and does nothing.
/// Dropping the sender without sending does not cancel.
pub async fn run_query_cancellable(
    pool: &sqlx::PgPool,
    sql: &str,
    max_rows: usize,
    cancel: tokio::sync::oneshot::Receiver<()>,
) -> Result<QueryOutcome, sqlx::Error> {
    let mut conn = pool.acquire().await?;
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await?;

    let query = run_query(&mut conn, sql, max_rows);
    tokio::pin!(query);
    tokio::select! {
        result = &mut query => result,
        Ok(()) = cancel => {
            // A failed cancel request just lets the query run to completion.
            let _ = async {
                let mut other = pool.acquire().await?;
                sqlx::query("SELECT pg_cancel_backend($1)").bind(pid).execute(&mut *other).await
            }
            .await;
            query.await
        }
    }
}

/// The planner's row estimate for `table` (`pg_class.reltuples`): instant on any size,
/// refreshed by ANALYZE and autovacuum. `None` when the table has never been analyzed.
pub async fn estimated_row_count(
    conn: &mut PgConnection,
    table: &TableRef,
) -> Result<Option<i64>, sqlx::Error> {
    let estimate: f32 =
        sqlx::query_scalar("SELECT reltuples FROM pg_class WHERE oid = $1::regclass")
            .bind(quoted_table(table))
            .fetch_one(conn)
            .await?;
    Ok((estimate >= 0.0).then_some(estimate.round() as i64))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableDetails {
    pub total_size: String,
    pub data_size: String,
    pub index_size: String,
    pub comment: Option<String>,
}

/// Sizes (as `pg_size_pretty` prints them) and the table comment, for the details panel
/// when no row is selected. `data_size` is the table itself; `index_size` all its indexes.
pub async fn table_details(
    conn: &mut PgConnection,
    table: &TableRef,
) -> Result<TableDetails, sqlx::Error> {
    let (total_size, data_size, index_size, comment): (String, String, String, Option<String>) = sqlx::query_as(
        "SELECT pg_size_pretty(pg_total_relation_size(c.oid)), pg_size_pretty(pg_relation_size(c.oid)), \
                pg_size_pretty(pg_indexes_size(c.oid)), obj_description(c.oid, 'pg_class') \
         FROM pg_class c WHERE c.oid = $1::regclass",
    )
    .bind(quoted_table(table))
    .fetch_one(conn)
    .await?;
    Ok(TableDetails {
        total_size,
        data_size,
        index_size,
        comment,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKeyLink {
    pub columns: Vec<String>,
    pub referenced: TableRef,
    pub referenced_columns: Vec<String>,
}

/// Foreign keys of `table` with their column pairs in key order, sorted by constraint name.
pub async fn foreign_key_links(
    conn: &mut PgConnection,
    table: &TableRef,
) -> Result<Vec<ForeignKeyLink>, sqlx::Error> {
    let rows: Vec<(Vec<String>, String, String, Vec<String>)> = sqlx::query_as(
        "SELECT \
            ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY k(attnum, ord) \
                  JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.attnum ORDER BY k.ord), \
            rn.nspname::text, rc.relname::text, \
            ARRAY(SELECT a.attname::text FROM unnest(c.confkey) WITH ORDINALITY k(attnum, ord) \
                  JOIN pg_attribute a ON a.attrelid = c.confrelid AND a.attnum = k.attnum ORDER BY k.ord) \
         FROM pg_constraint c \
         JOIN pg_class rc ON rc.oid = c.confrelid \
         JOIN pg_namespace rn ON rn.oid = rc.relnamespace \
         WHERE c.conrelid = $1::regclass AND c.contype = 'f' \
         ORDER BY c.conname",
    )
    .bind(quoted_table(table))
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(columns, schema, name, referenced_columns)| ForeignKeyLink {
                columns,
                referenced: TableRef { schema, name },
                referenced_columns,
            },
        )
        .collect())
}

/// Run `EXPLAIN (ANALYZE, FORMAT JSON)` for one statement inside a transaction that is
/// always rolled back: ANALYZE executes the statement, and an INSERT, UPDATE or DELETE
/// must not keep its changes.
pub async fn explain_query(
    conn: &mut PgConnection,
    sql: &str,
) -> Result<crate::explain::Explain, String> {
    use sqlx::Connection as _;
    // Several statements would run as one batch, and a COMMIT among them would end the
    // transaction that keeps EXPLAIN ANALYZE from changing anything.
    if crate::statements::statement_ranges(sql).len() > 1 {
        return Err("EXPLAIN runs one statement at a time: select just one".into());
    }
    let statement = sql.trim().trim_end_matches(';').trim_end();
    let mut tx = conn
        .begin()
        .await
        .map_err(|err| super::errors::describe(&err))?;
    // Audited: the user's own statement, run on their behalf, as for the SQL editor.
    let rows = sqlx::raw_sql(AssertSqlSafe(format!(
        "EXPLAIN (ANALYZE, FORMAT JSON) {statement}"
    )))
    .fetch_all(&mut *tx)
    .await
    .map_err(|err| super::errors::describe(&err));
    // Roll back explicitly before reporting anything.
    tx.rollback()
        .await
        .map_err(|err| super::errors::describe(&err))?;
    let rows = rows?;
    let json = rows
        .first()
        .and_then(|row| {
            row.try_get_raw(0)
                .ok()
                .and_then(|raw| raw.as_str().ok().map(str::to_string))
        })
        .ok_or("EXPLAIN returned no plan")?;
    crate::explain::parse_plan(&json)
}

/// Load CSV rows (without the header) into `columns` of `table` with COPY, in one
/// transaction: a bad row imports nothing. Unquoted empty fields are NULL and `""` is
/// empty text, matching the exporter. Returns the number of rows.
pub async fn import_csv(
    conn: &mut PgConnection,
    table: &TableRef,
    columns: &[String],
    data: &[u8],
) -> Result<u64, String> {
    use sqlx::Connection as _;
    // COPY errors carry the failing line in their context ("COPY people, line 2, …").
    let describe = |err: sqlx::Error| {
        let context = err
            .as_database_error()
            .and_then(|db| db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>())
            .and_then(|pg| pg.r#where().map(str::to_string));
        let message = super::errors::describe(&err);
        match context {
            Some(context) => format!("{message}\n{context}"),
            None => message,
        }
    };
    let names: Vec<String> = columns.iter().map(|c| quote_ident(c)).collect();
    let statement = format!(
        "COPY {} ({}) FROM STDIN WITH (FORMAT csv)",
        quoted_table(table),
        names.join(", ")
    );

    let mut tx = conn.begin().await.map_err(describe)?;
    let count = {
        let mut copy = tx.copy_in_raw(&statement).await.map_err(describe)?;
        if let Err(err) = copy.send(data).await {
            let _ = copy.abort("send failed").await;
            return Err(describe(err));
        }
        copy.finish().await.map_err(describe)?
    };
    tx.commit().await.map_err(describe)?;
    Ok(count)
}
