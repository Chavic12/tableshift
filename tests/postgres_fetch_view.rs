//! Sorted and filtered paging against a local PostgreSQL (`DATABASE_URL`, default `postgres://localhost/postgres`).
//! Everything runs inside a transaction that is rolled back.

use sqlx::{Connection, PgConnection};
use tableshift::db::postgres::fetch_rows;
use tableshift::db::{Filter, FilterOp, RowView, SortOrder, TableRef};

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

fn table() -> TableRef {
    TableRef {
        schema: "tableshift_test".into(),
        name: "items".into(),
    }
}

async fn setup(conn: &mut PgConnection) {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.items (id int PRIMARY KEY, name text, qty int)",
        "INSERT INTO tableshift_test.items VALUES \
            (1, 'Apple', 10), (2, 'banana', 2), (3, '50% off', NULL), (4, 'Pineapple', 10), (5, NULL, 7)",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
}

fn filter(column: &str, op: FilterOp, value: &str) -> RowView {
    RowView {
        sort: None,
        filters: vec![Filter {
            column: column.into(),
            op,
            value: value.into(),
        }],
    }
}

/// First column (id) of every returned row.
async fn ids(conn: &mut PgConnection, view: &RowView) -> Vec<String> {
    fetch_rows(conn, &table(), view, 100, 0)
        .await
        .unwrap()
        .rows
        .into_iter()
        .map(|row| row[0].clone().unwrap())
        .collect()
}

#[tokio::test]
async fn sorts_by_a_column_numerically_with_the_key_breaking_ties() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let desc = RowView {
        sort: Some(("qty".into(), SortOrder::Descending)),
        filters: vec![],
    };
    // Descending puts NULL first (PostgreSQL default); ties on qty=10 fall back to id.
    assert_eq!(ids(&mut tx, &desc).await, ["3", "1", "4", "5", "2"]);

    let asc = RowView {
        sort: Some(("qty".into(), SortOrder::Ascending)),
        filters: vec![],
    };
    assert_eq!(ids(&mut tx, &asc).await, ["2", "5", "1", "4", "3"]);
}

#[tokio::test]
async fn filters_with_each_operator() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    assert_eq!(
        ids(&mut tx, &filter("qty", FilterOp::Equals, "10")).await,
        ["1", "4"]
    );
    // SQL semantics: NULL is neither equal nor not-equal to a value.
    assert_eq!(
        ids(&mut tx, &filter("qty", FilterOp::NotEquals, "10")).await,
        ["2", "5"]
    );
    assert_eq!(
        ids(&mut tx, &filter("qty", FilterOp::GreaterThan, "5")).await,
        ["1", "4", "5"]
    );
    assert_eq!(
        ids(&mut tx, &filter("qty", FilterOp::LessThan, "5")).await,
        ["2"]
    );
    assert_eq!(
        ids(&mut tx, &filter("name", FilterOp::Contains, "APPLE")).await,
        ["1", "4"]
    );
    assert_eq!(
        ids(&mut tx, &filter("name", FilterOp::IsNull, "")).await,
        ["5"]
    );
    assert_eq!(
        ids(&mut tx, &filter("qty", FilterOp::IsNotNull, "")).await,
        ["1", "2", "4", "5"]
    );
}

#[tokio::test]
async fn contains_treats_wildcards_and_quotes_literally() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    assert_eq!(
        ids(&mut tx, &filter("name", FilterOp::Contains, "50%")).await,
        ["3"]
    );
    assert_eq!(
        ids(&mut tx, &filter("name", FilterOp::Contains, "%")).await,
        ["3"]
    );
    assert!(
        ids(&mut tx, &filter("name", FilterOp::Contains, "_"))
            .await
            .is_empty()
    );
    assert!(
        ids(
            &mut tx,
            &filter("name", FilterOp::Contains, "'; DROP TABLE x; --")
        )
        .await
        .is_empty()
    );
}

