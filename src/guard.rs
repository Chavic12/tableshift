//! What needs a confirmation on a staging or production connection: SQL that changes
//! data or schema, and a summary of the table changes about to be saved.
//!
//! Detection reads the SQL text, so a function with side effects called from a SELECT
//! (`SELECT setval(…)`, `SELECT dblink_exec(…)`) is not recognized as a write.

use crate::statements::{is_ident_byte, skip_special, statement_ranges};

/// Longest statement text shown in a confirmation dialog.
const MAX_SHOWN: usize = 200;

/// Words that start a statement that only reads (or only changes the session).
/// A PREPARE or DECLARE of a write is still caught by the `WRITES` scan.
const READ_FIRST: &[&str] = &[
    "select", "with", "show", "table", "values", "explain", "set", "reset", "begin", "start",
    "commit", "rollback", "end", "listen", "unlisten", "declare", "fetch", "move", "close",
    "prepare",
];

/// Words that write wherever they appear: in a CTE, after EXPLAIN ANALYZE, …
const WRITES: &[&str] = &["insert", "update", "delete", "merge", "truncate"];

/// Lowercase words of `sql` outside strings, quoted identifiers, comments and
/// dollar-quoted bodies.
fn code_words(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let (mut words, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        if let Some(next) = skip_special(bytes, i) {
            i = next;
        } else if is_ident_byte(bytes[i]) && !bytes[i].is_ascii_digit() {
            // Non-ASCII letters are identifier characters too, so `pequeñinto` is one
            // word, not `into`; the word ends on an ASCII byte, a char boundary.
            let start = i;
            while i < bytes.len() && is_ident_byte(bytes[i]) {
                i += 1;
            }
            words.push(sql[start..i].to_ascii_lowercase());
        } else {
            i += 1;
        }
    }
    words
}

fn modifies(statement: &str) -> bool {
    let words = code_words(statement);
    let Some(first) = words.first() else {
        return false;
    };
    // COPY … TO STDOUT only reads; COPY FROM writes a table and COPY TO a file or
    // PROGRAM writes on the server.
    if first == "copy" {
        if !words.windows(2).any(|pair| pair == ["to", "stdout"]) {
            return true;
        }
    } else if !READ_FIRST.contains(&first.as_str()) {
        return true;
    }
    // SELECT … INTO new_table creates a table (also after a CTE).
    if words.iter().any(|w| w == "into") {
        return true;
    }
    // Plain EXPLAIN only plans; EXPLAIN ANALYZE runs the statement.
    if first == "explain" && !words.iter().any(|w| w == "analyze" || w == "analyse") {
        return false;
    }
    words.iter().enumerate().any(|(ix, word)| {
        // SELECT … FOR UPDATE / FOR NO KEY UPDATE locks rows but changes nothing.
        let before = |n: usize| ix.checked_sub(n).map(|at| words[at].as_str());
        let row_lock = word == "update"
            && (before(1) == Some("for")
                || (before(1) == Some("key")
                    && before(2) == Some("no")
                    && before(3) == Some("for")));
        WRITES.contains(&word.as_str()) && !row_lock
    })
}

/// The first statement of `sql` that changes data or schema, shortened for a dialog,
/// plus how many more follow; `None` when every statement only reads.
pub fn modifying_statement(sql: &str) -> Option<String> {
    let writes: Vec<_> = statement_ranges(sql)
        .into_iter()
        .filter(|range| modifies(&sql[range.clone()]))
        .collect();
    let first = writes.first()?;
    let text = sql[first.clone()].trim_end_matches(';').trim();
    let mut shown = if text.chars().count() > MAX_SHOWN {
        format!("{}…", text.chars().take(MAX_SHOWN).collect::<String>())
    } else {
        text.to_string()
    };
    match writes.len() - 1 {
        0 => {}
        1 => shown.push_str("\n(and 1 more statement that changes data or schema)"),
        more => shown.push_str(&format!(
            "\n(and {more} more statements that change data or schema)"
        )),
    }
    Some(shown)
}

/// "2 updated, 1 inserted and 3 deleted rows in stock."
pub fn save_summary(updated: usize, inserted: usize, deleted: usize, table: &str) -> String {
    let parts: Vec<(usize, &str)> = [
        (updated, "updated"),
        (inserted, "inserted"),
        (deleted, "deleted"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .collect();
    let mut text = String::new();
    for (ix, (count, kind)) in parts.iter().enumerate() {
        if ix > 0 {
            text.push_str(if ix + 1 == parts.len() { " and " } else { ", " });
        }
        text.push_str(&format!("{count} {kind}"));
    }
    let noun = if parts.len() == 1 && parts[0].0 == 1 {
        "row"
    } else {
        "rows"
    };
    format!("{text} {noun} in {table}.")
}
