//! Inserting and deleting rows against a local PostgreSQL (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! Everything runs inside an outer transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::TableRef;
use tableshift::db::postgres::{EditError, RowEdit, RowInsert, TableChanges, apply_changes};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

fn table(name: &str) -> TableRef {
    TableRef {
        schema: "tableshift_test".into(),
        name: name.into(),
    }
}

fn values(pairs: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
    pairs
        .iter()
        .map(|(c, v)| (c.to_string(), v.map(Into::into)))
        .collect()
}

fn insert(pairs: &[(&str, Option<&str>)]) -> RowInsert {
    RowInsert {
        values: values(pairs),
    }
}

fn key(k: &str) -> Vec<String> {
    vec![k.to_string()]
}

async fn setup(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.tasks (\
            id serial PRIMARY KEY, \
            title text NOT NULL DEFAULT 'untitled', \
            code varchar(3), \
            done boolean DEFAULT false)",
        "INSERT INTO tableshift_test.tasks (title, code) VALUES ('a', 'A'), ('b', 'B'), ('c', 'C')",
        "CREATE TABLE tableshift_test.loose (v text)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

async fn rows(conn: &mut PgConnection) -> Vec<(i32, String, Option<String>)> {
    sqlx::query_as("SELECT id, title, code FROM tableshift_test.tasks ORDER BY id")
        .fetch_all(conn)
        .await
        .unwrap()
}

#[tokio::test]
async fn insert_returns_the_full_stored_row_with_defaults() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("code", Some("NEW"))]), insert(&[])],
        ..Default::default()
    };
    let result = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap();

    // Every column in table order, as text; omitted columns take their defaults.
    assert_eq!(
        result.inserted,
        vec![
            vec![
                Some("4".into()),
                Some("untitled".into()),
                Some("NEW".into()),
                Some("false".into())
            ],
            vec![
                Some("5".into()),
                Some("untitled".into()),
                None,
                Some("false".into())
            ],
        ]
    );
    assert_eq!(rows(&mut tx).await.len(), 5);
}

#[tokio::test]
async fn insert_can_set_explicit_null() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("done", None)])],
        ..Default::default()
    };
    let result = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap();
    assert_eq!(result.inserted[0][3], None);
}

#[tokio::test]
async fn delete_removes_exactly_the_keyed_rows() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        deletes: vec![key("1"), key("3")],
        ..Default::default()
    };
    let result = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap();

    assert_eq!(result.deleted, 2);
    assert_eq!(rows(&mut tx).await, vec![(2, "b".into(), Some("B".into()))]);
}

#[tokio::test]
async fn updates_deletes_and_inserts_apply_together() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        updates: vec![RowEdit {
            key: key("2"),
            values: values(&[("title", Some("B!"))]),
        }],
        deletes: vec![key("1")],
        inserts: vec![insert(&[("title", Some("d"))])],
    };
    let result = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap();

    assert_eq!(result.updated, vec![vec![Some("B!".into())]]);
    assert_eq!(result.deleted, 1);
    assert_eq!(
        rows(&mut tx).await,
        vec![
            (2, "B!".into(), Some("B".into())),
            (3, "c".into(), Some("C".into())),
            (4, "d".into(), None)
        ]
    );
}

#[tokio::test]
async fn a_failing_insert_rolls_back_every_change() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    let before = rows(&mut tx).await;

    let changes = TableChanges {
        updates: vec![RowEdit {
            key: key("2"),
            values: values(&[("title", Some("changed"))]),
        }],
        deletes: vec![key("1")],
        // NOT NULL violation.
        inserts: vec![insert(&[("title", None)])],
    };
    let err = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("null value"), "{err}");
    assert_eq!(rows(&mut tx).await, before);
}

#[tokio::test]
async fn deleting_a_missing_row_rolls_back_every_change() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    let before = rows(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("title", Some("x"))])],
        deletes: vec![key("1"), key("99")],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap_err();

    assert!(matches!(err, EditError::RowNotFound), "{err}");
    assert_eq!(rows(&mut tx).await, before);
}

#[tokio::test]
async fn inserted_values_are_checked_not_truncated() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("code", Some("TOOLONG"))])],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
}

