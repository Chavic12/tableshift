//! Integration test against a local PostgreSQL (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! DDL/DML runs inside a transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::postgres::run_query;

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

#[tokio::test]
async fn select_returns_columns_and_text_values_of_any_type() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let out = run_query(
        &mut conn,
        "SELECT 1 AS n, 'hi' AS t, NULL::int AS empty, true AS b, '{\"a\":1}'::jsonb AS j",
        100,
    )
    .await
    .unwrap();

    assert_eq!(out.page.columns, vec!["n", "t", "empty", "b", "j"]);
    assert_eq!(
        out.page.rows,
        vec![vec![s("1"), s("hi"), None, s("t"), s("{\"a\": 1}")]]
    );
    assert!(!out.truncated);
}

#[tokio::test]
async fn caps_rows_and_flags_truncation() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let out = run_query(&mut conn, "SELECT g FROM generate_series(1, 10) g", 3)
        .await
        .unwrap();

    assert_eq!(
        out.page.rows,
        vec![vec![s("1")], vec![s("2")], vec![s("3")]]
    );
    assert!(out.truncated);
}

#[tokio::test]
async fn reports_rows_affected_for_writes() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();

    let out = run_query(
        &mut tx,
        "CREATE TEMP TABLE ts_items (id int); INSERT INTO ts_items VALUES (1), (2), (3)",
        100,
    )
    .await
    .unwrap();

    assert_eq!(out.rows_affected, 3);
    assert!(out.page.columns.is_empty());

    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn returns_postgres_errors() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let err = run_query(&mut conn, "SELEC 1", 100).await.unwrap_err();
    assert!(err.to_string().contains("syntax error"), "{err}");
}
