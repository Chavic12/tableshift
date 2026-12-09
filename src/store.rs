//! Persistent app state: saved connections and the theme preference live in a
//! JSON config file; connection passwords live only in a [`SecretStore`]
//! (the macOS Keychain in the app).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::db::connection::ConnectionSettings;

/// Keychain service name under which passwords are stored.
const KEYCHAIN_SERVICE: &str = "tableshift";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    Light,
    Dark,
}

/// A saved connection. Deliberately has no password field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConnection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub database: String,
    /// Tag shown in color so production is hard to mistake; absent in older configs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Environment>,
}

/// What a connection points at, from harmless to risky.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Environment {
    Local,
    Development,
    Staging,
    Production,
}

impl Environment {
    pub const ALL: [Environment; 4] = [
        Environment::Local,
        Environment::Development,
        Environment::Staging,
        Environment::Production,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Environment::Local => "Local",
            Environment::Development => "Development",
            Environment::Staging => "Staging",
            Environment::Production => "Production",
        }
    }

    /// Changes here can hurt real users or data.
    pub fn is_risky(self) -> bool {
        matches!(self, Environment::Staging | Environment::Production)
    }
}

impl SavedConnection {
    /// Whether `settings` (an open connection) point at this saved one: same host, port,
    /// user and database. Blank host and port mean localhost:5432, as when connecting;
    /// host names ignore case.
    pub fn matches(&self, settings: &crate::db::connection::ConnectionSettings) -> bool {
        fn or_default<'a>(value: &'a str, default: &'a str) -> &'a str {
            match value.trim() {
                "" => default,
                value => value,
            }
        }
        or_default(&self.host, "localhost")
            .eq_ignore_ascii_case(or_default(&settings.host, "localhost"))
            && or_default(&self.port, "5432") == or_default(&settings.port, "5432")
            && self.user.trim() == settings.user.trim()
            && self.database.trim() == settings.database.trim()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub theme: Option<ThemePreference>,
    #[serde(default)]
    pub connections: Vec<SavedConnection>,
}

pub struct ConfigFile {
    path: PathBuf,
}

impl ConfigFile {
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    /// `~/Library/Application Support/tableshift/config.json` on macOS.
    pub fn default_location() -> Option<Self> {
        Some(Self::at(
            dirs::config_dir()?.join("tableshift").join("config.json"),
        ))
    }

    fn load(&self) -> Result<AppConfig, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => serde_json::from_str(&text)
                .map_err(|err| format!("{} is not valid: {err}", self.path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(AppConfig::default()),
            Err(err) => Err(format!("cannot read {}: {err}", self.path.display())),
        }
    }

    fn save(&self, config: &AppConfig) -> Result<(), String> {
        let json = serde_json::to_string_pretty(config).map_err(|err| err.to_string())?;
        write_private(&self.path, json.as_bytes())
    }
}

/// Write `contents` to `path` readable only by the owner (0600), through a temp file
/// and a rename, so a crash never leaves a half-written file.
pub(crate) fn write_private(path: &std::path::Path, contents: &[u8]) -> Result<(), String> {
    let fail = |err: std::io::Error| format!("cannot write {}: {err}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let tmp = path.with_extension("json.tmp");
    // `mode` only applies on creation, so a leftover temp file must not be reused.
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(fail(err)),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).map_err(fail)?;
    file.write_all(contents).map_err(fail)?;
    file.sync_all().map_err(fail)?;
    std::fs::rename(&tmp, path).map_err(fail)
}

pub trait SecretStore {
    fn get(&self, id: &str) -> Result<Option<String>, String>;
    fn set(&self, id: &str, secret: &str) -> Result<(), String>;
    /// Deleting a missing secret is not an error.
    fn delete(&self, id: &str) -> Result<(), String>;
}

/// In-process secret store, for tests.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<String, String>>);

impl SecretStore for MemorySecrets {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }
    fn set(&self, id: &str, secret: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .insert(id.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

/// Passwords in the OS credential store (macOS Keychain), keyed by connection id.
pub struct KeychainSecrets;

impl KeychainSecrets {
    fn entry(id: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(KEYCHAIN_SERVICE, id).map_err(|err| format!("keychain: {err}"))
    }
}

impl SecretStore for KeychainSecrets {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        match Self::entry(id)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(format!("keychain: {err}")),
        }
    }
    fn set(&self, id: &str, secret: &str) -> Result<(), String> {
        Self::entry(id)?
            .set_password(secret)
            .map_err(|err| format!("keychain: {err}"))
    }
    fn delete(&self, id: &str) -> Result<(), String> {
        match Self::entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(format!("keychain: {err}")),
        }
    }
}

pub struct Store<S> {
    file: ConfigFile,
    secrets: S,
}

impl<S: SecretStore> Store<S> {
    pub fn new(file: ConfigFile, secrets: S) -> Self {
        Self { file, secrets }
    }

    pub fn secrets(&self) -> &S {
        &self.secrets
    }

    pub fn into_secrets(self) -> S {
        self.secrets
    }

    pub fn config(&self) -> Result<AppConfig, String> {
        self.file.load()
    }

    /// Save (or replace, matched by name) a connection. The password goes to the
    /// secret store only; an empty password removes any stored one.
    pub fn save_connection(
        &self,
        name: &str,
        settings: &ConnectionSettings,
        environment: Option<Environment>,
    ) -> Result<SavedConnection, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Name is required".into());
        }
        let mut config = self.file.load()?;
        let id = config
            .connections
            .iter()
            .find(|saved| saved.name == name)
            .map(|saved| saved.id.clone())
            .unwrap_or_else(new_id);
        let saved = SavedConnection {
            id: id.clone(),
            name: name.to_string(),
            host: settings.host.trim().to_string(),
            port: settings.port.trim().to_string(),
            user: settings.user.trim().to_string(),
            database: settings.database.trim().to_string(),
            environment,
        };

        // Secret first: if the config write then fails, the leftover secret is harmless.
        if settings.password.is_empty() {
            self.secrets.delete(&id)?;
        } else {
            self.secrets.set(&id, &settings.password)?;
        }

        match config
            .connections
            .iter_mut()
            .find(|existing| existing.id == id)
        {
            Some(existing) => *existing = saved.clone(),
            None => config.connections.push(saved.clone()),
        }
        self.file.save(&config)?;
        Ok(saved)
    }

    /// Removes the password first: if that fails the entry stays listed (and can be
    /// deleted again), so no password is ever left behind without its entry.
    pub fn delete_connection(&self, id: &str) -> Result<(), String> {
        let mut config = self.file.load()?;
        config.connections.retain(|saved| saved.id != id);
        self.secrets.delete(id)?;
        self.file.save(&config)
    }

    /// Form values for a saved connection, with its password from the secret store.
    pub fn settings_for(&self, saved: &SavedConnection) -> Result<ConnectionSettings, String> {
        Ok(ConnectionSettings {
            host: saved.host.clone(),
            port: saved.port.clone(),
            user: saved.user.clone(),
            password: self.secrets.get(&saved.id)?.unwrap_or_default(),
            database: saved.database.clone(),
        })
    }

    pub fn set_theme(&self, theme: Option<ThemePreference>) -> Result<(), String> {
        let mut config = self.file.load()?;
        config.theme = theme;
        self.file.save(&config)
    }
}

fn new_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("conn-{nanos:x}")
}
