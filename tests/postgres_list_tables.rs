//! Integration test against a local PostgreSQL.
//! Uses `DATABASE_URL` (default `postgres://localhost/postgres`).
//! All DDL runs inside a transaction that is rolled back, so the database is left untouched.

use sqlx::{Connection, PgConnection};
use tableshift::db::{TableRef, postgres::list_tables};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

#[tokio::test]
async fn lists_user_tables_and_skips_system_schemas() {
    let mut conn = PgConnection::connect(&database_url())
        .await
        .expect("local PostgreSQL must be reachable");
    let mut tx = conn.begin().await.unwrap();

    sqlx::query("CREATE SCHEMA tableshift_test")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE tableshift_test.zeta (id int)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE tableshift_test.alpha (id int)")
        .execute(&mut *tx)
        .await
        .unwrap();

    let tables = list_tables(&mut tx).await.unwrap();

    let ours: Vec<&TableRef> = tables
        .iter()
        .filter(|t| t.schema == "tableshift_test")
        .collect();
    assert_eq!(
        ours,
        vec![
            &TableRef {
                schema: "tableshift_test".into(),
                name: "alpha".into()
            },
            &TableRef {
                schema: "tableshift_test".into(),
                name: "zeta".into()
            },
        ]
    );
    assert!(
        tables
            .iter()
            .all(|t| t.schema != "pg_catalog" && t.schema != "information_schema")
    );

    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn schema_columns_lists_user_columns_in_order() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    sqlx::query("CREATE SCHEMA tableshift_test")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE tableshift_test.zeta (id int, \"Label\" text)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE tableshift_test.alpha (x int)")
        .execute(&mut *tx)
        .await
        .unwrap();

    let columns = tableshift::db::postgres::schema_columns(&mut tx)
        .await
        .unwrap();
    let ours: Vec<_> = columns
        .into_iter()
        .filter(|(schema, _, _)| schema == "tableshift_test")
        .collect();
    let t = |table: &str, column: &str| {
        (
            "tableshift_test".to_string(),
            table.to_string(),
            column.to_string(),
        )
    };
    assert_eq!(ours, [t("alpha", "x"), t("zeta", "id"), t("zeta", "Label")]);
    tx.rollback().await.unwrap();
}
