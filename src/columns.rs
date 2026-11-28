//! Which grid columns are shown. Positions on screen ("display") map to real column
//! indices, so pending edits and values keep using real indices when columns hide.

#[derive(Debug, Clone, Default)]
pub struct ColumnVisibility {
    hidden: Vec<bool>,
}

impl ColumnVisibility {
    pub fn new(count: usize) -> Self {
        Self {
            hidden: vec![false; count],
        }
    }

    /// Real indices of the shown columns, in table order.
    pub fn visible(&self) -> Vec<usize> {
        (0..self.hidden.len())
            .filter(|ix| !self.hidden[*ix])
            .collect()
    }

    /// Real column at an on-screen position.
    pub fn real(&self, display_ix: usize) -> Option<usize> {
        self.visible().get(display_ix).copied()
    }

    pub fn is_visible(&self, col_ix: usize) -> bool {
        self.hidden.get(col_ix).is_some_and(|hidden| !hidden)
    }

    pub fn hidden_count(&self) -> usize {
        self.hidden.iter().filter(|hidden| **hidden).count()
    }

    /// Show or hide a column. Hiding the last shown column is refused (returns false).
    pub fn toggle(&mut self, col_ix: usize) -> bool {
        let Some(hidden) = self.hidden.get(col_ix).copied() else {
            return false;
        };
        if !hidden && self.hidden_count() + 1 == self.hidden.len() {
            return false;
        }
        self.hidden[col_ix] = !hidden;
        true
    }

    pub fn show_all(&mut self) {
        self.hidden.iter_mut().for_each(|hidden| *hidden = false);
    }
}

pub const MIN_WIDTH: f32 = 60.;
pub const MAX_WIDTH: f32 = 400.;
/// Average character width of the grid font, and cell padding plus room for icons.
const CHAR_WIDTH: f32 = 8.;
const PADDING: f32 = 24.;

/// Column widths that fit each header and the given sample of values (NULL counts as
/// the word "NULL"), measured in characters and clamped to [MIN_WIDTH, MAX_WIDTH].
pub fn fit_widths(names: &[String], rows: &[Vec<Option<String>>]) -> Vec<f32> {
    names
        .iter()
        .enumerate()
        .map(|(col_ix, name)| {
            let longest_value = rows
                .iter()
                .filter_map(|row| row.get(col_ix))
                .map(|value| value.as_deref().unwrap_or("NULL").chars().count())
                .max()
                .unwrap_or(0);
            let chars = name.chars().count().max(longest_value) as f32;
            (chars * CHAR_WIDTH + PADDING).clamp(MIN_WIDTH, MAX_WIDTH)
        })
        .collect()
}
