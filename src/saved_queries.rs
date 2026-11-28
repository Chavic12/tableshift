//! Named SQL queries, kept per connection in `queries.json` next to the config (0600).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::store::write_private;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedQuery {
    pub id: String,
    /// Connection label (never a password) the query belongs to.
    pub connection: String,
    pub name: String,
    pub sql: String,
}

pub struct SavedQueriesFile {
    path: PathBuf,
}

impl SavedQueriesFile {
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// `~/Library/Application Support/tableshift/queries.json` on macOS.
    pub fn default_location() -> Option<Self> {
        Some(Self::at(
            dirs::config_dir()?.join("tableshift").join("queries.json"),
        ))
    }

    fn load(&self) -> Result<Vec<SavedQuery>, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| format!("{} is not valid: {err}", self.path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(format!("cannot read {}: {err}", self.path.display())),
        }
    }

    fn store(&self, queries: &[SavedQuery]) -> Result<(), String> {
        let json = serde_json::to_string_pretty(queries).map_err(|err| err.to_string())?;
        write_private(&self.path, json.as_bytes())
    }

    /// Queries of one connection, by name ignoring case.
    pub fn list(&self, connection: &str) -> Result<Vec<SavedQuery>, String> {
        let mut queries: Vec<SavedQuery> = self
            .load()?
            .into_iter()
            .filter(|q| q.connection == connection)
            .collect();
        queries.sort_by_key(|q| q.name.to_lowercase());
        Ok(queries)
    }

    /// Save `sql` under `name` (trimmed) for `connection`; an existing query with that
    /// name on that connection is updated in place, keeping its id.
    pub fn save(&self, connection: &str, name: &str, sql: &str) -> Result<SavedQuery, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Name is required".into());
        }
        let mut queries = self.load()?;
        let saved = match queries
            .iter_mut()
            .find(|q| q.connection == connection && q.name == name)
        {
            Some(existing) => {
                existing.sql = sql.to_string();
                existing.clone()
            }
            None => {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or_default();
                let query = SavedQuery {
                    id: format!("query-{nanos:x}"),
                    connection: connection.to_string(),
                    name: name.to_string(),
                    sql: sql.to_string(),
                };
                queries.push(query.clone());
                query
            }
        };
        self.store(&queries)?;
        Ok(saved)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let mut queries = self.load()?;
        queries.retain(|q| q.id != id);
        self.store(&queries)
    }
}