#[tokio::test]
async fn filter_sort_and_paging_combine() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let view = RowView {
        sort: Some(("qty".into(), SortOrder::Ascending)),
        filters: vec![Filter {
            column: "name".into(),
            op: FilterOp::IsNotNull,
            value: String::new(),
        }],
    };
    let first = fetch_rows(&mut tx, &table(), &view, 2, 0).await.unwrap();
    let rest = fetch_rows(&mut tx, &table(), &view, 2, 2).await.unwrap();
    let ids: Vec<_> = first
        .rows
        .iter()
        .chain(&rest.rows)
        .map(|row| row[0].clone().unwrap())
        .collect();
    // Ascending puts NULL qty last; the key breaks the tie between the two qty=10 rows.
    assert_eq!(ids, ["2", "1", "4", "3"]);
}

#[tokio::test]
async fn value_of_the_wrong_type_is_a_clear_error() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let err = fetch_rows(
        &mut tx,
        &table(),
        &filter("qty", FilterOp::Equals, "ten"),
        10,
        0,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("integer"), "{err}");
}

#[tokio::test]
async fn unknown_column_is_rejected() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;

    let sort = RowView {
        sort: Some(("nope".into(), SortOrder::Ascending)),
        filters: vec![],
    };
    let err = fetch_rows(&mut tx, &table(), &sort, 10, 0)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("nope"), "{err}");

    let err = fetch_rows(
        &mut tx,
        &table(),
        &filter("x\"; --", FilterOp::Equals, "1"),
        10,
        0,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("x\"; --"), "{err}");
}

#[tokio::test]
async fn contains_works_without_standard_conforming_strings() {
    // Fresh connection: sqlx caches prepared statements per connection.
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    sqlx::query("SET LOCAL standard_conforming_strings = off")
        .execute(&mut *tx)
        .await
        .unwrap();
    setup(&mut tx).await;

    assert_eq!(
        ids(&mut tx, &filter("name", FilterOp::Contains, "50%")).await,
        ["3"]
    );
}

#[tokio::test]
async fn several_conditions_combine_with_and() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    setup(&mut tx).await;
    let cond = |column: &str, op, value: &str| Filter {
        column: column.into(),
        op,
        value: value.into(),
    };

    // Two value conditions: parameters $3 and $4.
    let view = RowView {
        sort: None,
        filters: vec![
            cond("qty", FilterOp::Equals, "10"),
            cond("name", FilterOp::Contains, "pine"),
        ],
    };
    assert_eq!(ids(&mut tx, &view).await, ["4"]);

    // A condition without a value in the middle must not shift the parameter numbers.
    let view = RowView {
        sort: Some(("id".into(), SortOrder::Descending)),
        filters: vec![
            cond("qty", FilterOp::GreaterThan, "1"),
            cond("name", FilterOp::IsNotNull, ""),
            cond("name", FilterOp::NotEquals, "Apple"),
        ],
    };
    assert_eq!(ids(&mut tx, &view).await, ["4", "2"]);
}

async fn setup_typed(conn: &mut PgConnection) -> TableRef {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.typed (id int PRIMARY KEY, flags bit(4), doc json)",
        "INSERT INTO tableshift_test.typed VALUES \
            (1, B'1010', '{\"b\": 2, \"a\": 1}'), (2, B'0111', '[1]'), (3, B'1111', '{\"a\": 0}')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    TableRef {
        schema: "tableshift_test".into(),
        name: "typed".into(),
    }
}

async fn typed_ids(conn: &mut PgConnection, table: &TableRef, view: &RowView) -> Vec<String> {
    fetch_rows(conn, table, view, 100, 0)
        .await
        .unwrap()
        .rows
        .into_iter()
        .map(|row| row[0].clone().unwrap())
        .collect()
}

#[tokio::test]
async fn bit_columns_match_their_full_value() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let typed = setup_typed(&mut tx).await;

    let equals = filter("flags", FilterOp::Equals, "1010");
    assert_eq!(typed_ids(&mut tx, &typed, &equals).await, vec!["1"]);
    let not_equals = filter("flags", FilterOp::NotEquals, "1010");
    assert_eq!(
        typed_ids(&mut tx, &typed, &not_equals).await,
        vec!["2", "3"]
    );
}

