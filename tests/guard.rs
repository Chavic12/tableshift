//! What needs a confirmation on a staging or production connection.

use tableshift::guard::{modifying_statement, save_summary};

#[test]
fn reads_do_not_need_confirmation() {
    for sql in [
        "SELECT * FROM orders",
        "  select count(*) from orders; select 1",
        "WITH recent AS (SELECT * FROM orders) SELECT * FROM recent",
        "SHOW search_path",
        "TABLE orders",
        "VALUES (1), (2)",
        "EXPLAIN SELECT * FROM orders",
        "SET search_path TO public",
        "SELECT * FROM t FOR UPDATE",
        "SELECT * FROM t FOR NO KEY UPDATE",
        "-- DELETE FROM orders\nSELECT 'DROP TABLE x' AS text",
        "/* update */ SELECT \"delete\" FROM t",
        "",
    ] {
        assert_eq!(modifying_statement(sql), None, "{sql}");
    }
}

#[test]
fn writes_and_schema_changes_need_confirmation_and_name_the_statement() {
    for (sql, expected) in [
        (
            "DELETE FROM orders WHERE id = 1",
            "DELETE FROM orders WHERE id = 1",
        ),
        (
            "update orders set status = 'x'",
            "update orders set status = 'x'",
        ),
        ("INSERT INTO t VALUES (1)", "INSERT INTO t VALUES (1)"),
        ("TRUNCATE orders", "TRUNCATE orders"),
        ("DROP TABLE orders", "DROP TABLE orders"),
        ("ALTER TABLE t ADD c int", "ALTER TABLE t ADD c int"),
        ("CREATE INDEX i ON t (c)", "CREATE INDEX i ON t (c)"),
        ("GRANT SELECT ON t TO bob", "GRANT SELECT ON t TO bob"),
        // A write hidden in a CTE or after a read.
        (
            "WITH gone AS (DELETE FROM t RETURNING *) SELECT * FROM gone",
            "WITH gone AS (DELETE FROM t RETURNING *) SELECT * FROM gone",
        ),
        ("SELECT 1; DELETE FROM t", "DELETE FROM t"),
        // An UPDATE right after a column named "key" is not a row lock.
        (
            "WITH s AS (SELECT key FROM kv ORDER BY key) UPDATE kv SET value = 'x'",
            "WITH s AS (SELECT key FROM kv ORDER BY key) UPDATE kv SET value = 'x'",
        ),
        // A DELETE hidden behind an escaped quote in an E-string.
        (
            r"SELECT * FROM t WHERE name = E'O\'Brien'; DELETE FROM t",
            "DELETE FROM t",
        ),
        // SELECT … INTO creates a table, also after a CTE.
        (
            "WITH x AS (SELECT 1) SELECT * INTO newt FROM x",
            "WITH x AS (SELECT 1) SELECT * INTO newt FROM x",
        ),
        ("SELECT * INTO backup FROM t", "SELECT * INTO backup FROM t"),
        // EXPLAIN ANALYZE executes the statement.
        (
            "EXPLAIN ANALYZE DELETE FROM t",
            "EXPLAIN ANALYZE DELETE FROM t",
        ),
    ] {
        assert_eq!(modifying_statement(sql).as_deref(), Some(expected), "{sql}");
    }
}

#[test]
fn a_long_statement_is_shortened_for_the_dialog() {
    let sql = format!("UPDATE t SET note = '{}'", "x".repeat(300));
    let shown = modifying_statement(&sql).unwrap();
    assert!(
        shown.chars().count() <= 201 && shown.ends_with('…'),
        "{shown}"
    );
}

#[test]
fn the_save_summary_counts_each_kind_of_change() {
    assert_eq!(
        save_summary(2, 1, 3, "stock"),
        "2 updated, 1 inserted and 3 deleted rows in stock."
    );
    assert_eq!(save_summary(1, 0, 0, "stock"), "1 updated row in stock.");
    assert_eq!(save_summary(0, 0, 2, "stock"), "2 deleted rows in stock.");
    assert_eq!(
        save_summary(0, 4, 1, "orders"),
        "4 inserted and 1 deleted rows in orders."
    );
}

#[test]
fn later_writes_are_counted_in_the_dialog() {
    assert_eq!(
        modifying_statement("SELECT 1; UPDATE a SET x = 1; DROP TABLE b; DELETE FROM c").as_deref(),
        Some("UPDATE a SET x = 1\n(and 2 more statements that change data or schema)")
    );
    assert_eq!(
        modifying_statement("UPDATE a SET x = 1; DROP TABLE b").as_deref(),
        Some("UPDATE a SET x = 1\n(and 1 more statement that changes data or schema)")
    );
}

#[test]
fn cursors_notifications_prepared_reads_and_copy_to_stdout_do_not_ask() {
    for sql in [
        "COPY orders TO STDOUT",
        "COPY (SELECT id FROM orders) TO STDOUT WITH (FORMAT csv)",
        "LISTEN orders_changed",
        "UNLISTEN *",
        "DECLARE c CURSOR FOR SELECT * FROM orders",
        "FETCH 10 FROM c",
        "MOVE NEXT IN c",
        "CLOSE c",
        "PREPARE p AS SELECT * FROM orders WHERE id = $1",
    ] {
        assert_eq!(modifying_statement(sql), None, "{sql}");
    }
}

#[test]
fn copy_into_tables_files_or_programs_and_prepared_writes_still_ask() {
    for sql in [
        "COPY orders FROM STDIN",
        "COPY orders TO '/tmp/orders.csv'",
        "COPY orders TO PROGRAM 'gzip > /tmp/o.gz'",
        "COPY (DELETE FROM orders RETURNING *) TO STDOUT",
        "PREPARE p AS DELETE FROM orders WHERE id = $1",
    ] {
        assert_eq!(modifying_statement(sql).as_deref(), Some(sql), "{sql}");
    }
}

#[test]
fn nested_comments_and_dollars_in_identifiers_do_not_hide_a_write() {
    let found = modifying_statement("select 1 /* a /* b */ c */; delete from t");
    assert_eq!(found.as_deref(), Some("delete from t"));
    let found = modifying_statement("select foo$bar$x from t; delete from t");
    assert_eq!(found.as_deref(), Some("delete from t"));
}

#[test]
fn a_dollar_after_a_non_ascii_letter_does_not_hide_a_write() {
    let found = modifying_statement("select año$x$ from t; delete from t");
    assert_eq!(found.as_deref(), Some("delete from t"));
    let found = modifying_statement("select ñ$x$ from t; delete from t");
    assert_eq!(found.as_deref(), Some("delete from t"));
}

#[test]
fn a_non_ascii_identifier_is_one_word() {
    assert_eq!(modifying_statement("select pequeñinto from t"), None);
    assert_eq!(modifying_statement("select ñupdate from t"), None);
}

#[test]
fn hidden_writes_and_server_files_still_ask_around_copy_and_cursors() {
    assert_eq!(
        modifying_statement("COPY t TO STDOUT WITH (FORMAT csv)"),
        None
    );
    for sql in [
        "copy t to /* stdout */ '/tmp/f'",
        "copy (select 'to stdout') to '/tmp/f'",
        "declare c cursor for delete from t",
    ] {
        assert!(modifying_statement(sql).is_some(), "{sql}");
    }
}
