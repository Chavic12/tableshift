//! Tab bookkeeping: opening, focusing and closing tabs.

use tableshift::tabs::TabList;

/// Tabs keyed by table name; `None` keys are query tabs and never deduplicated.
fn list(keys: &[Option<&'static str>]) -> TabList<&'static str, usize> {
    let mut tabs = TabList::new();
    for (ix, key) in keys.iter().enumerate() {
        tabs.open(*key, || ix);
    }
    tabs
}

fn values(tabs: &TabList<&'static str, usize>) -> Vec<usize> {
    tabs.iter().copied().collect()
}

#[test]
fn opening_activates_the_new_tab() {
    let tabs = list(&[Some("a"), Some("b")]);
    assert_eq!(values(&tabs), [0, 1]);
    assert_eq!(tabs.active_index(), Some(1));
    assert_eq!(tabs.active(), Some(&1));
}

#[test]
fn opening_an_open_table_focuses_it_instead_of_duplicating() {
    let mut tabs = list(&[Some("a"), Some("b")]);
    let ix = tabs.open(Some("a"), || panic!("must not create a second tab"));
    assert_eq!(ix, 0);
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs.active_index(), Some(0));
}

#[test]
fn query_tabs_are_never_deduplicated() {
    let tabs = list(&[None, None]);
    assert_eq!(tabs.len(), 2);
}

#[test]
fn closing_the_active_tab_activates_its_right_neighbour() {
    let mut tabs = list(&[Some("a"), Some("b"), Some("c")]);
    tabs.activate(1);
    assert_eq!(tabs.close(1), Some(1));
    assert_eq!(values(&tabs), [0, 2]);
    assert_eq!(tabs.active(), Some(&2));
}

#[test]
fn closing_the_last_active_tab_activates_its_left_neighbour() {
    let mut tabs = list(&[Some("a"), Some("b"), Some("c")]);
    tabs.close(2);
    assert_eq!(tabs.active(), Some(&1));
}

#[test]
fn closing_a_tab_before_the_active_one_keeps_the_same_tab_active() {
    let mut tabs = list(&[Some("a"), Some("b"), Some("c")]);
    tabs.close(0);
    assert_eq!(tabs.active(), Some(&2));
}

#[test]
fn closing_a_tab_after_the_active_one_keeps_the_same_tab_active() {
    let mut tabs = list(&[Some("a"), Some("b"), Some("c")]);
    tabs.activate(0);
    tabs.close(2);
    assert_eq!(tabs.active(), Some(&0));
}

#[test]
fn closing_the_only_tab_leaves_none_active() {
    let mut tabs = list(&[Some("a")]);
    tabs.close(0);
    assert!(tabs.is_empty());
    assert_eq!(tabs.active_index(), None);
}

#[test]
fn out_of_range_operations_are_ignored() {
    let mut tabs = list(&[Some("a")]);
    assert_eq!(tabs.close(5), None);
    tabs.activate(5);
    assert_eq!(tabs.active_index(), Some(0));
}

#[test]
fn a_closed_table_can_be_reopened() {
    let mut tabs = list(&[Some("a"), Some("b")]);
    tabs.close(0);
    tabs.open(Some("a"), || 9);
    assert_eq!(values(&tabs), [1, 9]);
    assert_eq!(tabs.active(), Some(&9));
}
