//! Ranking tables for the ⌘P quick open.

use tableshift::db::TableRef;
use tableshift::table_search::rank_tables;

fn tables(names: &[&str]) -> Vec<TableRef> {
    names
        .iter()
        .map(|full| {
            let (schema, name) = full.split_once('.').unwrap();
            TableRef {
                schema: schema.into(),
                name: name.into(),
            }
        })
        .collect()
}

fn ranked(all: &[TableRef], query: &str) -> Vec<String> {
    rank_tables(all, query)
        .into_iter()
        .map(|ix| format!("{}.{}", all[ix].schema, all[ix].name))
        .collect()
}

#[test]
fn exact_then_prefix_then_word_start_then_anywhere() {
    let all = tables(&[
        "public.customer_orders",
        "public.orders_archive",
        "public.order_items",
        "public.orders",
        "public.reorders",
    ]);
    assert_eq!(
        ranked(&all, "orders"),
        [
            "public.orders",
            "public.orders_archive",
            "public.customer_orders",
            "public.reorders"
        ]
    );
}

#[test]
fn matching_ignores_case_and_ties_go_to_the_shorter_name() {
    let all = tables(&["public.Users_Roles", "public.users", "public.user_settings"]);
    assert_eq!(
        ranked(&all, "USER"),
        ["public.users", "public.Users_Roles", "public.user_settings"]
    );
}

#[test]
fn the_schema_can_be_part_of_the_query() {
    let all = tables(&["public.events", "audit.events", "audit.logins"]);
    assert_eq!(ranked(&all, "audit.ev"), ["audit.events"]);
    assert_eq!(ranked(&all, "audit"), ["audit.events", "audit.logins"]);
}

#[test]
fn an_empty_query_lists_every_table_alphabetically() {
    let all = tables(&["public.orders", "audit.logins", "public.customers"]);
    assert_eq!(
        ranked(&all, "  "),
        ["audit.logins", "public.customers", "public.orders"]
    );
}

#[test]
fn no_match_gives_nothing() {
    assert!(rank_tables(&tables(&["public.orders"]), "zzz").is_empty());
}
