//! Approximate table size for the footer (`DATABASE_URL`, default `postgres://localhost/postgres`).

use sqlx::{Connection, PgConnection};
use tableshift::db::postgres::estimated_row_count;
use tableshift::db::{TableRef, format_count};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

#[tokio::test]
async fn estimate_comes_from_statistics_and_is_unknown_before_analyze() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.big (id int PRIMARY KEY)",
        "INSERT INTO tableshift_test.big SELECT generate_series(1, 1000)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let table = TableRef {
        schema: "tableshift_test".into(),
        name: "big".into(),
    };

    assert_eq!(estimated_row_count(&mut tx, &table).await.unwrap(), None);
    sqlx::query("ANALYZE tableshift_test.big")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(
        estimated_row_count(&mut tx, &table).await.unwrap(),
        Some(1000)
    );
}

#[test]
fn counts_use_thousands_separators() {
    assert_eq!(format_count(0), "0");
    assert_eq!(format_count(999), "999");
    assert_eq!(format_count(1_000), "1,000");
    assert_eq!(format_count(347_219), "347,219");
    assert_eq!(format_count(12_345_678), "12,345,678");
}
