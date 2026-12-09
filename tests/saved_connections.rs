//! Saved connections: metadata in a JSON config file, passwords in a secret store.
//! Uses an in-memory secret store so tests never touch the real macOS Keychain.

use tableshift::db::connection::ConnectionSettings;
use tableshift::store::{ConfigFile, MemorySecrets, SecretStore, Store, ThemePreference};

fn settings(password: &str) -> ConnectionSettings {
    ConnectionSettings {
        host: "db.internal".into(),
        port: "6543".into(),
        user: "alice".into(),
        password: password.into(),
        database: "shop".into(),
    }
}

fn store_in(dir: &tempfile::TempDir) -> Store<MemorySecrets> {
    Store::new(
        ConfigFile::at(dir.path().join("config.json")),
        MemorySecrets::default(),
    )
}

#[test]
fn missing_config_file_means_no_connections_and_no_theme() {
    let dir = tempfile::tempdir().unwrap();
    let config = store_in(&dir).config().unwrap();
    assert!(config.connections.is_empty());
    assert_eq!(config.theme, None);
}

#[test]
fn saved_connection_survives_a_reload_with_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let saved = store
        .save_connection("Shop prod", &settings("secret"), None)
        .unwrap();

    // A fresh file handle on the same path sees the connection.
    let reloaded = Store::new(
        ConfigFile::at(dir.path().join("config.json")),
        store.into_secrets(),
    );
    let config = reloaded.config().unwrap();
    assert_eq!(config.connections, vec![saved.clone()]);
    assert_eq!(saved.name, "Shop prod");
    assert_eq!(reloaded.settings_for(&saved).unwrap(), settings("secret"));
}

#[test]
fn password_is_never_written_to_the_config_file() {
    let dir = tempfile::tempdir().unwrap();
    store_in(&dir)
        .save_connection("Shop prod", &settings("s3cr3t-value"), None)
        .unwrap();
    let json = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
    assert!(json.contains("db.internal"));
    assert!(!json.contains("s3cr3t-value"), "{json}");
}

#[test]
fn saving_under_an_existing_name_replaces_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let first = store
        .save_connection("Shop", &settings("old"), None)
        .unwrap();
    let mut changed = settings("new");
    changed.database = "shop_v2".into();
    let second = store.save_connection("Shop", &changed, None).unwrap();

    let config = store.config().unwrap();
    assert_eq!(config.connections.len(), 1);
    assert_eq!(second.id, first.id);
    assert_eq!(store.settings_for(&second).unwrap(), changed);
}

#[test]
fn blank_name_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let err = store_in(&dir)
        .save_connection("   ", &settings("x"), None)
        .unwrap_err();
    assert_eq!(err, "Name is required");
    assert!(!dir.path().join("config.json").exists());
}

#[test]
fn empty_password_removes_the_stored_secret() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let saved = store
        .save_connection("Shop", &settings("secret"), None)
        .unwrap();
    store.save_connection("Shop", &settings(""), None).unwrap();
    assert_eq!(store.secrets().get(&saved.id).unwrap(), None);
    assert_eq!(store.settings_for(&saved).unwrap().password, "");
}

#[test]
fn delete_removes_the_entry_and_its_password() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let keep = store.save_connection("Keep", &settings("a"), None).unwrap();
    let gone = store.save_connection("Gone", &settings("b"), None).unwrap();
    store.delete_connection(&gone.id).unwrap();

    assert_eq!(store.config().unwrap().connections, vec![keep]);
    assert_eq!(store.secrets().get(&gone.id).unwrap(), None);
}

#[test]
fn deleting_a_connection_whose_password_is_already_gone_removes_the_entry() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let keep = store.save_connection("Keep", &settings("a"), None).unwrap();
    let half = store.save_connection("Half", &settings("b"), None).unwrap();
    // A previous attempt removed the password but not the entry.
    store.secrets().delete(&half.id).unwrap();
    assert_eq!(store.secrets().get(&half.id).unwrap(), None);

    store.delete_connection(&half.id).unwrap();

    assert_eq!(store.config().unwrap().connections, vec![keep.clone()]);
    assert_eq!(store.secrets().get(&half.id).unwrap(), None);
    assert_eq!(store.secrets().get(&keep.id).unwrap().as_deref(), Some("a"));
}

#[test]
fn corrupt_config_file_is_reported_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, "{ not json").unwrap();
    let store = store_in(&dir);

    let err = store.config().unwrap_err();
    assert!(err.contains("config.json"), "{err}");
    assert!(store.save_connection("Shop", &settings("x"), None).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
}

