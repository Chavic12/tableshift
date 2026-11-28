//! Readable SQL for the editor's Format command.

use sqlformat::{Dialect, FormatOptions, Indent, QueryParams, format};

/// Keywords in upper case, one clause per line, two-space indent, a blank line between
/// statements. String literals, quoted identifiers and comments are kept as written.
/// Blank input is returned unchanged.
pub fn format_sql(sql: &str) -> String {
    if sql.trim().is_empty() {
        return sql.to_string();
    }
    let options = FormatOptions {
        indent: Indent::Spaces(2),
        uppercase: Some(true),
        lines_between_queries: 2,
        dialect: Dialect::PostgreSql,
        ..FormatOptions::default()
    };
    format(sql, &QueryParams::None, &options)
}
