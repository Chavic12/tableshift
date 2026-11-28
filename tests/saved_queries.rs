//! Named queries saved per connection.

use tableshift::saved_queries::SavedQueriesFile;

fn file_in(dir: &tempfile::TempDir) -> SavedQueriesFile {
    SavedQueriesFile::at(dir.path().join("queries.json"))
}

const SHOP: &str = "alice@localhost:5432/shop";
const CRM: &str = "alice@localhost:5432/crm";

#[test]
fn missing_file_means_no_queries() {
    let dir = tempfile::tempdir().unwrap();
    assert!(file_in(&dir).list(SHOP).unwrap().is_empty());
}

#[test]
fn saved_queries_survive_a_reload_sorted_by_name_per_connection() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(&dir);
    file.save(SHOP, "Top customers", "select 1").unwrap();
    file.save(SHOP, "active orders", "select 2").unwrap();
    file.save(CRM, "leads", "select 3").unwrap();

    let names: Vec<String> = file_in(&dir)
        .list(SHOP)
        .unwrap()
        .into_iter()
        .map(|q| q.name)
        .collect();
    // Case-insensitive order; other connections' queries are not listed.
    assert_eq!(names, ["active orders", "Top customers"]);
}

#[test]
fn saving_under_an_existing_name_updates_the_sql_and_keeps_the_id() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(&dir);
    let first = file.save(SHOP, "Report", "select 1").unwrap();
    let second = file.save(SHOP, " Report ", "select 2").unwrap();

    assert_eq!(second.id, first.id);
    assert_eq!(second.name, "Report");
    let list = file.list(SHOP).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].sql, "select 2");
}

#[test]
fn the_same_name_on_another_connection_is_a_different_query() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(&dir);
    let shop = file.save(SHOP, "Report", "select 1").unwrap();
    let crm = file.save(CRM, "Report", "select 2").unwrap();
    assert_ne!(shop.id, crm.id);
}

#[test]
fn blank_name_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(
        file_in(&dir).save(SHOP, "  ", "select 1").unwrap_err(),
        "Name is required"
    );
}

#[test]
fn delete_removes_only_that_query() {
    let dir = tempfile::tempdir().unwrap();
    let file = file_in(&dir);
    let keep = file.save(SHOP, "keep", "select 1").unwrap();
    let gone = file.save(SHOP, "gone", "select 2").unwrap();
    file.delete(&gone.id).unwrap();
    assert_eq!(file.list(SHOP).unwrap(), vec![keep]);
}

#[test]
fn corrupt_file_is_reported_and_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queries.json");
    std::fs::write(&path, "{nope").unwrap();
    assert!(
        file_in(&dir)
            .list(SHOP)
            .unwrap_err()
            .contains("queries.json")
    );
    assert!(file_in(&dir).save(SHOP, "x", "select 1").is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{nope");
}

#[cfg(unix)]
#[test]
fn queries_file_is_only_readable_by_the_owner() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    file_in(&dir).save(SHOP, "x", "select 1").unwrap();
    let mode = std::fs::metadata(dir.path().join("queries.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}
