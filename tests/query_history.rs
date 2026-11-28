//! Query history: persisted newest first, capped, searchable.

use tableshift::history::{HistoryEntry, HistoryFile, MAX_ENTRIES, format_age, search};

fn entry(sql: &str, ran_at: u64) -> HistoryEntry {
    HistoryEntry {
        sql: sql.into(),
        connection: "alice@localhost:5432/shop".into(),
        ran_at,
        ok: true,
        summary: "3 rows".into(),
    }
}

fn file_in(dir: &tempfile::TempDir) -> HistoryFile {
    HistoryFile::at(dir.path().join("history.json"))
}

#[test]
fn missing_file_means_empty_history() {
    let dir = tempfile::tempdir().unwrap();
    assert!(file_in(&dir).load().unwrap().is_empty());
}

#[test]
fn recorded_queries_survive_a_reload_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let history = file_in(&dir);
    history.record(entry("SELECT 1", 100)).unwrap();
    history.record(entry("SELECT 2", 200)).unwrap();

    let loaded = file_in(&dir).load().unwrap();
    let sqls: Vec<_> = loaded.iter().map(|e| e.sql.as_str()).collect();
    assert_eq!(sqls, ["SELECT 2", "SELECT 1"]);
    assert_eq!(loaded[0], entry("SELECT 2", 200));
}

#[test]
fn blank_sql_is_not_recorded() {
    let dir = tempfile::tempdir().unwrap();
    file_in(&dir).record(entry("  \n ", 1)).unwrap();
    assert!(file_in(&dir).load().unwrap().is_empty());
}

#[test]
fn history_keeps_only_the_most_recent_entries() {
    let dir = tempfile::tempdir().unwrap();
    let history = file_in(&dir);
    for i in 0..(MAX_ENTRIES as u64 + 5) {
        history.record(entry(&format!("SELECT {i}"), i)).unwrap();
    }
    let loaded = history.load().unwrap();
    assert_eq!(loaded.len(), MAX_ENTRIES);
    assert_eq!(loaded[0].sql, format!("SELECT {}", MAX_ENTRIES + 4));
    assert_eq!(loaded.last().unwrap().sql, "SELECT 5");
}

#[test]
fn corrupt_file_is_reported_and_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.json");
    std::fs::write(&path, "[oops").unwrap();

    let err = file_in(&dir).load().unwrap_err();
    assert!(err.contains("history.json"), "{err}");
    assert!(file_in(&dir).record(entry("SELECT 1", 1)).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[oops");
}

#[cfg(unix)]
#[test]
fn history_file_is_only_readable_by_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    file_in(&dir).record(entry("SELECT 1", 1)).unwrap();
    let mode = std::fs::metadata(dir.path().join("history.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn search_matches_sql_and_connection_case_insensitively() {
    let entries = vec![
        entry("SELECT * FROM orders", 3),
        HistoryEntry {
            connection: "bob@prod:5432/billing".into(),
            ..entry("SELECT 1", 2)
        },
        entry("update Customers set x = 1", 1),
    ];
    let sqls = |query: &str| {
        search(&entries, query)
            .iter()
            .map(|e| e.sql.clone())
            .collect::<Vec<_>>()
    };

    assert_eq!(sqls("ORDERS"), ["SELECT * FROM orders"]);
    assert_eq!(sqls("customers"), ["update Customers set x = 1"]);
    assert_eq!(sqls("billing"), ["SELECT 1"]);
    assert_eq!(sqls("  ").len(), 3);
}

#[test]
fn ages_are_short_and_relative() {
    let now = 1_000_000;
    assert_eq!(format_age(now, now - 20), "just now");
    assert_eq!(format_age(now, now - 5 * 60), "5 min ago");
    assert_eq!(format_age(now, now - 3 * 3600), "3 h ago");
    assert_eq!(format_age(now, now - 2 * 86400), "2 d ago");
    // Clock moved backwards: never a negative age.
    assert_eq!(format_age(now, now + 50), "just now");
}
