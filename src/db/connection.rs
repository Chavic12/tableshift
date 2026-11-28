use std::str::FromStr;

use sqlx::postgres::PgConnectOptions;

const DEFAULT_HOST: &str = "localhost";
const DEFAULT_PORT: u16 = 5432;

/// Raw values typed into the connection form.
///
/// Blank host and port fall back to `localhost:5432`; blank user, password and
/// database fall back to libpq defaults (the OS user, no password, database = user).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectionSettings {
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub database: String,
}

impl ConnectionSettings {
    /// Prefill the form from a `postgres://` URL. The password is not carried
    /// over; an unparsable URL yields an empty form.
    pub fn from_url(url: &str) -> Self {
        let Ok(opts) = PgConnectOptions::from_str(url) else {
            return Self::default();
        };
        Self {
            host: opts.get_host().to_string(),
            port: opts.get_port().to_string(),
            user: opts.get_username().to_string(),
            password: String::new(),
            database: opts.get_database().unwrap_or_default().to_string(),
        }
    }

    pub fn connect_options(&self) -> Result<PgConnectOptions, String> {
        let mut opts = PgConnectOptions::new().host(self.host()).port(self.port()?);
        if let Some(user) = non_blank(&self.user) {
            opts = opts.username(user);
        }
        if !self.password.is_empty() {
            opts = opts.password(&self.password);
        }
        if let Some(database) = non_blank(&self.database) {
            opts = opts.database(database);
        }
        Ok(opts)
    }

    /// Human-readable target, e.g. `alice@db.internal:6543/shop`. Never includes the password.
    pub fn label(&self) -> String {
        let port = self.port().unwrap_or(DEFAULT_PORT);
        let mut label = String::new();
        if let Some(user) = non_blank(&self.user) {
            label.push_str(user);
            label.push('@');
        }
        label.push_str(&format!("{}:{port}", self.host()));
        if let Some(database) = non_blank(&self.database) {
            label.push('/');
            label.push_str(database);
        }
        label
    }

    fn host(&self) -> &str {
        non_blank(&self.host).unwrap_or(DEFAULT_HOST)
    }

    fn port(&self) -> Result<u16, String> {
        match non_blank(&self.port) {
            None => Ok(DEFAULT_PORT),
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or_else(|| "Port must be a number between 1 and 65535".to_string()),
        }
    }
}

fn non_blank(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}