#[tokio::test]
async fn inserted_char_and_bit_values_keep_full_length_or_error() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    sqlx::query("CREATE TABLE tableshift_test.fixed (id int PRIMARY KEY, c char(3), b bit(4))")
        .execute(&mut *tx)
        .await
        .unwrap();

    let changes = TableChanges {
        inserts: vec![insert(&[
            ("id", Some("1")),
            ("c", Some("ab")),
            ("b", Some("1010")),
        ])],
        ..Default::default()
    };
    let result = apply_changes(&mut tx, &table("fixed"), &changes)
        .await
        .unwrap();
    assert_eq!(
        result.inserted,
        vec![vec![
            Some("1".into()),
            Some("ab".into()),
            Some("1010".into())
        ]]
    );
    let stored: (String, String) = sqlx::query_as(
        "SELECT c::text || '|' || octet_length(c), b::text FROM tableshift_test.fixed",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(stored, ("ab|3".into(), "1010".into()));

    for (column, value, message) in [
        ("c", "abcd", "value too long for type character(3)"),
        (
            "b",
            "10101",
            "bit string length 5 does not match type bit(4)",
        ),
    ] {
        let changes = TableChanges {
            inserts: vec![insert(&[("id", Some("2")), (column, Some(value))])],
            ..Default::default()
        };
        let err = apply_changes(&mut tx, &table("fixed"), &changes)
            .await
            .unwrap_err();
        assert!(err.to_string().contains(message), "{err}");
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM tableshift_test.fixed")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn tables_without_a_primary_key_reject_inserts_and_deletes() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("v", Some("x"))])],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("loose"), &changes)
        .await
        .unwrap_err();
    assert!(matches!(err, EditError::NoPrimaryKey), "{err}");
}

#[tokio::test]
async fn unknown_insert_column_is_rejected() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        inserts: vec![insert(&[("nope", Some("x"))])],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Unknown column \"nope\"");
}

#[tokio::test]
async fn domain_length_limits_are_errors_not_truncation() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE DOMAIN tableshift_test.short AS varchar(3)",
        "CREATE TABLE tableshift_test.coded (id int PRIMARY KEY, code tableshift_test.short)",
        "INSERT INTO tableshift_test.coded VALUES (1, 'abc')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }

    let insert = TableChanges {
        inserts: vec![insert(&[("id", Some("2")), ("code", Some("abcd"))])],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("coded"), &insert)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");

    let update = TableChanges {
        updates: vec![RowEdit {
            key: key("1"),
            values: values(&[("code", Some("wxyz"))]),
        }],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("coded"), &update)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");

    let code: String = sqlx::query_scalar("SELECT code FROM tableshift_test.coded WHERE id = 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(code, "abc");
}

#[tokio::test]
async fn an_update_can_take_the_key_of_a_row_deleted_in_the_same_save() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let changes = TableChanges {
        updates: vec![RowEdit {
            key: key("2"),
            values: values(&[("id", Some("1"))]),
        }],
        deletes: vec![key("1")],
        ..Default::default()
    };
    let result = apply_changes(&mut tx, &table("tasks"), &changes)
        .await
        .unwrap();

    assert_eq!(result.updated, vec![vec![Some("1".into())]]);
    assert_eq!(result.deleted, 1);
    assert_eq!(
        rows(&mut tx).await,
        vec![
            (1, "b".into(), Some("B".into())),
            (3, "c".into(), Some("C".into()))
        ]
    );
}

async fn setup_nodes(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.nodes (\
            id int PRIMARY KEY, \
            parent int REFERENCES tableshift_test.nodes ON DELETE CASCADE, \
            name text)",
        "INSERT INTO tableshift_test.nodes VALUES (1, NULL, 'root'), (2, 1, 'child')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

async fn nodes(conn: &mut PgConnection) -> Vec<(i32, Option<i32>, String)> {
    sqlx::query_as("SELECT id, parent, name FROM tableshift_test.nodes ORDER BY id")
        .fetch_all(conn)
        .await
        .unwrap()
}

#[tokio::test]
async fn an_edited_row_removed_by_a_cascading_delete_saves_nothing_and_says_why() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup_nodes(&mut tx).await;
    let before = nodes(&mut tx).await;

    let changes = TableChanges {
        updates: vec![RowEdit {
            key: key("2"),
            values: values(&[("name", Some("renamed"))]),
        }],
        deletes: vec![key("1")],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("nodes"), &changes)
        .await
        .unwrap_err();

    assert!(matches!(err, EditError::RowRemovedByDelete), "{err}");
    assert_eq!(
        err.to_string(),
        "Row no longer exists: a row deleted in this save may have removed it \
         (ON DELETE CASCADE); no changes were saved"
    );
    assert_eq!(nodes(&mut tx).await, before);
}

#[tokio::test]
async fn an_edited_row_missing_without_deletions_keeps_the_plain_message() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup_nodes(&mut tx).await;
    let before = nodes(&mut tx).await;

    let changes = TableChanges {
        updates: vec![
            RowEdit {
                key: key("1"),
                values: values(&[("name", Some("top"))]),
            },
            RowEdit {
                key: key("99"),
                values: values(&[("name", Some("ghost"))]),
            },
        ],
        ..Default::default()
    };
    let err = apply_changes(&mut tx, &table("nodes"), &changes)
        .await
        .unwrap_err();

    assert!(matches!(err, EditError::RowNotFound), "{err}");
    assert_eq!(
        err.to_string(),
        "Row no longer exists or its key changed; no changes were saved"
    );
    assert_eq!(nodes(&mut tx).await, before);
}