#[tokio::test]
async fn json_columns_filter_and_sort() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let typed = setup_typed(&mut tx).await;

    // Same object, keys in another order and spacing.
    let equals = filter("doc", FilterOp::Equals, r#"{"a":1,"b":2}"#);
    assert_eq!(typed_ids(&mut tx, &typed, &equals).await, vec!["1"]);
    let not_equals = filter("doc", FilterOp::NotEquals, "[1]");
    assert_eq!(
        typed_ids(&mut tx, &typed, &not_equals).await,
        vec!["1", "3"]
    );
    let greater = filter("doc", FilterOp::GreaterThan, r#"{"a":0}"#);
    assert_eq!(typed_ids(&mut tx, &typed, &greater).await, vec!["1"]);

    let sorted = RowView {
        sort: Some(("doc".into(), SortOrder::Ascending)),
        filters: Vec::new(),
    };
    // jsonb order: arrays before objects, then fewer keys first.
    assert_eq!(
        typed_ids(&mut tx, &typed, &sorted).await,
        vec!["2", "3", "1"]
    );
}

/// Rare types: a domain over a domain over json, a bit(4)[] column and a json value
/// holding `\u0000` (which jsonb cannot represent).
async fn setup_rare(conn: &mut PgConnection) -> TableRef {
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE DOMAIN tableshift_test.dj AS json",
        "CREATE DOMAIN tableshift_test.ddj AS tableshift_test.dj",
        "CREATE TABLE tableshift_test.rare \
            (id int PRIMARY KEY, deep tableshift_test.ddj, bits bit(4)[], doc json)",
        r#"INSERT INTO tableshift_test.rare VALUES
            (1, '{"b": 2, "a": 1}', '{1010,0001}', '{"a": 1}'),
            (2, '[1]', '{1010}', '{"s": "x\u0000y"}'),
            (3, '{"a": 0}', '{0001,1010}', '[1]')"#,
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await
            .unwrap();
    }
    TableRef {
        schema: "tableshift_test".into(),
        name: "rare".into(),
    }
}

fn sorted_by(column: &str) -> RowView {
    RowView {
        sort: Some((column.into(), SortOrder::Ascending)),
        filters: Vec::new(),
    }
}

