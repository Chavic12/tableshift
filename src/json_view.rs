//! Formatting and checking JSON for the cell inspector.

/// Indented JSON for objects and arrays (keys keep their order). Scalars, plain text and
/// invalid JSON return `None` so they are shown exactly as stored.
pub fn pretty_json(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if !(value.is_object() || value.is_array()) {
        return None;
    }
    serde_json::to_string_pretty(&value).ok()
}

/// Whether a column of this `format_type` holds JSON.
pub fn is_json_type(data_type: &str) -> bool {
    matches!(data_type, "json" | "jsonb")
}

/// `Ok` for valid JSON; otherwise where it breaks, e.g. "Invalid JSON: expected value at line 1 column 7".
pub fn validate_json(text: &str) -> Result<(), String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text)
        .map(|_| ())
        .map_err(|err| format!("Invalid JSON: {err}"))
}

/// Longest value kept on one line in the details panel.
const SINGLE_LINE_MAX: usize = 80;

/// How the details panel shows one field's value.
pub struct FieldDisplay {
    /// Editable text: indented JSON, or the value as stored.
    pub text: String,
    /// Shown when `text` is empty: "NULL" for NULL, "EMPTY" for an empty string.
    pub placeholder: &'static str,
    /// Needs a multi-line editor (JSON, line breaks or long text).
    pub multiline: bool,
    /// Holds a JSON object or array, whatever the column type.
    pub json: bool,
}

pub fn field_display(value: Option<&str>) -> FieldDisplay {
    let Some(value) = value else {
        return FieldDisplay {
            text: String::new(),
            placeholder: "NULL",
            multiline: false,
            json: false,
        };
    };
    if let Some(pretty) = pretty_json(value) {
        return FieldDisplay {
            text: pretty,
            placeholder: "",
            multiline: true,
            json: true,
        };
    }
    FieldDisplay {
        text: value.to_string(),
        placeholder: if value.is_empty() { "EMPTY" } else { "" },
        multiline: value.contains('\n') || value.chars().count() > SINGLE_LINE_MAX,
        json: false,
    }
}

/// JSON without whitespace, keys in their order; `None` if `text` is not valid JSON.
/// Used to store an edited (indented) value the way it was stored before.
pub fn compact_json(text: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    serde_json::to_string(&value).ok()
}
