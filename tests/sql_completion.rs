//! SQL autocompletion: keywords, tables, and columns of the tables in the query.

use tableshift::completion::{SchemaIndex, SuggestionKind, suggest, word_start};

fn index() -> SchemaIndex {
    SchemaIndex::new(vec![
        ("public".into(), "customers".into(), "id".into()),
        ("public".into(), "customers".into(), "name".into()),
        ("public".into(), "customers".into(), "email".into()),
        ("public".into(), "orders".into(), "id".into()),
        ("public".into(), "orders".into(), "customer_id".into()),
        ("public".into(), "orders".into(), "status".into()),
        ("analytics".into(), "page_views".into(), "path".into()),
    ])
}

/// Labels suggested with the cursor at the `|` marker.
fn labels(sql_with_cursor: &str) -> Vec<String> {
    let offset = sql_with_cursor.find('|').expect("cursor marker");
    let sql = sql_with_cursor.replace('|', "");
    suggest(&index(), &sql, offset)
        .into_iter()
        .map(|s| s.label)
        .collect()
}

#[test]
fn keywords_complete_and_follow_the_typed_case() {
    assert!(labels("SEL|").contains(&"SELECT".to_string()));
    assert!(labels("sel|").contains(&"select".to_string()));
    assert!(labels("select * fr|").contains(&"from".to_string()));
}

#[test]
fn tables_complete_with_schema_outside_public() {
    assert_eq!(labels("SELECT * FROM cu|"), ["customers"]);
    assert_eq!(labels("SELECT * FROM page|"), ["analytics.page_views"]);
}

#[test]
fn columns_come_from_tables_named_in_the_query() {
    let found = labels("SELECT st| FROM orders");
    assert_eq!(found, ["status"]);
    // `email` belongs to customers, which the query does not use.
    assert!(labels("SELECT em| FROM orders").is_empty());
    assert_eq!(
        labels("SELECT em| FROM orders JOIN customers ON true"),
        ["email"]
    );
}

#[test]
fn after_a_dot_only_that_tables_columns_are_suggested() {
    assert_eq!(
        labels("SELECT o.| FROM orders o"),
        ["customer_id", "id", "status"]
    );
    assert_eq!(
        labels("SELECT c.na| FROM orders o JOIN customers AS c ON c.id = o.customer_id"),
        ["name"]
    );
    assert_eq!(labels("SELECT orders.st| FROM orders"), ["status"]);
    assert!(labels("SELECT x.| FROM orders o").is_empty());
}

#[test]
fn suggestions_are_ordered_columns_then_tables_then_keywords() {
    let index = SchemaIndex::new(vec![
        ("public".into(), "orders".into(), "order_no".into()),
        ("public".into(), "ordinal".into(), "id".into()),
    ]);
    let sql = "SELECT or FROM orders";
    let kinds: Vec<_> = suggest(&index, sql, "SELECT or".len())
        .into_iter()
        .map(|s| (s.label, s.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("order_no".to_string(), SuggestionKind::Column),
            ("orders".to_string(), SuggestionKind::Table),
            ("ordinal".to_string(), SuggestionKind::Table),
            // `or` itself is what is already typed, so it is not offered.
            ("order".to_string(), SuggestionKind::Keyword),
        ]
    );
}

#[test]
fn nothing_is_suggested_without_a_prefix_or_inside_strings() {
    assert!(labels("SELECT |").is_empty());
    assert!(labels("SELECT * FROM orders WHERE status = 'pai|").is_empty());
}

#[test]
fn word_start_finds_the_identifier_under_the_cursor() {
    assert_eq!(word_start("SELECT o.sta", 12), 9);
    assert_eq!(word_start("SELECT ", 7), 7);
    assert_eq!(word_start("ñandú", "ñandú".len()), 0);
}
