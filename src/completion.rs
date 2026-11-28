//! SQL autocompletion from the connected database's schema. Pure text analysis: no
//! parser, just enough to find the word being typed and the tables the query names.

use std::collections::{BTreeMap, BTreeSet};

/// Keywords offered by prefix. Deliberately short, so table and column names dominate.
const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS",
    "IN",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "FULL",
    "OUTER",
    "ON",
    "AS",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "DISTINCT",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "ALTER",
    "DROP",
    "INDEX",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DEFAULT",
    "RETURNING",
    "WITH",
    "UNION",
    "ALL",
    "EXISTS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "ASC",
    "DESC",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "TRUE",
    "FALSE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "EXPLAIN",
    "ANALYZE",
];

/// Words after which the next word names a table.
const TABLE_INTRODUCERS: &[&str] = &["FROM", "JOIN", "UPDATE", "INTO"];

/// Cap on suggestions shown at once.
const MAX_SUGGESTIONS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Column,
    Table,
    Keyword,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub kind: SuggestionKind,
    /// Shown next to the label, e.g. the column's table.
    pub detail: String,
}

/// Tables and their columns, as read from the catalog.
#[derive(Debug, Clone, Default)]
pub struct SchemaIndex {
    /// Keyed by (schema, table); columns in catalog order.
    tables: BTreeMap<(String, String), Vec<String>>,
}

impl SchemaIndex {
    /// From (schema, table, column) triples.
    pub fn new(columns: Vec<(String, String, String)>) -> Self {
        let mut tables: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        for (schema, table, column) in columns {
            tables.entry((schema, table)).or_default().push(column);
        }
        Self { tables }
    }

    /// `customers` for the public schema, `analytics.page_views` otherwise.
    fn label(schema: &str, table: &str) -> String {
        if schema == "public" {
            table.to_string()
        } else {
            format!("{schema}.{table}")
        }
    }

    /// Columns of the table named `name` (`table` or `schema.table`, any case).
    fn columns_of(&self, name: &str) -> Option<(&str, &[String])> {
        let name = name.to_lowercase();
        self.tables.iter().find_map(|((schema, table), columns)| {
            let matches =
                table.to_lowercase() == name || format!("{schema}.{table}").to_lowercase() == name;
            matches.then_some((table.as_str(), columns.as_slice()))
        })
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Byte offset where the identifier ending at `offset` starts.
pub fn word_start(text: &str, offset: usize) -> usize {
    text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word_char(*c))
        .last()
        .map_or(offset, |(ix, _)| ix)
}

/// Whether `offset` sits inside a single-quoted string literal.
fn inside_string(text: &str, offset: usize) -> bool {
    // Doubled quotes ('') toggle twice, so counting parity handles escapes.
    text[..offset].chars().filter(|c| *c == '\'').count() % 2 == 1
}

/// Words of the query outside string literals, with quotes stripped from identifiers.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut in_string = false;
    for c in text.chars() {
        if c == '\'' {
            in_string = !in_string;
        }
        if in_string {
            continue;
        }
        if is_word_char(c) || c == '.' {
            current.push(c);
        } else if c != '"' && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Tables named after FROM/JOIN/UPDATE/INTO, and the alias each may have:
/// `FROM orders o` and `JOIN customers AS c` map `o` → orders and `c` → customers.
fn referenced_tables(text: &str) -> Vec<(String, Option<String>)> {
    let words = words(text);
    let is_keyword = |w: &str| KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(w));
    let mut found = Vec::new();
    for (ix, word) in words.iter().enumerate() {
        if !TABLE_INTRODUCERS
            .iter()
            .any(|k| k.eq_ignore_ascii_case(word))
        {
            continue;
        }
        let Some(table) = words.get(ix + 1).filter(|w| !is_keyword(w)) else {
            continue;
        };
        let mut alias = words.get(ix + 2);
        if alias.is_some_and(|w| w.eq_ignore_ascii_case("AS")) {
            alias = words.get(ix + 3);
        }
        let alias = alias
            .filter(|w| !is_keyword(w) && !w.contains('.'))
            .cloned();
        found.push((table.clone(), alias));
    }
    found
}

/// Suggestions for the word ending at `offset` (a byte offset into `sql`): columns of
/// the tables the query names, then tables, then keywords, each group sorted. After
/// `name.` only that table's (or alias's) columns are offered.
pub fn suggest(index: &SchemaIndex, sql: &str, offset: usize) -> Vec<Suggestion> {
    let offset = offset.min(sql.len());
    if !sql.is_char_boundary(offset) || inside_string(sql, offset) {
        return Vec::new();
    }
    let start = word_start(sql, offset);
    let prefix = &sql[start..offset];
    let starts = |candidate: &str| candidate.to_lowercase().starts_with(&prefix.to_lowercase());
    let referenced = referenced_tables(sql);

    // `qualifier.prefix`: columns of that table or alias only.
    if sql[..start].ends_with('.') {
        let before_dot = &sql[..start - 1];
        let qualifier = before_dot[word_start(before_dot, before_dot.len())..].to_string();
        let table = referenced
            .iter()
            .find(|(_, alias)| {
                alias
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(&qualifier))
            })
            .map(|(table, _)| table.clone())
            .unwrap_or(qualifier);
        let Some((table, columns)) = index.columns_of(&table) else {
            return Vec::new();
        };
        let mut names: Vec<&String> = columns.iter().filter(|c| starts(c)).collect();
        names.sort();
        return names
            .into_iter()
            .map(|c| Suggestion {
                label: c.clone(),
                kind: SuggestionKind::Column,
                detail: table.to_string(),
            })
            .take(MAX_SUGGESTIONS)
            .collect();
    }

