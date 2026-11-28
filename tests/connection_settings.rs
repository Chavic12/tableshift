//! Connection form → PostgreSQL connect options.
//! The live-connection tests need a local PostgreSQL reachable as the current OS user.

use sqlx::{ConnectOptions, Connection};
use tableshift::db::connection::ConnectionSettings;

fn settings(
    host: &str,
    port: &str,
    user: &str,
    password: &str,
    database: &str,
) -> ConnectionSettings {
    ConnectionSettings {
        host: host.into(),
        port: port.into(),
        user: user.into(),
        password: password.into(),
        database: database.into(),
    }
}

#[test]
fn maps_every_field_to_connect_options() {
    let opts = settings("db.internal", "6543", "alice", "secret", "shop")
        .connect_options()
        .unwrap();
    assert_eq!(opts.get_host(), "db.internal");
    assert_eq!(opts.get_port(), 6543);
    assert_eq!(opts.get_username(), "alice");
    assert_eq!(opts.get_database(), Some("shop"));
}

#[test]
fn blank_host_and_port_default_to_localhost_5432() {
    let opts = settings("  ", "", "alice", "", "shop")
        .connect_options()
        .unwrap();
    assert_eq!(opts.get_host(), "localhost");
    assert_eq!(opts.get_port(), 5432);
}

#[test]
fn rejects_a_port_that_is_not_a_valid_number() {
    for port in ["abc", "0", "70000", "-1"] {
        let err = settings("localhost", port, "alice", "", "shop")
            .connect_options()
            .unwrap_err();
        assert_eq!(
            err, "Port must be a number between 1 and 65535",
            "port {port:?}"
        );
    }
}

#[test]
fn label_never_contains_the_password() {
    let label = settings("db.internal", "6543", "alice", "secret", "shop").label();
    assert_eq!(label, "alice@db.internal:6543/shop");
    assert!(!label.contains("secret"));
}

#[test]
fn label_uses_defaults_for_blank_fields() {
    assert_eq!(settings("", "", "", "", "").label(), "localhost:5432");
}

#[test]
fn from_url_fills_the_form_fields() {
    let s = ConnectionSettings::from_url("postgres://alice@db.internal:6543/shop");
    assert_eq!(s.host, "db.internal");
    assert_eq!(s.port, "6543");
    assert_eq!(s.user, "alice");
    assert_eq!(s.database, "shop");
}

#[tokio::test]
async fn connects_to_local_postgres() {
    let user = std::env::var("USER").unwrap();
    let opts = settings("localhost", "5432", &user, "", "postgres")
        .connect_options()
        .unwrap();
    let mut conn = opts
        .connect()
        .await
        .expect("local PostgreSQL must be reachable");
    conn.ping().await.unwrap();
}

#[tokio::test]
async fn unknown_database_fails_with_its_name_in_the_error() {
    let user = std::env::var("USER").unwrap();
    let opts = settings("localhost", "5432", &user, "", "tableshift_missing_db")
        .connect_options()
        .unwrap();
    let err = opts.connect().await.unwrap_err().to_string();
    assert!(err.contains("tableshift_missing_db"), "{err}");
}
