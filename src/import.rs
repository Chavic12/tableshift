//! Reading a CSV file for import: header, a preview and where the data starts.

const PREVIEW_ROWS: usize = 5;

#[derive(Debug)]
pub struct CsvFile {
    /// Column names from the first record.
    pub header: Vec<String>,
    /// The first few data rows, for the preview.
    pub preview: Vec<Vec<String>>,
    /// Data rows (records after the header).
    pub row_count: usize,
    /// Byte offset where the data starts, after any BOM and the header record; COPY reads from here.
    pub data_offset: usize,
    /// Byte offset where the data COPY reads ends: the file's end, less trailing blank lines
    /// when there are several columns (they cannot be rows there).
    pub data_end: usize,
    /// Physical lines taken by the header; COPY numbers lines from the first data line.
    pub header_lines: usize,
}

/// One record of the data: its byte range (terminator included) and whether it is blank.
struct Record {
    start: usize,
    end: usize,
    blank: bool,
}

/// Records of `data`, split at line ends outside quoted values, as COPY reads them.
fn split_records(data: &[u8]) -> Vec<Record> {
    let mut records = Vec::new();
    let (mut start, mut in_quotes) = (0, false);
    for (i, &byte) in data.iter().enumerate() {
        match byte {
            b'"' => in_quotes = !in_quotes,
            b'\n' if !in_quotes => {
                let blank = matches!(&data[start..i], b"" | b"\r");
                records.push(Record {
                    start,
                    end: i + 1,
                    blank,
                });
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < data.len() {
        records.push(Record {
            start,
            end: data.len(),
            blank: data[start..] == *b"\r",
        });
    }
    records
}

/// Fields of one non-blank record, for the preview.
fn fields(record: &[u8]) -> Result<Vec<String>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(record);
    match reader.records().next() {
        Some(record) => Ok(record
            .map_err(|err| format!("Cannot read the file: {err}"))?
            .iter()
            .map(str::to_string)
            .collect()),
        None => Ok(Vec::new()),
    }
}

/// Rewrite COPY's "line N" (counted from the first data line) as the line of the file.
pub fn with_file_lines(message: &str, header_lines: usize) -> String {
    let Some(at) = message
        .find("COPY ")
        .and_then(|copy| message[copy..].find(", line ").map(|p| copy + p + 7))
    else {
        return message.to_string();
    };
    let digits = message[at..].bytes().take_while(u8::is_ascii_digit).count();
    match message[at..at + digits].parse::<usize>() {
        Ok(line) => format!(
            "{}{}{}",
            &message[..at],
            line + header_lines,
            &message[at + digits..]
        ),
        Err(_) => message.to_string(),
    }
}

/// For each file column, whether another file column fills the same table column.
pub fn duplicate_targets(mapping: &[Option<String>]) -> Vec<bool> {
    mapping
        .iter()
        .map(|target| {
            target.as_ref().is_some_and(|t| {
                mapping
                    .iter()
                    .filter(|other| other.as_ref() == Some(t))
                    .count()
                    > 1
            })
        })
        .collect()
}

impl CsvFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        let bom = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        let body = &bytes[bom..];
        if body.iter().all(u8::is_ascii_whitespace) {
            return Err("The file is empty".into());
        }
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(true)
            .flexible(true)
            .from_reader(body);
        let header: Vec<String> = reader
            .headers()
            .map_err(|err| format!("Cannot read the header: {err}"))?
            .iter()
            .map(str::to_string)
            .collect();
        // After the header the reader sits past "\n" in LF files but only past "\r" in CRLF
        // files; finish a "\r\n" so COPY does not see an empty first line. Anything further
        // is a real (blank) row and must stay.
        let mut data_offset = bom + reader.position().byte() as usize;
        if data_offset > 0
            && bytes[data_offset - 1] == b'\r'
            && bytes.get(data_offset) == Some(&b'\n')
        {
            data_offset += 1;
        }

        // Read everything once so unreadable files (bad UTF-8, …) fail here, not in COPY.
        for record in reader.records() {
            record.map_err(|err| format!("Cannot read the file: {err}"))?;
        }

        // The csv reader skips blank lines but COPY does not: count and cut the way COPY reads.
        let header_lines = bytes[bom..data_offset]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            .max(1);
        let mut records = split_records(&bytes[data_offset..]);
        if header.len() > 1 {
            // With several columns a blank line is an error in COPY: drop the trailing ones
            // (an editor's extra newline) and name any in between.
            while records.last().is_some_and(|r| r.blank) {
                records.pop();
            }
            if let Some(ix) = records.iter().position(|r| r.blank) {
                let line = header_lines
                    + 1
                    + bytes[data_offset..data_offset + records[ix].start]
                        .iter()
                        .filter(|&&b| b == b'\n')
                        .count();
                return Err(format!("Line {line} is empty: remove it or fill it in"));
            }
        }
        let data_end = records.last().map_or(data_offset, |r| data_offset + r.end);
        let preview = records
            .iter()
            .take(PREVIEW_ROWS)
            .map(|r| {
                if r.blank {
                    Ok(vec![String::new()])
                } else {
                    fields(&bytes[data_offset + r.start..data_offset + r.end])
                }
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            header,
            preview,
            row_count: records.len(),
            data_offset,
            data_end,
            header_lines,
        })
    }
}

/// For each CSV column, the table column it fills: exact name first, else ignoring case.
pub fn match_columns(header: &[String], table: &[String]) -> Vec<Option<String>> {
    header
        .iter()
        .map(|name| {
            table
                .iter()
                .find(|column| *column == name)
                .or_else(|| {
                    table
                        .iter()
                        .find(|column| column.eq_ignore_ascii_case(name))
                })
                .cloned()
        })
        .collect()
}
