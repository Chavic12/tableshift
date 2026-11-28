//! CSV output (RFC 4180, CRLF line endings, UTF-8 with a byte order mark).

use std::io::{self, Write};

/// The UTF-8 byte order mark; without it Excel misreads accented characters.
pub const UTF8_BOM: &str = "\u{feff}";

/// One CSV field. NULL becomes an empty field and empty text becomes `""`, so the two
/// stay distinguishable. Fields with separators, quotes, line breaks or edge spaces
/// are quoted, with inner quotes doubled.
pub fn csv_field(value: Option<&str>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let needs_quotes = value.is_empty()
        || value.contains([',', '"', '\n', '\r'])
        || value.starts_with(' ')
        || value.ends_with(' ');
    if needs_quotes {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

pub fn write_header<W: Write>(out: &mut W, columns: &[String]) -> io::Result<()> {
    out.write_all(UTF8_BOM.as_bytes())?;
    write_row(out, columns.iter().map(|c| Some(c.as_str())))
}

pub fn write_row<'a, W: Write>(
    out: &mut W,
    values: impl IntoIterator<Item = Option<&'a str>>,
) -> io::Result<()> {
    let line: Vec<String> = values.into_iter().map(csv_field).collect();
    out.write_all(line.join(",").as_bytes())?;
    out.write_all(b"\r\n")
}

/// Header plus rows already in memory (e.g. query results).
pub fn write_csv<W: Write>(
    out: &mut W,
    columns: &[String],
    rows: &[Vec<Option<String>>],
) -> io::Result<()> {
    write_header(out, columns)?;
    for row in rows {
        write_row(out, row.iter().map(|v| v.as_deref()))?;
    }
    out.flush()
}

/// One row as tab-separated values, the clipboard format spreadsheets paste into cells.
/// NULL is an empty field; values containing tabs, quotes or line breaks are quoted.
pub fn row_to_tsv(row: &[Option<String>]) -> String {
    row.iter()
        .map(|value| match value {
            None => String::new(),
            Some(v) if v.contains(['\t', '"', '\n', '\r']) => {
                format!("\"{}\"", v.replace('"', "\"\""))
            }
            Some(v) => v.clone(),
        })
        .collect::<Vec<_>>()
        .join("\t")
}

/// A value as a SQL literal: NULL, or text in single quotes with quotes doubled.
/// PostgreSQL casts the literal to the column type on INSERT and UPDATE.
fn sql_literal(value: &Option<String>) -> String {
    match value {
        None => "NULL".to_string(),
        Some(v) => format!("'{}'", v.replace('\'', "''")),
    }
}

fn qualified(table: &crate::db::TableRef) -> String {
    use crate::db::postgres::quote_ident;
    format!(
        "{}.{}",
        quote_ident(&table.schema),
        quote_ident(&table.name)
    )
}

/// `INSERT INTO "schema"."table" ("a", "b") VALUES ('1', NULL);`
pub fn insert_statement(
    table: &crate::db::TableRef,
    columns: &[String],
    row: &[Option<String>],
) -> String {
    use crate::db::postgres::quote_ident;
    let names: Vec<String> = columns.iter().map(|c| quote_ident(c)).collect();
    let values: Vec<String> = row.iter().map(sql_literal).collect();
    format!(
        "INSERT INTO {} ({}) VALUES ({});",
        qualified(table),
        names.join(", "),
        values.join(", ")
    )
}

/// `UPDATE … SET <non-key columns> WHERE <key columns>;` — `None` without a key, or
/// when a key value is NULL (no row could be matched safely).
pub fn update_statement(
    table: &crate::db::TableRef,
    columns: &[String],
    row: &[Option<String>],
    key_columns: &[usize],
) -> Option<String> {
    use crate::db::postgres::quote_ident;
    if key_columns.is_empty()
        || key_columns
            .iter()
            .any(|&ix| row.get(ix).is_none_or(Option::is_none))
    {
        return None;
    }
    let sets: Vec<String> = columns
        .iter()
        .enumerate()
        .filter(|(ix, _)| !key_columns.contains(ix))
        .map(|(ix, name)| format!("{} = {}", quote_ident(name), sql_literal(&row[ix])))
        .collect();
    // Nothing to set when every column is part of the key.
    if sets.is_empty() {
        return None;
    }
    let conditions: Vec<String> = key_columns
        .iter()
        .map(|&ix| format!("{} = {}", quote_ident(&columns[ix]), sql_literal(&row[ix])))
        .collect();
    Some(format!(
        "UPDATE {} SET {} WHERE {};",
        qualified(table),
        sets.join(", "),
        conditions.join(" AND ")
    ))
}

/// One value as JSON text, typed by its PostgreSQL column type when known: numbers
/// stay numbers (exact digits kept), booleans become true/false, json/jsonb is
/// embedded, NULL is null. Anything else, or an unknown type, is a JSON string.
pub fn json_value(value: Option<&str>, data_type: Option<&str>) -> String {
    let Some(value) = value else {
        return "null".into();
    };
    let as_string = || serde_json::to_string(value).unwrap_or_else(|_| "null".into());
    let Some(data_type) = data_type.filter(|t| !t.ends_with("[]")) else {
        return as_string();
    };
    let base = data_type.split('(').next().unwrap_or(data_type).trim();
    match base {
        "smallint" | "integer" | "bigint" | "real" | "double precision" | "numeric" | "decimal"
        | "oid" => {
            // NaN and Infinity have no JSON number form.
            match serde_json::from_str::<serde_json::Number>(value) {
                Ok(_) => value.to_string(),
                Err(_) => as_string(),
            }
        }
        "boolean" => match value {
            "t" | "true" => "true".into(),
            "f" | "false" => "false".into(),
            _ => as_string(),
        },
        "json" | "jsonb" => match serde_json::from_str::<serde_json::Value>(value) {
            Ok(parsed) => parsed.to_string(),
            Err(_) => as_string(),
        },
        _ => as_string(),
    }
}

/// Writes rows as a JSON array of objects, one object per line, in pages:
/// `begin`, any number of `rows`, then `finish`.
pub struct JsonRows {
    written: u64,
}

impl JsonRows {
    pub fn begin<W: Write>(out: &mut W) -> io::Result<Self> {
        out.write_all(b"[")?;
        Ok(Self { written: 0 })
    }

    pub fn rows<W: Write>(
        &mut self,
        out: &mut W,
        columns: &[String],
        types: &[Option<String>],
        rows: &[Vec<Option<String>>],
    ) -> io::Result<()> {
        for row in rows {
            out.write_all(if self.written == 0 {
                b"\n  {"
            } else {
                b",\n  {"
            })?;
            for (ix, column) in columns.iter().enumerate() {
                let key = serde_json::to_string(column).map_err(io::Error::other)?;
                let value = json_value(
                    row.get(ix).and_then(|v| v.as_deref()),
                    types.get(ix).and_then(|t| t.as_deref()),
                );
                write!(out, "{}{key}: {value}", if ix == 0 { "" } else { ", " })?;
            }
            out.write_all(b"}")?;
            self.written += 1;
        }
        Ok(())
    }

    /// Closes the array; returns how many rows were written.
    pub fn finish<W: Write>(self, out: &mut W) -> io::Result<u64> {
        out.write_all(if self.written == 0 { b"]\n" } else { b"\n]\n" })?;
        Ok(self.written)
    }
}

/// A fixed set of rows as a JSON array of objects.
pub fn write_json<W: Write>(
    out: &mut W,
    columns: &[String],
    types: &[Option<String>],
    rows: &[Vec<Option<String>>],
) -> io::Result<()> {
    let mut json = JsonRows::begin(out)?;
    json.rows(out, columns, types, rows)?;
    json.finish(out)?;
    out.flush()
}
