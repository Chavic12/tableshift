//! Readable messages for common PostgreSQL errors (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! Errors are produced by real statements inside a transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::TableRef;
use tableshift::db::errors::describe;
use tableshift::db::postgres::{TableChanges, apply_changes};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

async fn setup(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.orders (id int PRIMARY KEY, code varchar(3) UNIQUE, qty int CHECK (qty > 0), note text NOT NULL DEFAULT '')",
        "CREATE TABLE tableshift_test.items (id int PRIMARY KEY, order_id int REFERENCES tableshift_test.orders(id))",
        "INSERT INTO tableshift_test.orders VALUES (1, 'A', 1, ''), (2, 'B', 1, '')",
        "INSERT INTO tableshift_test.items VALUES (10, 1)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

/// Run `sql` inside a savepoint so the outer transaction survives the error.
async fn error_of(conn: &mut PgConnection, sql: &str) -> String {
    let mut sp = conn.begin().await.unwrap();
    let err = sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&mut *sp)
        .await
        .unwrap_err();
    sp.rollback().await.unwrap();
    describe(&err)
}

#[tokio::test]
async fn foreign_key_on_delete_explains_who_references_the_row() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let msg = error_of(&mut tx, "DELETE FROM tableshift_test.orders WHERE id = 1").await;
    let mut lines = msg.lines();
    assert_eq!(
        lines.next(),
        Some("Can't delete or change this row: rows in \"items\" still reference it.")
    );
    let detail = lines.next().unwrap();
    assert!(detail.contains("Key (id)=(1)"), "{detail}");
    assert!(detail.contains("items_order_id_fkey"), "{detail}");
}

#[tokio::test]
async fn foreign_key_on_insert_explains_the_missing_target() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let msg = error_of(&mut tx, "INSERT INTO tableshift_test.items VALUES (11, 99)").await;
    assert_eq!(
        msg.lines().next(),
        Some("The referenced row doesn't exist.")
    );
    assert!(msg.contains("Key (order_id)=(99)"), "{msg}");
}

#[tokio::test]
async fn common_constraint_and_value_errors_get_a_plain_summary() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let cases = [
        (
            "UPDATE tableshift_test.orders SET code = 'A' WHERE id = 2",
            "Another row already has this value.",
        ),
        (
            "UPDATE tableshift_test.orders SET note = NULL WHERE id = 1",
            "Column \"note\" can't be NULL.",
        ),
        (
            "UPDATE tableshift_test.orders SET qty = 0 WHERE id = 1",
            "The value breaks the rule \"orders_qty_check\".",
        ),
        (
            "UPDATE tableshift_test.orders SET code = 'ABCD' WHERE id = 1",
            "The value is too long for its column.",
        ),
        (
            "UPDATE tableshift_test.orders SET qty = 'many' WHERE id = 1",
            "The value has the wrong format for its column type.",
        ),
        (
            "UPDATE tableshift_test.orders SET qty = 99999999999 WHERE id = 1",
            "The number is out of range for its column.",
        ),
    ];
    for (sql, summary) in cases {
        let msg = error_of(&mut tx, sql).await;
        assert_eq!(msg.lines().next(), Some(summary), "{sql}\n{msg}");
        // The original PostgreSQL wording stays available on the second line.
        assert!(
            msg.lines().nth(1).is_some_and(|l| !l.is_empty()),
            "{sql}\n{msg}"
        );
    }
}

#[tokio::test]
async fn other_database_errors_keep_their_message_without_the_sqlx_prefix() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let msg = error_of(&mut tx, "SELEC 1").await;
    assert_eq!(msg, "syntax error at or near \"SELEC\"");
}

#[tokio::test]
async fn saving_changes_reports_the_readable_message() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let table = TableRef {
        schema: "tableshift_test".into(),
        name: "orders".into(),
    };
    let changes = TableChanges {
        deletes: vec![vec!["1".into()]],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table, &changes).await.unwrap_err();
    assert!(
        err.to_string()
            .starts_with("Can't delete or change this row"),
        "{err}"
    );
}
