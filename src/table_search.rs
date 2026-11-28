//! Ranking tables for ⌘P quick open.
//!
//! A table matches when the query appears, ignoring case, in its name or in
//! `schema.name` (the same rule the palette uses to filter). Matches are ordered
//! by how well they fit: exact name, then name prefix, then the start of a word
//! inside the name (after `_` or `.`), then anywhere; ties go to the shorter name,
//! then alphabetically.

use crate::db::TableRef;

/// How well `query` (lowercase) fits `text`: 0 exact, 1 prefix, 2 word start, 3 anywhere.
fn fit(text: &str, query: &str) -> Option<u8> {
    let text = text.to_lowercase();
    if text == query {
        return Some(0);
    }
    if text.starts_with(query) {
        return Some(1);
    }
    let word_start = text
        .match_indices(query)
        .any(|(at, _)| matches!(text.as_bytes()[at - 1], b'_' | b'.'));
    if word_start {
        return Some(2);
    }
    text.contains(query).then_some(3)
}

/// Indexes into `tables` of the matches for `query`, best first. An empty query
/// lists every table by `schema.name`.
pub fn rank_tables(tables: &[TableRef], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let mut ranked: Vec<(u8, usize, String, usize)> = tables
        .iter()
        .enumerate()
        .filter_map(|(ix, table)| {
            let full = format!("{}.{}", table.schema, table.name);
            let tier = if query.is_empty() {
                Some(0)
            } else {
                match (fit(&table.name, &query), fit(&full, &query)) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                }
            }?;
            let length = if query.is_empty() {
                0
            } else {
                table.name.len()
            };
            Some((tier, length, full.to_lowercase(), ix))
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(.., ix)| ix).collect()
}
