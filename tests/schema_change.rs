//! Detecting SQL that changes the schema, to refresh tables and autocompletion.

use tableshift::completion::changes_schema;

#[test]
fn ddl_statements_change_the_schema() {
    for sql in [
        "CREATE TABLE t (id int)",
        "  create index i on t (id);",
        "ALTER TABLE t ADD COLUMN x int",
        "DROP TABLE t",
        "SELECT 1; DROP VIEW v",
        "BEGIN; CREATE SCHEMA s; COMMIT;",
    ] {
        assert!(changes_schema(sql), "{sql}");
    }
}

#[test]
fn queries_and_data_changes_do_not() {
    for sql in [
        "SELECT * FROM created_items",
        "UPDATE t SET note = 'drop table x'",
        "INSERT INTO t VALUES ('create')",
        "-- create table x\nSELECT 1",
        "/* alter table t */ SELECT 1",
        "SELECT 1; -- drop table t",
        "",
    ] {
        assert!(!changes_schema(sql), "{sql}");
    }
}