#[tokio::test]
async fn domain_over_domain_over_json_filters_and_sorts() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let rare = setup_rare(&mut tx).await;

    let equals = filter("deep", FilterOp::Equals, r#"{"a":1,"b":2}"#);
    assert_eq!(typed_ids(&mut tx, &rare, &equals).await, vec!["1"]);
    let not_equals = filter("deep", FilterOp::NotEquals, "[1]");
    assert_eq!(typed_ids(&mut tx, &rare, &not_equals).await, vec!["1", "3"]);
    let greater = filter("deep", FilterOp::GreaterThan, r#"{"a":0}"#);
    assert_eq!(typed_ids(&mut tx, &rare, &greater).await, vec!["1"]);
    let less = filter("deep", FilterOp::LessThan, r#"{"a":0}"#);
    assert_eq!(typed_ids(&mut tx, &rare, &less).await, vec!["2"]);
    assert_eq!(
        typed_ids(&mut tx, &rare, &sorted_by("deep")).await,
        vec!["2", "3", "1"]
    );
}

#[tokio::test]
async fn bit_array_columns_match_their_full_values() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let rare = setup_rare(&mut tx).await;

    let equals = filter("bits", FilterOp::Equals, "{1010,0001}");
    assert_eq!(typed_ids(&mut tx, &rare, &equals).await, vec!["1"]);
    let not_equals = filter("bits", FilterOp::NotEquals, "{1010,0001}");
    assert_eq!(typed_ids(&mut tx, &rare, &not_equals).await, vec!["2", "3"]);
    let greater = filter("bits", FilterOp::GreaterThan, "{1010}");
    assert_eq!(typed_ids(&mut tx, &rare, &greater).await, vec!["1"]);
    assert_eq!(
        typed_ids(&mut tx, &rare, &sorted_by("bits")).await,
        vec!["3", "2", "1"]
    );
}

#[tokio::test]
async fn json_holding_a_nul_escape_does_not_break_filters_or_sorting() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    let rare = setup_rare(&mut tx).await;

    // Other rows still compare semantically (key order and spacing ignored).
    let equals = filter("doc", FilterOp::Equals, r#"{ "a" : 1 }"#);
    assert_eq!(typed_ids(&mut tx, &rare, &equals).await, vec!["1"]);
    let not_equals = filter("doc", FilterOp::NotEquals, "[1]");
    assert_eq!(typed_ids(&mut tx, &rare, &not_equals).await, vec!["1", "2"]);
    // The row holding `\u0000` is found by its own value…
    let nul = filter("doc", FilterOp::Equals, r#"{"s":"x\u0000y"}"#);
    assert_eq!(typed_ids(&mut tx, &rare, &nul).await, vec!["2"]);
    // …and by contains.
    let contains = filter("doc", FilterOp::Contains, r"\u0000");
    assert_eq!(typed_ids(&mut tx, &rare, &contains).await, vec!["2"]);
    // jsonb order: arrays first, then objects by key count, then keys ("a" < "s").
    assert_eq!(
        typed_ids(&mut tx, &rare, &sorted_by("doc")).await,
        vec!["3", "1", "2"]
    );
}

#[tokio::test]
async fn char_columns_and_domains_over_them_filter_by_their_full_value() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE DOMAIN tableshift_test.dc AS char(3)",
        "CREATE DOMAIN tableshift_test.ddc AS tableshift_test.dc",
        "CREATE TABLE tableshift_test.chars \
            (id int PRIMARY KEY, c char(3), dd tableshift_test.ddc, ca char(3)[])",
        "INSERT INTO tableshift_test.chars VALUES \
            (1, 'ab', 'ab', '{ab,xyz}'), (2, 'a', 'a', '{a}'), (3, 'abc', 'abc', '{abc}')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let chars = TableRef {
        schema: "tableshift_test".into(),
        name: "chars".into(),
    };
    for column in ["c", "dd"] {
        let equals = filter(column, FilterOp::Equals, "ab");
        assert_eq!(
            typed_ids(&mut tx, &chars, &equals).await,
            vec!["1"],
            "{column} ="
        );
        let not_equals = filter(column, FilterOp::NotEquals, "ab");
        assert_eq!(
            typed_ids(&mut tx, &chars, &not_equals).await,
            vec!["2", "3"],
            "{column} <>"
        );
        let greater = filter(column, FilterOp::GreaterThan, "ab");
        assert_eq!(
            typed_ids(&mut tx, &chars, &greater).await,
            vec!["3"],
            "{column} >"
        );
    }
    let array = filter("ca", FilterOp::Equals, "{ab,xyz}");
    assert_eq!(typed_ids(&mut tx, &chars, &array).await, vec!["1"]);
}

#[tokio::test]
async fn jsonb_filters_do_not_rewrite_a_nul_escape() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.docs (id int PRIMARY KEY, doc jsonb)",
        "INSERT INTO tableshift_test.docs VALUES (1, '\"\\ufffd\"'), (2, '{\"a\": 1}')",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    let docs = TableRef {
        schema: "tableshift_test".into(),
        name: "docs".into(),
    };
    let plain = filter("doc", FilterOp::Equals, r#"{"a":1}"#);
    assert_eq!(typed_ids(&mut tx, &docs, &plain).await, vec!["2"]);
    // jsonb cannot hold \u0000, so the filter value is rejected instead of matching U+FFFD.
    // (Last: the error aborts the transaction.)
    let nul = filter("doc", FilterOp::Equals, r#""\u0000""#);
    let err = fetch_rows(&mut tx, &docs, &nul, 100, 0).await.unwrap_err();
    assert!(err.to_string().contains("Unicode escape"), "{err}");
}
