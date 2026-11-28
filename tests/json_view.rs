//! Showing and validating JSON cell values.

use tableshift::json_view::{is_json_type, pretty_json, validate_json};

#[test]
fn objects_and_arrays_are_indented_keeping_key_order() {
    assert_eq!(
        pretty_json(r#"{"zeta": 1, "alpha": [1, 2], "nested": {"b": null}}"#).as_deref(),
        Some(
            "{\n  \"zeta\": 1,\n  \"alpha\": [\n    1,\n    2\n  ],\n  \"nested\": {\n    \"b\": null\n  }\n}"
        )
    );
    assert_eq!(pretty_json("[]").as_deref(), Some("[]"));
}

#[test]
fn plain_text_and_scalars_are_not_reformatted() {
    assert_eq!(pretty_json("hello"), None);
    assert_eq!(pretty_json("42"), None);
    assert_eq!(pretty_json(r#""just a string""#), None);
    assert_eq!(pretty_json("{broken"), None);
}

#[test]
fn json_columns_are_recognized_by_type() {
    assert!(is_json_type("json"));
    assert!(is_json_type("jsonb"));
    assert!(!is_json_type("text"));
    assert!(!is_json_type("jsonb[]"));
}

#[test]
fn invalid_json_reports_where_it_breaks() {
    assert_eq!(validate_json(r#"{"a": 1}"#), Ok(()));
    assert_eq!(validate_json("  [1, 2]\n"), Ok(()));
    let err = validate_json("{\"a\": }").unwrap_err();
    assert!(err.starts_with("Invalid JSON:"), "{err}");
    assert!(err.contains("line 1 column 7"), "{err}");
}

mod field_display {
    use tableshift::json_view::field_display;

    #[test]
    fn null_and_empty_are_distinguished_by_placeholder() {
        let null = field_display(None);
        assert_eq!((null.text.as_str(), null.placeholder), ("", "NULL"));
        let empty = field_display(Some(""));
        assert_eq!((empty.text.as_str(), empty.placeholder), ("", "EMPTY"));
    }

    #[test]
    fn json_in_any_column_is_pretty_and_multiline() {
        let shown = field_display(Some(r#"[{"title":"","name":"Bloque 6"}]"#));
        assert!(shown.json && shown.multiline);
        assert!(
            shown.text.starts_with("[\n  {\n    \"title\": \"\""),
            "{}",
            shown.text
        );
    }

    #[test]
    fn short_text_is_single_line_and_long_text_is_not() {
        let short = field_display(Some("Bloque 6"));
        assert!(!short.multiline && !short.json);
        assert_eq!(short.text, "Bloque 6");
        assert!(field_display(Some("line one\nline two")).multiline);
        assert!(field_display(Some(&"x".repeat(81))).multiline);
    }
}

#[test]
fn edited_pretty_json_is_stored_compact_in_original_key_order() {
    use tableshift::json_view::compact_json;
    assert_eq!(
        compact_json("[\n  {\n    \"title\": \"\",\n    \"name\": \"Bloque 6\"\n  }\n]").as_deref(),
        Some(r#"[{"title":"","name":"Bloque 6"}]"#)
    );
    assert_eq!(compact_json("not json"), None);
}
