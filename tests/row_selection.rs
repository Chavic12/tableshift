//! Selecting several grid rows with ⌘-click and ⇧-click.

use tableshift::row_selection::{ClickKind, RowSelection};

fn select(clicks: &[(usize, ClickKind)]) -> Vec<usize> {
    let mut selection = RowSelection::default();
    for &(row, kind) in clicks {
        selection.click(row, kind);
    }
    selection.rows()
}

#[test]
fn a_plain_click_selects_only_that_row() {
    assert_eq!(select(&[(2, ClickKind::Plain), (5, ClickKind::Plain)]), [5]);
}

#[test]
fn cmd_click_adds_and_removes_rows() {
    assert_eq!(
        select(&[
            (2, ClickKind::Plain),
            (5, ClickKind::Toggle),
            (0, ClickKind::Toggle)
        ]),
        [0, 2, 5]
    );
    assert_eq!(
        select(&[
            (2, ClickKind::Plain),
            (5, ClickKind::Toggle),
            (2, ClickKind::Toggle)
        ]),
        [5]
    );
}

#[test]
fn shift_click_selects_the_range_from_the_last_clicked_row() {
    assert_eq!(
        select(&[(3, ClickKind::Plain), (6, ClickKind::Extend)]),
        [3, 4, 5, 6]
    );
    // Upwards works too, and a second ⇧-click re-draws the range from the same anchor.
    assert_eq!(
        select(&[
            (3, ClickKind::Plain),
            (6, ClickKind::Extend),
            (1, ClickKind::Extend)
        ]),
        [1, 2, 3]
    );
    // ⌘-click moves the anchor.
    assert_eq!(
        select(&[
            (3, ClickKind::Plain),
            (8, ClickKind::Toggle),
            (10, ClickKind::Extend)
        ]),
        [8, 9, 10]
    );
}

#[test]
fn shift_click_with_nothing_selected_selects_one_row() {
    assert_eq!(select(&[(4, ClickKind::Extend)]), [4]);
}

#[test]
fn counts_and_clearing() {
    let mut selection = RowSelection::default();
    assert!(!selection.is_multiple());
    selection.click(1, ClickKind::Plain);
    assert!(!selection.is_multiple());
    selection.click(2, ClickKind::Toggle);
    assert!(selection.is_multiple() && selection.contains(2) && !selection.contains(3));
    assert_eq!(selection.len(), 2);
    selection.clear();
    assert!(selection.rows().is_empty());
    selection.click(7, ClickKind::Extend);
    assert_eq!(selection.rows(), [7]);
}

#[test]
fn the_keyboard_extends_from_the_moving_end() {
    let mut selection = RowSelection::default();
    selection.click(3, ClickKind::Plain);
    // ⇧↓ twice, then ⇧↑ once: the anchor stays at 3, the head moves.
    for _ in 0..2 {
        selection.extend_by(1, 100);
    }
    selection.extend_by(-1, 100);
    assert_eq!((selection.rows(), selection.head()), (vec![3, 4], Some(4)));
    // Past the anchor the range flips to the other side.
    for _ in 0..3 {
        selection.extend_by(-1, 100);
    }
    assert_eq!(
        (selection.rows(), selection.head()),
        (vec![1, 2, 3], Some(1))
    );
}

#[test]
fn keyboard_extension_stops_at_the_edges() {
    let mut selection = RowSelection::default();
    selection.click(1, ClickKind::Plain);
    selection.extend_by(-1, 10);
    selection.extend_by(-1, 10);
    assert_eq!(selection.rows(), [0, 1]);
    // ⌘⇧↓: to the last row.
    selection.extend_to(9);
    assert_eq!(selection.rows(), (1..=9).collect::<Vec<_>>());
    selection.extend_by(1, 10);
    assert_eq!(selection.head(), Some(9));
}

#[test]
fn keyboard_extension_with_nothing_selected_does_nothing() {
    let mut selection = RowSelection::default();
    selection.extend_by(1, 10);
    assert!(selection.rows().is_empty());
}

#[test]
fn cmd_shift_down_selects_from_the_row_down_to_the_last() {
    // ⌘⇧↓ passes isize::MAX; it must not wrap around and select upwards.
    let mut selection = RowSelection::default();
    selection.click(3, ClickKind::Plain);
    selection.extend_by(isize::MAX, 10);
    assert_eq!(selection.rows(), (3..=9).collect::<Vec<_>>());
    // Pressing it again changes nothing.
    selection.extend_by(isize::MAX, 10);
    assert_eq!(selection.rows(), (3..=9).collect::<Vec<_>>());
    // ⌘⇧↑ from there: from the anchor up to the first row.
    selection.extend_by(isize::MIN, 10);
    assert_eq!(selection.rows(), (0..=3).collect::<Vec<_>>());
}
