//! Copying a row as SQL statements.

use tableshift::db::TableRef;
use tableshift::export::{insert_statement, update_statement};

fn table() -> TableRef {
    TableRef {
        schema: "public".into(),
        name: "My Items".into(),
    }
}

fn columns() -> Vec<String> {
    vec!["id".into(), "name".into(), "Note".into(), "price".into()]
}

fn row() -> Vec<Option<String>> {
    vec![
        Some("9".into()),
        Some("O'Brien".into()),
        None,
        Some("12.50".into()),
    ]
}

#[test]
fn insert_quotes_identifiers_escapes_values_and_keeps_null() {
    assert_eq!(
        insert_statement(&table(), &columns(), &row()),
        r#"INSERT INTO "public"."My Items" ("id", "name", "Note", "price") VALUES ('9', 'O''Brien', NULL, '12.50');"#
    );
}

#[test]
fn update_sets_every_non_key_column_where_the_key_matches() {
    assert_eq!(
        update_statement(&table(), &columns(), &row(), &[0]).as_deref(),
        Some(
            r#"UPDATE "public"."My Items" SET "name" = 'O''Brien', "Note" = NULL, "price" = '12.50' WHERE "id" = '9';"#
        )
    );
}

#[test]
fn update_with_a_composite_key_matches_every_key_column() {
    let sql = update_statement(&table(), &columns(), &row(), &[0, 1]).unwrap();
    assert!(
        sql.ends_with(r#"WHERE "id" = '9' AND "name" = 'O''Brien';"#),
        "{sql}"
    );
}

#[test]
fn update_needs_a_key_without_nulls() {
    assert_eq!(update_statement(&table(), &columns(), &row(), &[]), None);
    assert_eq!(update_statement(&table(), &columns(), &row(), &[2]), None);
}

#[test]
fn update_is_unavailable_when_every_column_is_part_of_the_key() {
    let columns = vec!["a".to_string(), "b".to_string()];
    let row = vec![Some("1".to_string()), Some("2".to_string())];
    assert_eq!(update_statement(&table(), &columns, &row, &[0, 1]), None);
}