/// Keeps passwords in memory but refuses to delete them, like a locked Keychain.
#[derive(Default)]
struct UndeletablePasswords(MemorySecrets);

impl SecretStore for UndeletablePasswords {
    fn get(&self, id: &str) -> Result<Option<String>, String> {
        self.0.get(id)
    }
    fn set(&self, id: &str, password: &str) -> Result<(), String> {
        self.0.set(id, password)
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Err("keychain: locked".into())
    }
}

#[test]
fn a_failed_password_delete_keeps_the_entry() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(
        ConfigFile::at(dir.path().join("config.json")),
        UndeletablePasswords::default(),
    );
    let saved = store
        .save_connection("Shop", &settings("pw"), None)
        .unwrap();

    let err = store.delete_connection(&saved.id).unwrap_err();

    assert_eq!(err, "keychain: locked");
    assert_eq!(store.config().unwrap().connections, vec![saved.clone()]);
    assert_eq!(
        store.secrets().get(&saved.id).unwrap().as_deref(),
        Some("pw")
    );
}

#[test]
fn theme_preference_persists_alongside_connections() {
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let saved = store.save_connection("Shop", &settings("x"), None).unwrap();
    store.set_theme(Some(ThemePreference::Dark)).unwrap();

    let config = store.config().unwrap();
    assert_eq!(config.theme, Some(ThemePreference::Dark));
    assert_eq!(config.connections, vec![saved]);
}

#[cfg(unix)]
#[test]
fn config_file_is_only_readable_by_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    store_in(&dir)
        .save_connection("Shop", &settings("x"), None)
        .unwrap();
    let mode = std::fs::metadata(dir.path().join("config.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(unix)]
#[test]
fn stale_temp_file_does_not_leak_its_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tmp = dir.path().join("config.json.tmp");
    std::fs::write(&tmp, "stale").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();

    store_in(&dir)
        .save_connection("Shop", &settings("x"), None)
        .unwrap();
    let mode = std::fs::metadata(dir.path().join("config.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_saved_connection_knows_whether_it_is_the_open_one() {
    use tableshift::db::connection::ConnectionSettings;
    use tableshift::store::SavedConnection;
    let saved = SavedConnection {
        id: "c1".into(),
        name: "Local".into(),
        host: "localhost".into(),
        port: "5432".into(),
        user: "chavi".into(),
        database: "shop".into(),
        environment: None,
    };
    let open = |host: &str, port: &str, database: &str| ConnectionSettings {
        host: host.into(),
        port: port.into(),
        user: "chavi".into(),
        password: "secret".into(),
        database: database.into(),
    };
    assert!(saved.matches(&open("localhost", "5432", "shop")));
    // Blank host and port mean localhost:5432, as when connecting.
    assert!(saved.matches(&open("", "", "shop")));
    assert!(saved.matches(&open(" LOCALHOST ", "5432", "shop")));
    assert!(!saved.matches(&open("localhost", "5433", "shop")));
    assert!(!saved.matches(&open("localhost", "5432", "other")));
}

#[test]
fn a_connection_keeps_its_environment() {
    use tableshift::store::Environment;
    let dir = tempfile::tempdir().unwrap();
    let store = store_in(&dir);
    let saved = store
        .save_connection("Shop", &settings("x"), Some(Environment::Production))
        .unwrap();
    assert_eq!(saved.environment, Some(Environment::Production));
    assert_eq!(
        store.config().unwrap().connections[0].environment,
        Some(Environment::Production)
    );
    // Saving again with another environment replaces it.
    store
        .save_connection("Shop", &settings("x"), Some(Environment::Staging))
        .unwrap();
    assert_eq!(
        store.config().unwrap().connections[0].environment,
        Some(Environment::Staging)
    );
}

#[test]
fn connections_saved_before_environments_load_without_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.json"),
        r#"{"connections":[{"id":"c1","name":"Old","host":"h","port":"5432","user":"u","database":"d"}]}"#,
    )
    .unwrap();
    let config = store_in(&dir).config().unwrap();
    assert_eq!(config.connections[0].environment, None);
    // And an untagged connection writes no environment key.
    store_in(&dir)
        .save_connection("Plain", &settings("x"), None)
        .unwrap();
    let text = std::fs::read_to_string(dir.path().join("config.json")).unwrap();
    assert!(!text.contains("environment"), "{text}");
}

#[test]
fn environments_have_labels_in_order_of_risk() {
    use tableshift::store::Environment;
    let labels: Vec<&str> = Environment::ALL.iter().map(|env| env.label()).collect();
    assert_eq!(labels, ["Local", "Development", "Staging", "Production"]);
    assert!(Environment::Production.is_risky() && !Environment::Development.is_risky());
}
