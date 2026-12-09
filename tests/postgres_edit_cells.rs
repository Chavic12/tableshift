//! Cell editing against a local PostgreSQL (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! Everything runs inside an outer transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::TableRef;
use tableshift::db::postgres::{ColumnInfo, EditError, RowEdit, apply_edits, table_columns};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

fn table(name: &str) -> TableRef {
    TableRef {
        schema: "tableshift_test".into(),
        name: name.into(),
    }
}

fn edit(key: &[&str], column: &str, value: Option<&str>) -> RowEdit {
    edit_row(key, &[(column, value)])
}

fn edit_row(key: &[&str], values: &[(&str, Option<&str>)]) -> RowEdit {
    RowEdit {
        key: key.iter().map(|k| k.to_string()).collect(),
        values: values
            .iter()
            .map(|(c, v)| (c.to_string(), v.map(Into::into)))
            .collect(),
    }
}

async fn setup(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        r#"CREATE TABLE tableshift_test."My Items" (id int PRIMARY KEY, "Label" text, price numeric(10,2))"#,
        r#"INSERT INTO tableshift_test."My Items" VALUES (1, 'one', 9.50), (2, 'two', 0), (3, 'three', NULL)"#,
        "CREATE TABLE tableshift_test.pairs (a text, note text, b int, PRIMARY KEY (a, b))",
        "INSERT INTO tableshift_test.pairs VALUES ('x', 'first', 1), ('x', 'second', 2)",
        "CREATE TABLE tableshift_test.loose (v text)",
        "INSERT INTO tableshift_test.loose VALUES ('a')",
        "CREATE TABLE tableshift_test.short (id int PRIMARY KEY, code varchar(5), flags bit(3))",
        "INSERT INTO tableshift_test.short VALUES (1, 'abc', B'101')",
        "CREATE TABLE tableshift_test.covered (id int, v text, PRIMARY KEY (id) INCLUDE (v))",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

async fn items(conn: &mut PgConnection) -> Vec<(i32, Option<String>, Option<String>)> {
    sqlx::query_as(r#"SELECT id, "Label", price::text FROM tableshift_test."My Items" ORDER BY id"#)
        .fetch_all(conn)
        .await
        .unwrap()
}

#[tokio::test]
async fn table_columns_reports_types_and_primary_key() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let columns = table_columns(&mut tx, &table("My Items")).await.unwrap();
    let col = |name: &str, data_type: &str, base_type: &str, is_primary_key| ColumnInfo {
        name: name.into(),
        data_type: data_type.into(),
        base_type: base_type.into(),
        is_primary_key,
    };
    assert_eq!(
        columns,
        vec![
            col("id", "integer", "integer", true),
            col("Label", "text", "text", false),
            col("price", "numeric(10,2)", "numeric", false),
        ]
    );

    // INCLUDE columns are stored in the key index but are not part of the key.
    let covered = table_columns(&mut tx, &table("covered")).await.unwrap();
    let keys: Vec<_> = covered
        .iter()
        .filter(|c| c.is_primary_key)
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(keys, ["id"]);

    let pairs = table_columns(&mut tx, &table("pairs")).await.unwrap();
    let keys: Vec<_> = pairs
        .iter()
        .filter(|c| c.is_primary_key)
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(keys, ["a", "b"]);
}

#[tokio::test]
async fn updates_only_the_targeted_cells_including_null_and_quotes() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let updated = apply_edits(
        &mut tx,
        &table("My Items"),
        &[
            edit(&["1"], "Label", Some("O'Brien \"quoted\"")),
            edit(&["2"], "price", Some("12.345")),
            edit(&["3"], "Label", None),
        ],
    )
    .await
    .unwrap();

    // Values come back as stored, after the server's own normalization (numeric(10,2) rounds).
    assert_eq!(
        updated,
        vec![
            vec![Some("O'Brien \"quoted\"".into())],
            vec![Some("12.35".into())],
            vec![None]
        ]
    );
    assert_eq!(
        items(&mut tx).await,
        vec![
            (1, Some("O'Brien \"quoted\"".into()), Some("9.50".into())),
            (2, Some("two".into()), Some("12.35".into())),
            (3, None, None),
        ]
    );
}

#[tokio::test]
async fn composite_primary_key_targets_one_row() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    apply_edits(
        &mut tx,
        &table("pairs"),
        &[edit(&["x", "2"], "note", Some("changed"))],
    )
    .await
    .unwrap();

    let notes: Vec<(String,)> = sqlx::query_as("SELECT note FROM tableshift_test.pairs ORDER BY b")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(notes, vec![("first".into(),), ("changed".into(),)]);
}

