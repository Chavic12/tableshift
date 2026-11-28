//! Formatting editor SQL.

use tableshift::sql_format::format_sql;

#[test]
fn keywords_are_uppercased_and_clauses_start_lines() {
    let formatted =
        format_sql("select id, name from customers where country = 'Spain' order by name");
    let lines: Vec<&str> = formatted.lines().map(str::trim_start).collect();
    assert!(lines.iter().any(|l| l.starts_with("SELECT")), "{formatted}");
    assert!(lines.iter().any(|l| l.starts_with("FROM")), "{formatted}");
    assert!(lines.iter().any(|l| l.starts_with("WHERE")), "{formatted}");
    assert!(
        lines.iter().any(|l| l.starts_with("ORDER BY")),
        "{formatted}"
    );
}

#[test]
fn literals_identifiers_and_comments_are_left_alone() {
    let formatted = format_sql(r#"select "MixedCase", 'select from where' from t -- keep me"#);
    assert!(formatted.contains(r#""MixedCase""#), "{formatted}");
    assert!(formatted.contains("'select from where'"), "{formatted}");
    assert!(formatted.contains("-- keep me"), "{formatted}");
}

#[test]
fn postgres_syntax_survives() {
    let formatted = format_sql("select data->>'name', tags[1], id::text from items");
    assert!(formatted.contains("->>"), "{formatted}");
    assert!(formatted.contains("tags[1]"), "{formatted}");
    assert!(
        formatted.contains("::text") || formatted.contains(":: text"),
        "{formatted}"
    );
}

#[test]
fn statements_are_separated_by_a_blank_line() {
    let formatted = format_sql("select 1; select 2;");
    assert!(formatted.contains(";\n\nSELECT"), "{formatted}");
}

#[test]
fn formatting_twice_changes_nothing() {
    let once = format_sql("select a,b from t join u on t.id=u.t_id where a>1");
    assert_eq!(format_sql(&once), once);
}

#[test]
fn blank_input_stays_blank() {
    assert_eq!(format_sql("   \n"), "   \n");
}
