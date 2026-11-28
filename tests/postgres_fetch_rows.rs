//! Integration test against a local PostgreSQL (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! DDL runs inside a transaction that is rolled back.

use std::collections::HashSet;

use sqlx::{Connection, PgConnection};
use tableshift::db::{RowView, TableRef, postgres::fetch_rows};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

#[tokio::test]
async fn fetches_rows_as_text_with_nulls_and_pages() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();

    sqlx::query("CREATE SCHEMA tableshift_test")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(r#"CREATE TABLE tableshift_test."My Items" (id int, "Label" text, price numeric)"#)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO tableshift_test."My Items" VALUES (1, 'one', 9.50), (2, NULL, 0), (3, 'three', NULL)"#,
    )
    .execute(&mut *tx)
    .await
    .unwrap();

    let table = TableRef {
        schema: "tableshift_test".into(),
        name: "My Items".into(),
    };

    let first = fetch_rows(&mut tx, &table, &RowView::default(), 2, 0)
        .await
        .unwrap();
    let rest = fetch_rows(&mut tx, &table, &RowView::default(), 2, 2)
        .await
        .unwrap();

    assert_eq!(first.columns, vec!["id", "Label", "price"]);
    assert_eq!(first.rows.len(), 2);
    assert_eq!(rest.rows.len(), 1);

    let all: HashSet<Vec<Option<String>>> = first.rows.into_iter().chain(rest.rows).collect();
    let s = |v: &str| Some(v.to_string());
    assert_eq!(
        all,
        HashSet::from([
            vec![s("1"), s("one"), s("9.50")],
            vec![s("2"), None, s("0")],
            vec![s("3"), s("three"), None],
        ])
    );

    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn pages_follow_the_primary_key_even_after_updates() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();

    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.ordered (id int PRIMARY KEY, v text)",
        // Inserted out of key order, so heap order differs from key order.
        "INSERT INTO tableshift_test.ordered VALUES (3, 'c'), (1, 'a'), (10, 'd'), (2, 'b')",
        // An update rewrites the row at the end of the heap.
        "UPDATE tableshift_test.ordered SET v = 'A' WHERE id = 1",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }

    let table = TableRef {
        schema: "tableshift_test".into(),
        name: "ordered".into(),
    };
    let mut ids = Vec::new();
    for offset in 0..4 {
        let page = fetch_rows(&mut tx, &table, &RowView::default(), 1, offset)
            .await
            .unwrap();
        ids.extend(page.rows.into_iter().map(|row| row[0].clone().unwrap()));
    }
    // Numeric order, not text order ("10" would sort before "2").
    assert_eq!(ids, ["1", "2", "3", "10"]);

    tx.rollback().await.unwrap();
}
