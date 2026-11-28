//! Which grid columns are shown.

use tableshift::columns::ColumnVisibility;

#[test]
fn all_columns_start_visible_in_order() {
    let columns = ColumnVisibility::new(3);
    assert_eq!(columns.visible(), [0, 1, 2]);
    assert_eq!(columns.hidden_count(), 0);
}

#[test]
fn hiding_maps_display_positions_to_real_columns() {
    let mut columns = ColumnVisibility::new(4);
    columns.toggle(1);
    assert_eq!(columns.visible(), [0, 2, 3]);
    // The second shown column is real column 2.
    assert_eq!(columns.real(1), Some(2));
    assert_eq!(columns.real(3), None);
    assert!(!columns.is_visible(1));
    assert_eq!(columns.hidden_count(), 1);
}

#[test]
fn toggling_again_shows_the_column_in_its_original_place() {
    let mut columns = ColumnVisibility::new(3);
    columns.toggle(0);
    columns.toggle(0);
    assert_eq!(columns.visible(), [0, 1, 2]);
}

#[test]
fn the_last_visible_column_cannot_be_hidden() {
    let mut columns = ColumnVisibility::new(2);
    assert!(columns.toggle(0));
    assert!(!columns.toggle(1));
    assert_eq!(columns.visible(), [1]);
}

#[test]
fn show_all_restores_every_column() {
    let mut columns = ColumnVisibility::new(3);
    columns.toggle(0);
    columns.toggle(2);
    columns.show_all();
    assert_eq!(columns.visible(), [0, 1, 2]);
}

mod widths {
    use tableshift::columns::{MAX_WIDTH, MIN_WIDTH, fit_widths};

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    fn row(values: &[Option<&str>]) -> Vec<Option<String>> {
        values.iter().map(|v| v.map(str::to_string)).collect()
    }

    #[test]
    fn width_follows_the_longest_of_header_and_values() {
        let widths = fit_widths(
            &names(&["id", "email"]),
            &[
                row(&[Some("1"), Some("customer1@example.com")]),
                row(&[Some("10"), Some("a@b.c")]),
            ],
        );
        // Short column at the minimum; email sized to its longest value.
        assert_eq!(widths[0], MIN_WIDTH);
        assert!(widths[1] > widths[0] && widths[1] < MAX_WIDTH, "{widths:?}");
    }

    #[test]
    fn a_long_header_widens_a_column_of_short_values() {
        let widths = fit_widths(&names(&["a_really_long_column_name"]), &[row(&[Some("1")])]);
        let short = fit_widths(&names(&["n"]), &[row(&[Some("1")])]);
        assert!(widths[0] > short[0]);
    }

    #[test]
    fn very_long_values_are_capped() {
        let long = "x".repeat(5_000);
        let widths = fit_widths(&names(&["body"]), &[row(&[Some(&long)])]);
        assert_eq!(widths[0], MAX_WIDTH);
    }

    #[test]
    fn null_counts_as_the_word_null_and_width_uses_characters_not_bytes() {
        let null = fit_widths(&names(&["c"]), &[row(&[None])]);
        let word = fit_widths(&names(&["c"]), &[row(&[Some("NULL")])]);
        assert_eq!(null, word);
        let accents = fit_widths(&names(&["c"]), &[row(&[Some("ñañañañañañañañañaña")])]);
        let ascii = fit_widths(&names(&["c"]), &[row(&[Some("nananananananananana")])]);
        assert_eq!(accents, ascii);
    }

    #[test]
    fn no_rows_sizes_by_header_only() {
        let widths = fit_widths(&names(&["country"]), &[]);
        assert!(widths[0] >= MIN_WIDTH && widths[0] < MAX_WIDTH);
    }
}
