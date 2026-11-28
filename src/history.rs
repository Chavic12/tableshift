//! SQL run from the editor, kept newest first in `history.json` next to the config.
//! The file holds SQL text (which may contain data) but never passwords; it is 0600.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::store::write_private;

pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub sql: String,
    /// Connection label such as `alice@localhost:5432/shop` (no password).
    pub connection: String,
    /// Unix time in seconds.
    pub ran_at: u64,
    pub ok: bool,
    /// Outcome shown under the SQL, e.g. "3 rows" or the error summary.
    pub summary: String,
}

pub struct HistoryFile {
    path: PathBuf,
}

impl HistoryFile {
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// `~/Library/Application Support/tableshift/history.json` on macOS.
    pub fn default_location() -> Option<Self> {
        Some(Self::at(
            dirs::config_dir()?.join("tableshift").join("history.json"),
        ))
    }

    pub fn load(&self) -> Result<Vec<HistoryEntry>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| format!("{} is not valid: {err}", self.path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(format!("cannot read {}: {err}", self.path.display())),
        }
    }

    /// Add `entry` at the front, keeping the newest [`MAX_ENTRIES`]. Blank SQL is ignored.
    /// A corrupt file is reported and left untouched.
    pub fn record(&self, entry: HistoryEntry) -> Result<(), String> {
        if entry.sql.trim().is_empty() {
            return Ok(());
        }
        let mut entries = self.load()?;
        entries.insert(0, entry);
        entries.truncate(MAX_ENTRIES);
        let json = serde_json::to_string(&entries).map_err(|err| err.to_string())?;
        write_private(&self.path, json.as_bytes())
    }
}

/// Entries whose SQL or connection contains `query`, ignoring case. A blank query matches all.
pub fn search<'a>(entries: &'a [HistoryEntry], query: &str) -> Vec<&'a HistoryEntry> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|e| {
            query.is_empty()
                || e.sql.to_lowercase().contains(&query)
                || e.connection.to_lowercase().contains(&query)
        })
        .collect()
}

/// "just now", "5 min ago", "3 h ago", "2 d ago".
pub fn format_age(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then);
    match seconds {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86400),
    }
}
