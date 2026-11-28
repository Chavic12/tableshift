//! CSV export: field escaping, and whole-table export in pages (`DATABASE_URL`, default `postgres://localhost/postgres`).

use sqlx::{Connection, PgConnection};
use tableshift::db::postgres::export_table_csv;
use tableshift::db::{Filter, FilterOp, RowView, SortOrder, TableRef};
use tableshift::export::{csv_field, write_csv};

#[test]
fn fields_are_quoted_only_when_needed() {
    assert_eq!(csv_field(Some("plain")), "plain");
    assert_eq!(csv_field(Some("a,b")), "\"a,b\"");
    assert_eq!(csv_field(Some("say \"hi\"")), "\"say \"\"hi\"\"\"");
    assert_eq!(csv_field(Some("two\nlines")), "\"two\nlines\"");
    assert_eq!(csv_field(Some("cr\rhere")), "\"cr\rhere\"");
    assert_eq!(csv_field(Some(" padded ")), "\" padded \"");
    assert_eq!(csv_field(Some("ñandú €")), "ñandú €");
}

#[test]
fn null_is_an_empty_field_and_empty_text_is_quoted() {
    assert_eq!(csv_field(None), "");
    assert_eq!(csv_field(Some("")), "\"\"");
}

#[test]
fn write_csv_adds_a_bom_header_and_crlf_lines() {
    let mut out = Vec::new();
    let columns = vec!["id".to_string(), "name, full".to_string()];
    let rows = vec![
        vec![Some("1".to_string()), None],
        vec![Some("2".to_string()), Some("x".to_string())],
    ];
    write_csv(&mut out, &columns, &rows).unwrap();
    // The UTF-8 byte order mark makes Excel read accents correctly.
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "\u{feff}id,\"name, full\"\r\n1,\r\n2,x\r\n"
    );
}

fn database_url() -> String {
    std::env::var("DATABASE_URL").unwrap_or_else(|_| "postgres://localhost/postgres".into())
}

#[tokio::test]
async fn exports_every_row_of_the_view_across_pages() {
    let mut conn = PgConnection::connect(&database_url()).await.unwrap();
    let mut tx = conn.begin().await.unwrap();
    for sql in [
        "CREATE SCHEMA tableshift_test",
        "CREATE TABLE tableshift_test.items (id int PRIMARY KEY, name text, qty int)",
        "INSERT INTO tableshift_test.items SELECT g, 'item ' || g, g % 3 FROM generate_series(1, 25) g",
        "UPDATE tableshift_test.items SET name = 'a, \"quoted\" one' WHERE id = 3",
        "UPDATE tableshift_test.items SET name = NULL WHERE id = 6",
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
    // qty = 0 keeps ids 3, 6, …, 24 (8 rows); descending id; pages of 3 force several round trips.
    let view = RowView {
        sort: Some(("id".into(), SortOrder::Descending)),
        filters: vec![Filter {
            column: "qty".into(),
            op: FilterOp::Equals,
            value: "0".into(),
        }],
    };

    let mut out = Vec::new();
    let count = export_table_csv(&mut tx, &table, &view, 3, &mut out)
        .await
        .unwrap();

    assert_eq!(count, 8);
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.trim_start_matches('\u{feff}').split("\r\n").collect();
    assert_eq!(
        lines,
        [
            "id,name,qty",
            "24,item 24,0",
            "21,item 21,0",
            "18,item 18,0",
            "15,item 15,0",
            "12,item 12,0",
            "9,item 9,0",
            "6,,0",
            "3,\"a, \"\"quoted\"\" one\",0",
            "",
        ]
    );
}

#[test]
fn a_row_copies_as_tab_separated_values() {
    use tableshift::export::row_to_tsv;
    let row = vec![
        Some("1".to_string()),
        None,
        Some("a\tb".to_string()),
        Some("two\nlines".to_string()),
        Some("plain".to_string()),
    ];
    // NULL is an empty field; values with tabs, quotes or line breaks are quoted.
    assert_eq!(row_to_tsv(&row), "1\t\t\"a\tb\"\t\"two\nlines\"\tplain");
}
