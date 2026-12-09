//! Splitting editor SQL into statements, for "run the statement under the cursor".
//!
//! A `;` ends a statement unless it is inside a string ('…'), a quoted identifier ("…"),
//! a comment (-- … or /* … */) or a dollar-quoted body ($$ … $$, $tag$ … $tag$).
//! Ranges are byte offsets; every delimiter is ASCII, so they always fall on UTF-8
//! character boundaries.

use std::ops::Range;

/// Whether `b` can continue an identifier. Bytes of non-ASCII characters count, as in
/// PostgreSQL's lexer, so `año$x` is one identifier.
pub(crate) fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// Byte offset just past a dollar-quote opener at `i` (`$tag$`), with the tag text.
fn dollar_tag(bytes: &[u8], i: usize) -> Option<(usize, &[u8])> {
    if bytes.get(i) != Some(&b'$') {
        return None;
    }
    // A `$` inside an identifier (`foo$bar`, `año$x`) does not open a dollar quote.
    if i > 0 && (is_ident_byte(bytes[i - 1]) || bytes[i - 1] == b'$') {
        return None;
    }
    let mut j = i + 1;
    while let Some(&b) = bytes.get(j) {
        if b == b'$' {
            return Some((j + 1, &bytes[i..=j]));
        }
        // `$1` is a parameter, not a tag: tags cannot start with a digit.
        let valid = b == b'_' || b.is_ascii_alphabetic() || (j > i + 1 && b.is_ascii_digit());
        if !valid {
            return None;
        }
        j += 1;
    }
    None
}

/// Whether the `'` at `i` opens an escape string: `E'…'`, where the `E` is not the end
/// of a longer word.
fn is_escape_string(bytes: &[u8], i: usize) -> bool {
    i >= 1 && matches!(bytes[i - 1], b'e' | b'E') && (i < 2 || !is_ident_byte(bytes[i - 2]))
}

/// Index just past the end of the quoted/commented/dollar-quoted run starting at `i`,
/// or `None` if `i` does not start one.
pub(crate) fn skip_special(bytes: &[u8], i: usize) -> Option<usize> {
    let find = |from: usize, needle: &[u8]| {
        bytes[from..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|p| from + p + needle.len())
    };
    match bytes[i] {
        b'-' if bytes.get(i + 1) == Some(&b'-') => Some(
            bytes[i..]
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |p| i + p),
        ),
        b'/' if bytes.get(i + 1) == Some(&b'*') => {
            // Block comments nest in PostgreSQL: /* a /* b */ c */ is one comment.
            let (mut depth, mut j) = (1, i + 2);
            while j < bytes.len() {
                if bytes[j..].starts_with(b"/*") {
                    depth += 1;
                    j += 2;
                } else if bytes[j..].starts_with(b"*/") {
                    depth -= 1;
                    j += 2;
                    if depth == 0 {
                        return Some(j);
                    }
                } else {
                    j += 1;
                }
            }
            Some(bytes.len())
        }
        b'\'' if is_escape_string(bytes, i) => {
            // E'…': a backslash escapes the next character, so \' does not close it.
            let mut j = i + 1;
            while j < bytes.len() {
                match bytes[j] {
                    b'\\' => j += 2,
                    b'\'' if bytes.get(j + 1) == Some(&b'\'') => j += 2,
                    b'\'' => return Some(j + 1),
                    _ => j += 1,
                }
            }
            Some(bytes.len())
        }
        quote @ (b'\'' | b'"') => {
            // A doubled quote inside closes and reopens the run, which ends in the same place.
            Some(
                bytes[i + 1..]
                    .iter()
                    .position(|&b| b == quote)
                    .map_or(bytes.len(), |p| i + 1 + p + 1),
            )
        }
        b'$' => {
            let (body, tag) = dollar_tag(bytes, i)?;
            Some(find(body, tag).unwrap_or(bytes.len()))
        }
        _ => None,
    }
}

/// Whether `chunk` holds anything besides whitespace, comments and semicolons.
fn has_code(chunk: &str) -> bool {
    let bytes = chunk.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let comment = (bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-'))
            || (bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*'));
        if comment {
            i = skip_special(bytes, i).unwrap_or(bytes.len());
        } else if bytes[i] == b';' {
            i += 1;
        } else {
            // Whitespace as `str::trim` sees it, including non-ASCII (e.g. U+00A0), so a
            // chunk counted as code always has something left after trimming.
            match chunk[i..].chars().next() {
                Some(c) if c.is_whitespace() => i += c.len_utf8(),
                _ => return true,
            }
        }
    }
    false
}

/// Each statement's byte range, trimmed of surrounding whitespace and including its `;`.
/// Chunks with only whitespace or comments are skipped.
pub fn statement_ranges(sql: &str) -> Vec<Range<usize>> {
    let bytes = sql.as_bytes();
    let mut ranges = Vec::new();
    let mut push = |start: usize, end: usize| {
        let chunk = &sql[start..end];
        if has_code(chunk) {
            let lead = chunk.len() - chunk.trim_start().len();
            let trail = chunk.len() - chunk.trim_end().len();
            if lead + trail < chunk.len() {
                ranges.push(start + lead..end - trail);
            }
        }
    };
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        if let Some(next) = skip_special(bytes, i) {
            i = next;
        } else if bytes[i] == b';' {
            push(start, i + 1);
            start = i + 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    push(start, bytes.len());
    ranges
}

/// The statement to run for a cursor at byte `cursor`: the last one starting at or
/// before it (so a cursor after a `;` or on the blank line below still picks that
/// statement), or the first one when the cursor is before all of them.
/// Returns its index and byte range.
pub fn statement_at(sql: &str, cursor: usize) -> Option<(usize, Range<usize>)> {
    let ranges = statement_ranges(sql);
    let ix = ranges.iter().rposition(|r| r.start <= cursor).unwrap_or(0);
    ranges.into_iter().nth(ix).map(|r| (ix, r))
}
