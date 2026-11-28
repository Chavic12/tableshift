use sqlx::postgres::PgDatabaseError;

/// A readable message for a database error: a plain one-line summary, then (for the
/// common constraint and value errors) PostgreSQL's own wording on the following line.
pub fn describe(err: &sqlx::Error) -> String {
    let Some(pg) = err
        .as_database_error()
        .and_then(|db| db.try_downcast_ref::<PgDatabaseError>())
    else {
        return err.to_string();
    };
    let message = pg.message();
    // PostgreSQL's own message plus its DETAIL line when there is one.
    let original = match pg.detail() {
        Some(detail) => format!("{message} — {detail}"),
        None => message.to_string(),
    };

    let summary = match pg.code() {
        // foreign_key_violation
        "23503" => match pg.detail() {
            Some(detail) if detail.contains("is still referenced") => {
                let table = referencing_table(detail).unwrap_or("another table");
                let constraint = pg
                    .constraint()
                    .map(|c| format!(" (constraint {c})"))
                    .unwrap_or_default();
                return format!(
                    "Can't delete or change this row: rows in \"{table}\" still reference it.\n{detail}{constraint}"
                );
            }
            _ => "The referenced row doesn't exist.".to_string(),
        },
        // unique_violation
        "23505" => "Another row already has this value.".to_string(),
        // not_null_violation
        "23502" => match pg.column() {
            Some(column) => format!("Column \"{column}\" can't be NULL."),
            None => "A required column can't be NULL.".to_string(),
        },
        // check_violation
        "23514" => match pg.constraint() {
            Some(constraint) => format!("The value breaks the rule \"{constraint}\"."),
            None => "The value breaks a check rule.".to_string(),
        },
        // string_data_right_truncation
        "22001" => "The value is too long for its column.".to_string(),
        // invalid_text_representation
        "22P02" => "The value has the wrong format for its column type.".to_string(),
        // numeric_value_out_of_range
        "22003" => "The number is out of range for its column.".to_string(),
        // query_canceled
        "57014" => return "Query cancelled.".to_string(),
        // insufficient_privilege
        "42501" => "You don't have permission to do this.".to_string(),
        _ => return message.to_string(),
    };
    format!("{summary}\n{original}")
}

/// `Key (id)=(1) is still referenced from table "items".` → `items`.
fn referencing_table(detail: &str) -> Option<&str> {
    let start = detail.find("from table \"")? + "from table \"".len();
    let len = detail[start..].find('"')?;
    Some(&detail[start..start + len])
}
