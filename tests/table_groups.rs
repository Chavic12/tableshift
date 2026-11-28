//! Sidebar table list: filtering by name and grouping by schema.

use tableshift::db::{TableRef, group_tables};

fn t(schema: &str, name: &str) -> TableRef {
    TableRef {
        schema: schema.into(),
        name: name.into(),
    }
}

fn tables() -> Vec<TableRef> {
    vec![
        t("analytics", "page_views"),
        t("public", "customers"),
        t("public", "orders"),
        t("public", "order_items"),
    ]
}

fn names(groups: &[(String, Vec<&TableRef>)]) -> Vec<(String, Vec<String>)> {
    groups
        .iter()
        .map(|(schema, ts)| (schema.clone(), ts.iter().map(|t| t.name.clone()).collect()))
        .collect()
}

#[test]
fn groups_by_schema_with_public_first_then_alphabetical() {
    let tables = tables();
    assert_eq!(
        names(&group_tables(&tables, "")),
        [
            (
                "public".to_string(),
                vec![
                    "customers".to_string(),
                    "orders".into(),
                    "order_items".into()
                ]
            ),
            ("analytics".to_string(), vec!["page_views".to_string()]),
        ]
    );
}

#[test]
fn filter_matches_table_or_schema_name_ignoring_case() {
    let tables = tables();
    assert_eq!(
        names(&group_tables(&tables, "ORDER")),
        [(
            "public".to_string(),
            vec!["orders".to_string(), "order_items".into()]
        )]
    );
    assert_eq!(
        names(&group_tables(&tables, "analytics")),
        [("analytics".to_string(), vec!["page_views".to_string()])]
    );
}

#[test]
fn no_match_gives_no_groups() {
    let tables = tables();
    assert!(group_tables(&tables, "zzz").is_empty());
}