#[tokio::test]
async fn invalid_value_rolls_back_every_edit() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    let before = items(&mut tx).await;

    let err = apply_edits(
        &mut tx,
        &table("My Items"),
        &[
            edit(&["1"], "Label", Some("kept?")),
            edit(&["2"], "price", Some("not a number")),
        ],
    )
    .await
    .unwrap_err();

    assert!(matches!(err, EditError::Database(_)), "{err}");
    assert!(err.to_string().contains("numeric"), "{err}");
    assert_eq!(items(&mut tx).await, before);
}

#[tokio::test]
async fn missing_row_rolls_back_every_edit() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    let before = items(&mut tx).await;

    let err = apply_edits(
        &mut tx,
        &table("My Items"),
        &[
            edit(&["1"], "Label", Some("kept?")),
            edit(&["99"], "Label", Some("ghost")),
        ],
    )
    .await
    .unwrap_err();

    assert!(matches!(err, EditError::RowNotFound), "{err}");
    assert_eq!(
        err.to_string(),
        "Row no longer exists or its key changed; no changes were saved"
    );
    assert_eq!(items(&mut tx).await, before);
}

#[tokio::test]
async fn table_without_primary_key_is_not_editable() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let err = apply_edits(&mut tx, &table("loose"), &[edit(&["a"], "v", Some("b"))])
        .await
        .unwrap_err();
    assert!(matches!(err, EditError::NoPrimaryKey), "{err}");
    assert_eq!(
        err.to_string(),
        "Table has no primary key; editing is disabled"
    );
}

#[tokio::test]
async fn unknown_column_and_wrong_key_length_are_rejected() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let err = apply_edits(
        &mut tx,
        &table("My Items"),
        &[edit(&["1"], "nope", Some("x"))],
    )
    .await
    .unwrap_err();
    assert_eq!(err.to_string(), "Unknown column \"nope\"");

    let err = apply_edits(&mut tx, &table("pairs"), &[edit(&["x"], "note", Some("x"))])
        .await
        .unwrap_err();
    assert_eq!(
        err.to_string(),
        "Row key has 1 values but the primary key has 2 columns"
    );
}

#[tokio::test]
async fn too_long_value_is_an_error_not_a_silent_truncation() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let err = apply_edits(
        &mut tx,
        &table("short"),
        &[edit(&["1"], "code", Some("abcdefghij"))],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");

    let err = apply_edits(
        &mut tx,
        &table("short"),
        &[edit(&["1"], "flags", Some("11111"))],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("length"), "{err}");

    let row: (String, String) =
        sqlx::query_as("SELECT code, flags::text FROM tableshift_test.short")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(row, ("abc".into(), "101".into()));
}

#[tokio::test]
async fn every_key_column_of_a_row_can_change_together() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let stored = apply_edits(
        &mut tx,
        &table("pairs"),
        &[edit_row(
            &["x", "2"],
            &[("a", Some("y")), ("b", Some("20")), ("note", Some("moved"))],
        )],
    )
    .await
    .unwrap();
    assert_eq!(
        stored,
        vec![vec![
            Some("y".into()),
            Some("20".into()),
            Some("moved".into())
        ]]
    );

    let rows: Vec<(String, i32, String)> =
        sqlx::query_as("SELECT a, b, note FROM tableshift_test.pairs ORDER BY a, b")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![
            ("x".into(), 1, "first".into()),
            ("y".into(), 20, "moved".into())
        ]
    );
}

