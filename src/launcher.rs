//! The start window's connection launcher, without UI: which saved connections a
//! search and an environment filter show and in what order, which one ⌘1–9 opens,
//! how the selection moves and how a delete is confirmed.
//!
//! A connection matches when the query appears, ignoring case, in its name, host,
//! database or user. Matches are ordered like the ⌘P table palette: the best fit
//! over those fields (exact, then prefix, then the start of a word, then anywhere),
//! ties to the shorter name, then alphabetically. An empty query keeps the saved order.

use crate::db::connection::ConnectionSettings;
use crate::store::{Environment, SavedConnection};

/// The environment chips above the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EnvironmentFilter {
    #[default]
    All,
    Only(Environment),
    /// Connections saved without an environment.
    Untagged,
}

impl EnvironmentFilter {
    /// Every chip, in the order they are shown.
    pub const CHOICES: [EnvironmentFilter; 6] = [
        EnvironmentFilter::All,
        EnvironmentFilter::Only(Environment::Local),
        EnvironmentFilter::Only(Environment::Development),
        EnvironmentFilter::Only(Environment::Staging),
        EnvironmentFilter::Only(Environment::Production),
        EnvironmentFilter::Untagged,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EnvironmentFilter::All => "All",
            EnvironmentFilter::Only(environment) => environment.label(),
            EnvironmentFilter::Untagged => "No environment",
        }
    }

    pub fn includes(self, environment: Option<Environment>) -> bool {
        match self {
            EnvironmentFilter::All => true,
            EnvironmentFilter::Only(wanted) => environment == Some(wanted),
            EnvironmentFilter::Untagged => environment.is_none(),
        }
    }

    /// How many connections the chip would show (ignoring the search).
    pub fn count(self, connections: &[SavedConnection]) -> usize {
        connections
            .iter()
            .filter(|saved| self.includes(saved.environment))
            .count()
    }
}

/// How well `query` (lowercase) fits `text`: 0 exact, 1 prefix, 2 word start, 3 anywhere.
fn fit(text: &str, query: &str) -> Option<u8> {
    let text = text.to_lowercase();
    if text == query {
        return Some(0);
    }
    if text.starts_with(query) {
        return Some(1);
    }
    let word_start = text.match_indices(query).any(|(at, _)| {
        text[..at]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_alphanumeric())
    });
    if word_start {
        return Some(2);
    }
    text.contains(query).then_some(3)
}

/// Indexes into `connections` of those the list shows, best first.
pub fn visible_connections(
    connections: &[SavedConnection],
    query: &str,
    filter: EnvironmentFilter,
) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let in_filter = connections
        .iter()
        .enumerate()
        .filter(|(_, saved)| filter.includes(saved.environment));
    if query.is_empty() {
        return in_filter.map(|(ix, _)| ix).collect();
    }
    let mut ranked: Vec<(u8, usize, String, usize)> = in_filter
        .filter_map(|(ix, saved)| {
            let tier = [&saved.name, &saved.host, &saved.database, &saved.user]
                .into_iter()
                .filter_map(|field| fit(field, &query))
                .min()?;
            Some((
                tier,
                saved.name.chars().count(),
                saved.name.to_lowercase(),
                ix,
            ))
        })
        .collect();
    ranked.sort();
    ranked.into_iter().map(|(.., ix)| ix).collect()
}

/// The connection ⌘`n` opens: the `n`th visible row, for `n` from 1 to 9.
pub fn quick_connect(visible: &[usize], n: usize) -> Option<usize> {
    if !(1..=9).contains(&n) {
        return None;
    }
    visible.get(n - 1).copied()
}

/// Where the selection lands after moving `delta` rows in a list of `len` rows,
/// never past either end. With nothing selected it starts at the first row.
pub fn move_selection(position: Option<usize>, delta: isize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let Some(position) = position else {
        return Some(0);
    };
    let moved = position.min(len - 1).saturating_add_signed(delta);
    Some(moved.min(len - 1))
}

/// Position in `visible` of the selected connection; the first row when it is hidden
/// or nothing is selected; `None` when the list is empty.
pub fn selected_position(
    connections: &[SavedConnection],
    visible: &[usize],
    selected_id: Option<&str>,
) -> Option<usize> {
    if visible.is_empty() {
        return None;
    }
    let found = selected_id.and_then(|id| {
        visible
            .iter()
            .position(|&ix| connections.get(ix).is_some_and(|saved| saved.id == id))
    });
    Some(found.unwrap_or(0))
}

/// What ⌫ (or the Delete button) does on the selected row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeletePress {
    /// First press: ask for confirmation.
    Arm,
    /// Second press on the same row: delete it.
    Confirm,
}

pub fn delete_press(armed: Option<&str>, selected: &str) -> DeletePress {
    if armed == Some(selected) {
        DeletePress::Confirm
    } else {
        DeletePress::Arm
    }
}

/// `postgres://user@host:port/db` with the same defaults as connecting (blank host
/// and port mean localhost:5432). Never includes the password.
pub fn connection_target(saved: &SavedConnection) -> String {
    let settings = ConnectionSettings {
        host: saved.host.clone(),
        port: saved.port.clone(),
        user: saved.user.clone(),
        password: String::new(),
        database: saved.database.clone(),
    };
    format!("postgres://{}", settings.label())
}
