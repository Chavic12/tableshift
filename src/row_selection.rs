//! Several selected grid rows: ⌘-click adds or removes a row, ⇧-click selects the
//! range from the last clicked row (the anchor), a plain click selects one row.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickKind {
    /// A click with no modifier, or moving with the keyboard.
    Plain,
    /// ⌘-click.
    Toggle,
    /// ⇧-click.
    Extend,
}

#[derive(Debug, Clone, Default)]
pub struct RowSelection {
    rows: BTreeSet<usize>,
    anchor: Option<usize>,
    /// The moving end: the last row clicked or reached with ⇧↑/⇧↓.
    head: Option<usize>,
}

impl RowSelection {
    pub fn click(&mut self, row: usize, kind: ClickKind) {
        self.head = Some(row);
        match kind {
            ClickKind::Plain => {
                self.rows = BTreeSet::from([row]);
                self.anchor = Some(row);
            }
            ClickKind::Toggle => {
                if !self.rows.remove(&row) {
                    self.rows.insert(row);
                }
                self.anchor = Some(row);
            }
            ClickKind::Extend => {
                let anchor = *self.anchor.get_or_insert(row);
                self.rows = (anchor.min(row)..=anchor.max(row)).collect();
            }
        }
    }

    /// ⇧↑ (`delta` -1) or ⇧↓ (+1): move the head within `row_count` rows and select
    /// from the anchor to it. Does nothing while nothing is selected.
    pub fn extend_by(&mut self, delta: isize, row_count: usize) {
        let (Some(head), Some(last)) = (self.head, row_count.checked_sub(1)) else {
            return;
        };
        let target = (head as isize)
            .saturating_add(delta)
            .clamp(0, last as isize) as usize;
        self.click(target, ClickKind::Extend);
    }

    /// ⌘⇧↑ / ⌘⇧↓: select from the anchor to `row`. Does nothing while nothing is selected.
    pub fn extend_to(&mut self, row: usize) {
        if self.head.is_some() {
            self.click(row, ClickKind::Extend);
        }
    }

    pub fn head(&self) -> Option<usize> {
        self.head
    }

    /// Selected rows in ascending order.
    pub fn rows(&self) -> Vec<usize> {
        self.rows.iter().copied().collect()
    }

    pub fn contains(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// More than one row, so actions apply to the whole selection.
    pub fn is_multiple(&self) -> bool {
        self.rows.len() > 1
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.anchor = None;
        self.head = None;
    }
}
