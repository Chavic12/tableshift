//! Splitting editor SQL into statements and finding the one under the cursor.

use tableshift::statements::{statement_at, statement_ranges};

/// Text of each statement.
fn texts(sql: &str) -> Vec<&str> {
    statement_ranges(sql).into_iter().map(|r| &sql[r]).collect()
}

/// Statement under the `|` marker: (index, text).
fn at(sql_with_cursor: &str) -> Option<(usize, String)> {
    let cursor = sql_with_cursor.find('|').unwrap();
    let sql = sql_with_cursor.replace('|', "");
    statement_at(&sql, cursor).map(|(ix, range)| (ix, sql[range].to_string()))
}

#[test]
fn splits_on_semicolons_and_trims() {
    assert_eq!(
        texts("select 1;\n  select 2 ;\nselect 3"),
        ["select 1;", "select 2 ;", "select 3"]
    );
}

#[test]
fn semicolons_inside_strings_identifiers_comments_and_dollar_quotes_do_not_split() {
    let sql = "select ';' as \"a;b\"; -- not; here\nselect 2 /* x; y */;\n\
               create function f() returns int as $$ begin return 1; end $$ language plpgsql;\n\
               select $tag$ ; $tag$";
    assert_eq!(
        texts(sql),
        [
            "select ';' as \"a;b\";",
            "-- not; here\nselect 2 /* x; y */;",
            "create function f() returns int as $$ begin return 1; end $$ language plpgsql;",
            "select $tag$ ; $tag$",
        ]
    );
}

#[test]
fn chunks_with_only_comments_or_whitespace_are_not_statements() {
    assert_eq!(texts("select 1;\n-- just a note\n;\n   ;"), ["select 1;"]);
    assert!(texts("  \n -- nothing ").is_empty());
}

#[test]
fn the_cursor_picks_the_statement_it_is_in() {
    assert_eq!(
        at("select 1;\nselect |2;\nselect 3;"),
        Some((1, "select 2;".into()))
    );
    assert_eq!(at("|select 1;\nselect 2;"), Some((0, "select 1;".into())));
}

#[test]
fn right_after_a_semicolon_or_on_the_blank_line_below_picks_the_previous_statement() {
    assert_eq!(at("select 1;|\nselect 2;"), Some((0, "select 1;".into())));
    assert_eq!(at("select 1;\n|\nselect 2;"), Some((0, "select 1;".into())));
}

#[test]
fn a_single_statement_without_semicolon_is_used_whole() {
    assert_eq!(
        at("select *\nfrom t|"),
        Some((0, "select *\nfrom t".into()))
    );
}

#[test]
fn empty_editor_has_no_statement() {
    assert_eq!(at("  |  "), None);
}

#[test]
fn unicode_text_keeps_byte_ranges_valid() {
    assert_eq!(
        at("select 'ñandú';\nselect 'é|';"),
        Some((1, "select 'é';".into()))
    );
}

#[test]
fn backslash_escapes_only_count_in_e_strings() {
    // E'…' strings escape quotes with a backslash; a hidden statement must still split.
    assert_eq!(
        texts(r"SELECT * FROM t WHERE name = E'O\'Brien'; DELETE FROM t WHERE id = 3;"),
        [
            r"SELECT * FROM t WHERE name = E'O\'Brien';",
            "DELETE FROM t WHERE id = 3;"
        ]
    );
    assert_eq!(
        texts(r"SELECT e'a\\'; SELECT 2"),
        [r"SELECT e'a\\';", "SELECT 2"]
    );
    // In a standard string a backslash is just a character.
    assert_eq!(
        texts(r"SELECT 'C:\'; SELECT 2"),
        [r"SELECT 'C:\';", "SELECT 2"]
    );
    // An identifier ending in e is not an E-string prefix.
    assert_eq!(
        texts(r"SELECT name FROM some WHERE code='\'; SELECT 2"),
        [r"SELECT name FROM some WHERE code='\';", "SELECT 2"]
    );
}

#[test]
fn nested_block_comments_and_dollars_inside_identifiers_do_not_hide_statements() {
    assert_eq!(
        texts("select 1 /* a /* b; */ c; */;\nselect 2"),
        ["select 1 /* a /* b; */ c; */;", "select 2"]
    );
    assert_eq!(
        texts("select foo$bar$x from t;\nselect 2"),
        ["select foo$bar$x from t;", "select 2"]
    );
}

#[test]
fn a_dollar_after_a_non_ascii_letter_does_not_open_a_dollar_quote() {
    assert_eq!(
        texts("select año$x$ from t; select 2"),
        ["select año$x$ from t;", "select 2"]
    );
    assert_eq!(
        texts("select ñ$x$ from t;\nselect 2"),
        ["select ñ$x$ from t;", "select 2"]
    );
    assert_eq!(
        statement_ranges("select diseño$$; delete from t; $$").len(),
        3
    );
}

#[test]
fn a_dollar_after_a_word_is_part_of_the_identifier_and_an_open_comment_runs_to_the_end() {
    assert_eq!(statement_ranges("select x$$; delete from t; $$").len(), 3);
    assert!(statement_ranges("/* a /* b */ delete from t").is_empty());
}

#[test]
fn unicode_whitespace_only_chunk_and_real_dollar_quotes() {
    assert_eq!(
        tableshift::guard::modifying_statement("select 1;\u{a0}"),
        None
    );
    assert_eq!(
        tableshift::guard::modifying_statement("select ñ$a$;\u{2003}"),
        None
    );
    assert_eq!(texts("select 1;\u{a0}"), vec!["select 1;"]);
    assert_eq!(statement_ranges("select ($$x;$$); delete from t").len(), 2);
    assert_eq!(
        statement_ranges("select 1 where a=$$x;$$; delete from t").len(),
        2
    );
}