    if prefix.is_empty() {
        return Vec::new();
    }

    let mut columns = BTreeSet::new();
    for (table, _) in &referenced {
        if let Some((table, names)) = index.columns_of(table) {
            for column in names.iter().filter(|c| starts(c)) {
                columns.insert((column.clone(), table.to_string()));
            }
        }
    }
    let tables: BTreeSet<(String, String)> = index
        .tables
        .keys()
        .filter(|(_, table)| starts(table))
        .map(|(schema, table)| (SchemaIndex::label(schema, table), schema.clone()))
        .collect();
    // Keywords follow the case the user is typing in.
    let lowercase = prefix.chars().all(|c| !c.is_uppercase());
    let keywords = KEYWORDS
        .iter()
        .filter(|k| starts(k))
        .map(|k| {
            if lowercase {
                k.to_lowercase()
            } else {
                k.to_string()
            }
        })
        .collect::<BTreeSet<_>>();

    columns
        .into_iter()
        .map(|(label, table)| Suggestion {
            label,
            kind: SuggestionKind::Column,
            detail: table,
        })
        .chain(tables.into_iter().map(|(label, schema)| Suggestion {
            label,
            kind: SuggestionKind::Table,
            detail: schema,
        }))
        .chain(keywords.into_iter().map(|label| Suggestion {
            label,
            kind: SuggestionKind::Keyword,
            detail: "keyword".into(),
        }))
        // An exact match of what is already typed adds nothing.
        .filter(|s| s.label != prefix)
        .take(MAX_SUGGESTIONS)
        .collect()
}

/// Whether `sql` has a statement starting with CREATE, ALTER or DROP, ignoring comments
/// and string literals. Used to refresh the table list and autocompletion after a query.
pub fn changes_schema(sql: &str) -> bool {
    // Blank out comments and strings so their words are not mistaken for statements.
    let mut code = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '-' if chars.peek() == Some(&'-') => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                code.push(' ');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = ' ';
                for c in chars.by_ref() {
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
                code.push(' ');
            }
            '\'' => {
                // A doubled quote inside a literal closes and reopens it, which is harmless here.
                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }
                }
                code.push(' ');
            }
            _ => code.push(c),
        }
    }
    code.split(';').any(|statement| {
        let first = statement.split_whitespace().next().unwrap_or_default();
        ["CREATE", "ALTER", "DROP"]
            .iter()
            .any(|k| k.eq_ignore_ascii_case(first))
    })
}
