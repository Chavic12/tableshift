//! Exporting rows as JSON: an array of objects with typed values.

use tableshift::export::{json_value, write_json};

#[test]
fn values_keep_their_type_when_the_column_type_is_known() {
    let cases: &[(Option<&str>, Option<&str>, &str)] = &[
        (None, Some("integer"), "null"),
        (Some("42"), Some("integer"), "42"),
        (Some("-7"), Some("bigint"), "-7"),
        (Some("12.50"), Some("numeric(10,2)"), "12.50"),
        (Some("3.25"), Some("double precision"), "3.25"),
        // Not representable as a JSON number: kept as text.
        (Some("NaN"), Some("numeric"), "\"NaN\""),
        (Some("Infinity"), Some("double precision"), "\"Infinity\""),
        (Some("true"), Some("boolean"), "true"),
        (Some("f"), Some("boolean"), "false"),
        (Some(r#"{"a": [1, 2]}"#), Some("jsonb"), r#"{"a":[1,2]}"#),
        (Some("not json"), Some("json"), "\"not json\""),
        // Text stays text, even when it looks like a number.
        (Some("01234"), Some("text"), "\"01234\""),
        (
            Some("say \"hi\"\nñ"),
            Some("character varying(20)"),
            r#""say \"hi\"\nñ""#,
        ),
        // Unknown type (query results): text.
        (Some("42"), None, "\"42\""),
        (Some("{1,2}"), Some("integer[]"), "\"{1,2}\""),
    ];
    for &(value, data_type, expected) in cases {
        assert_eq!(
            json_value(value, data_type),
            expected,
            "{value:?} as {data_type:?}"
        );
    }
}

#[test]
fn rows_become_an_array_of_objects_one_per_line() {
    let columns = vec!["id".to_string(), "name".to_string(), "active".to_string()];
    let types = vec![
        Some("integer".to_string()),
        Some("text".to_string()),
        Some("boolean".to_string()),
    ];
    let rows = vec![
        vec![
            Some("1".to_string()),
            Some("Ana".to_string()),
            Some("true".to_string()),
        ],
        vec![Some("2".to_string()), None, Some("false".to_string())],
    ];
    let mut out = Vec::new();
    write_json(&mut out, &columns, &types, &rows).unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "[\n  {\"id\": 1, \"name\": \"Ana\", \"active\": true},\n  {\"id\": 2, \"name\": null, \"active\": false}\n]\n"
    );
}

#[test]
fn no_rows_is_an_empty_array() {
    let mut out = Vec::new();
    write_json(&mut out, &["id".to_string()], &[None], &[]).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "[]\n");
}

mod database {
    use sqlx::{Connection, PgConnection};
    use tableshift::db::postgres::export_table_json;
    use tableshift::db::{RowView, SortOrder, TableRef};

    #[tokio::test]
    async fn a_table_exports_as_typed_json_across_pages() {
        let url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://localhost/postgres".into());
        let mut conn = PgConnection::connect(&url).await.unwrap();
        let mut tx = conn.begin().await.unwrap();
        for sql in [
            "CREATE SCHEMA tableshift_test",
            "CREATE TABLE tableshift_test.items (id int PRIMARY KEY, price numeric(8,2), active boolean, \
             meta jsonb, note text)",
            r#"INSERT INTO tableshift_test.items VALUES
                (1, 9.90, true, '{"tags": ["a"]}', 'first'),
                (2, NULL, false, NULL, 'say "hi"'),
                (3, 0.50, NULL, '[1, 2]', NULL)"#,
        ] {
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&mut *tx)
                .await
                .unwrap();
        }
        let table = TableRef {
            schema: "tableshift_test".into(),
            name: "items".into(),
        };
        let view = RowView {
            sort: Some(("id".into(), SortOrder::Descending)),
            filters: Vec::new(),
        };

        let mut out = Vec::new();
        // Page size 2 so the three rows span two pages.
        let count = export_table_json(&mut tx, &table, &view, 2, &mut out)
            .await
            .unwrap();
        assert_eq!(count, 3);
        let parsed: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!([
                {"id": 3, "price": 0.50, "active": null, "meta": [1, 2], "note": null},
                {"id": 2, "price": null, "active": false, "meta": null, "note": "say \"hi\""},
                {"id": 1, "price": 9.90, "active": true, "meta": {"tags": ["a"]}, "note": "first"},
            ])
        );
        // numeric keeps its exact digits.
        assert!(String::from_utf8(out).unwrap().contains("\"price\": 9.90"));
    }
}
