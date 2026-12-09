//! S62: the connection launcher's list logic — search, environment filter, ⌘1–9,
//! moving the selection and the two-step delete.

use tableshift::launcher::{
    DeletePress, EnvironmentFilter, connection_target, delete_press, move_selection, quick_connect,
    selected_position, visible_connections,
};
use tableshift::store::{Environment, SavedConnection};

fn saved(
    name: &str,
    host: &str,
    user: &str,
    database: &str,
    environment: Option<Environment>,
) -> SavedConnection {
    SavedConnection {
        id: format!("id-{name}"),
        name: name.into(),
        host: host.into(),
        port: "5432".into(),
        user: user.into(),
        database: database.into(),
        environment,
    }
}

fn sample() -> Vec<SavedConnection> {
    vec![
        saved(
            "Local dev",
            "127.0.0.1",
            "postgres",
            "shop_dev",
            Some(Environment::Local),
        ),
        saved(
            "Shop · Production",
            "db.shop.internal",
            "app_admin",
            "shop_prd",
            Some(Environment::Production),
        ),
        saved(
            "Shop · Staging",
            "staging-db.shop.internal",
            "deploy",
            "shop_stg",
            Some(Environment::Staging),
        ),
        saved(
            "Analytics warehouse",
            "10.0.4.12",
            "analyst",
            "dw",
            Some(Environment::Development),
        ),
        saved("Inventory demo", "localhost", "chavi", "inventory", None),
    ]
}

fn names(all: &[SavedConnection], visible: &[usize]) -> Vec<String> {
    visible.iter().map(|&ix| all[ix].name.clone()).collect()
}

#[test]
fn an_empty_query_keeps_the_saved_order() {
    let all = sample();
    let visible = visible_connections(&all, "   ", EnvironmentFilter::All);
    assert_eq!(visible, [0, 1, 2, 3, 4]);
}

#[test]
fn search_ignores_case_and_covers_name_host_database_and_user() {
    let all = sample();
    let find = |query| {
        names(
            &all,
            &visible_connections(&all, query, EnvironmentFilter::All),
        )
    };
    assert_eq!(find("INVENTORY"), ["Inventory demo"]); // name and database
    assert_eq!(find("10.0.4"), ["Analytics warehouse"]); // host
    assert_eq!(find("dw"), ["Analytics warehouse"]); // database
    assert_eq!(find("app_ADMIN"), ["Shop · Production"]); // user
    assert!(find("nothing-like-this").is_empty());
}

#[test]
fn matches_rank_exact_then_prefix_then_word_start_then_anywhere() {
    let all = vec![
        saved("reshop", "h1", "u", "d1", None),
        saved("shop", "h2", "u", "d2", None),
        saved("Old shop", "h3", "u", "d3", None),
        saved("shopping", "h4", "u", "d4", None),
    ];
    let visible = visible_connections(&all, "shop", EnvironmentFilter::All);
    assert_eq!(
        names(&all, &visible),
        ["shop", "shopping", "Old shop", "reshop"]
    );
}

#[test]
fn ties_go_to_the_shorter_name_then_alphabetically() {
    let all = vec![
        saved("Shop staging", "h", "u", "d", None),
        saved("Shop b", "h", "u", "d", None),
        saved("Shop a", "h", "u", "d", None),
    ];
    let visible = visible_connections(&all, "shop", EnvironmentFilter::All);
    assert_eq!(names(&all, &visible), ["Shop a", "Shop b", "Shop staging"]);
}

#[test]
fn the_environment_filter_keeps_only_that_environment_or_the_untagged() {
    let all = sample();
    let only = |filter| names(&all, &visible_connections(&all, "", filter));
    assert_eq!(
        only(EnvironmentFilter::Only(Environment::Production)),
        ["Shop · Production"]
    );
    assert_eq!(only(EnvironmentFilter::Untagged), ["Inventory demo"]);
    assert_eq!(only(EnvironmentFilter::All).len(), 5);
    // Search and filter combine.
    assert_eq!(
        names(
            &all,
            &visible_connections(&all, "shop", EnvironmentFilter::Only(Environment::Staging))
        ),
        ["Shop · Staging"]
    );
}

#[test]
fn environment_chips_are_all_four_environments_between_all_and_untagged_with_counts() {
    let all = sample();
    let chips: Vec<(&str, usize)> = EnvironmentFilter::CHOICES
        .iter()
        .map(|filter| (filter.label(), filter.count(&all)))
        .collect();
    assert_eq!(
        chips,
        [
            ("All", 5),
            ("Local", 1),
            ("Development", 1),
            ("Staging", 1),
            ("Production", 1),
            ("No environment", 1),
        ]
    );
}

#[test]
fn quick_connect_picks_the_nth_visible_row_from_one_to_nine() {
    let visible = [4, 2, 0];
    assert_eq!(quick_connect(&visible, 1), Some(4));
    assert_eq!(quick_connect(&visible, 3), Some(0));
    assert_eq!(quick_connect(&visible, 4), None);
    assert_eq!(quick_connect(&visible, 0), None);
    let many: Vec<usize> = (0..12).collect();
    assert_eq!(quick_connect(&many, 9), Some(8));
    assert_eq!(quick_connect(&many, 10), None);
}

#[test]
fn moving_the_selection_stays_inside_the_list() {
    assert_eq!(move_selection(Some(0), -1, 3), Some(0));
    assert_eq!(move_selection(Some(0), 1, 3), Some(1));
    assert_eq!(move_selection(Some(2), 1, 3), Some(2));
    assert_eq!(move_selection(None, 1, 3), Some(0));
    assert_eq!(move_selection(Some(5), -1, 3), Some(1));
    assert_eq!(move_selection(None, 1, 0), None);
}

#[test]
fn the_selection_follows_its_connection_and_falls_back_to_the_first_visible_row() {
    let all = sample();
    let visible = visible_connections(&all, "shop", EnvironmentFilter::All);
    // "Shop · Staging" is visible at position 1 of the filtered list.
    assert_eq!(
        selected_position(&all, &visible, Some("id-Shop · Staging")),
        Some(1)
    );
    // A selection that the filter hides falls back to the first row.
    assert_eq!(
        selected_position(&all, &visible, Some("id-Local dev")),
        Some(0)
    );
    assert_eq!(selected_position(&all, &visible, None), Some(0));
    assert_eq!(selected_position(&all, &[], Some("id-Local dev")), None);
}

#[test]
fn delete_needs_a_second_press_on_the_same_row() {
    assert_eq!(delete_press(None, "a"), DeletePress::Arm);
    assert_eq!(delete_press(Some("b"), "a"), DeletePress::Arm);
    assert_eq!(delete_press(Some("a"), "a"), DeletePress::Confirm);
}

#[test]
fn the_preview_target_applies_the_connect_defaults_and_never_a_password() {
    let mut blank = saved("Blank", "", "", "", None);
    blank.port = String::new();
    assert_eq!(connection_target(&blank), "postgres://localhost:5432");
    let full = saved("Full", "db.internal", "alice", "shop", None);
    assert_eq!(
        connection_target(&full),
        "postgres://alice@db.internal:5432/shop"
    );
}