#[tokio::test]
async fn too_long_value_in_a_domain_over_a_domain_is_an_error_not_a_truncation() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    for sql in [
        "CREATE DOMAIN tableshift_test.d3 AS varchar(3)",
        "CREATE DOMAIN tableshift_test.dd3 AS tableshift_test.d3",
        "CREATE TABLE tableshift_test.deep (id int PRIMARY KEY, code tableshift_test.dd3)",
        "INSERT INTO tableshift_test.deep VALUES (1, 'abc')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }

    let err = apply_edits(
        &mut tx,
        &table("deep"),
        &[edit(&["1"], "code", Some("abcdef"))],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");

    let code: (String,) = sqlx::query_as("SELECT code FROM tableshift_test.deep")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(code, ("abc".into(),));
}

async fn run_all(conn: &mut PgConnection, statements: &[&str]) {
    for sql in statements {
        sqlx::query(sqlx::AssertSqlSafe(*sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

async fn text_of(conn: &mut PgConnection, sql: &str) -> String {
    let (value,): (String,) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .fetch_one(conn)
        .await
        .unwrap();
    value
}

#[tokio::test]
async fn char_column_keeps_the_full_value_and_rejects_too_long() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    run_all(
        &mut tx,
        &[
            "CREATE TABLE tableshift_test.fixed (id int PRIMARY KEY, c char(3))",
            "INSERT INTO tableshift_test.fixed VALUES (1, 'xyz')",
        ],
    )
    .await;

    let stored = apply_edits(&mut tx, &table("fixed"), &[edit(&["1"], "c", Some("ab"))])
        .await
        .unwrap();
    assert_eq!(stored, vec![vec![Some("ab".into())]]);
    let c = text_of(
        &mut tx,
        "SELECT c::text || '|' || octet_length(c) FROM tableshift_test.fixed",
    )
    .await;
    assert_eq!(c, "ab|3");

    let err = apply_edits(&mut tx, &table("fixed"), &[edit(&["1"], "c", Some("abcd"))])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
    assert_eq!(
        text_of(&mut tx, "SELECT c::text FROM tableshift_test.fixed").await,
        "ab"
    );
}

#[tokio::test]
async fn domain_over_domain_over_char_keeps_the_full_value() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    for sql in [
        "CREATE DOMAIN tableshift_test.dc AS char(3)",
        "CREATE DOMAIN tableshift_test.ddc AS tableshift_test.dc",
        "CREATE TABLE tableshift_test.ch (id int PRIMARY KEY, c tableshift_test.ddc)",
        "INSERT INTO tableshift_test.ch VALUES (1, 'xyz')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    apply_edits(&mut tx, &table("ch"), &[edit(&["1"], "c", Some("ab"))])
        .await
        .unwrap();
    let c: (String,) = sqlx::query_as("SELECT c::text FROM tableshift_test.ch")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(c.0.trim_end(), "ab");
    let err = apply_edits(&mut tx, &table("ch"), &[edit(&["1"], "c", Some("abcd"))])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
}

#[tokio::test]
async fn bit_and_bit_array_columns_store_full_values() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    run_all(
        &mut tx,
        &[
            "CREATE TABLE tableshift_test.bits (id int PRIMARY KEY, b bit(4), bs bit(4)[], cs char(3)[])",
            "INSERT INTO tableshift_test.bits VALUES (1, B'0000', '{0000}', '{xyz}')",
        ],
    )
    .await;

    apply_edits(
        &mut tx,
        &table("bits"),
        &[edit_row(
            &["1"],
            &[
                ("b", Some("1010")),
                ("bs", Some("{1010,0001}")),
                ("cs", Some("{ab,abc}")),
            ],
        )],
    )
    .await
    .unwrap();
    let row = text_of(
        &mut tx,
        "SELECT b::text || ' ' || bs::text || ' ' || cs::text FROM tableshift_test.bits",
    )
    .await;
    assert_eq!(row, "1010 {1010,0001} {\"ab \",abc}");

    let err = apply_edits(&mut tx, &table("bits"), &[edit(&["1"], "b", Some("10101"))])
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("does not match type bit(4)"),
        "{err}"
    );
    let err = apply_edits(
        &mut tx,
        &table("bits"),
        &[edit(&["1"], "cs", Some("{abcd}"))],
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
    assert_eq!(
        text_of(&mut tx, "SELECT b::text FROM tableshift_test.bits").await,
        "1010"
    );
}

#[tokio::test]
async fn char_and_bit_primary_keys_still_locate_their_row() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    run_all(
        &mut tx,
        &[
            "CREATE TABLE tableshift_test.ck (k char(3) PRIMARY KEY, v text)",
            "INSERT INTO tableshift_test.ck VALUES ('ab', 'old')",
            "CREATE TABLE tableshift_test.bk (k bit(4) PRIMARY KEY, v text)",
            "INSERT INTO tableshift_test.bk VALUES (B'1010', 'old')",
        ],
    )
    .await;

    apply_edits(&mut tx, &table("ck"), &[edit(&["ab"], "v", Some("new"))])
        .await
        .unwrap();
    apply_edits(&mut tx, &table("bk"), &[edit(&["1010"], "v", Some("new"))])
        .await
        .unwrap();
    assert_eq!(
        text_of(&mut tx, "SELECT v FROM tableshift_test.ck").await,
        "new"
    );
    assert_eq!(
        text_of(&mut tx, "SELECT v FROM tableshift_test.bk").await,
        "new"
    );
}
