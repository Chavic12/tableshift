pub mod connection;
pub mod errors;
pub mod postgres;

/// A table discovered in the connected database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRef {
    pub schema: String,
    pub name: String,
}

impl TableRef {
    pub fn qualified_name(&self) -> String {
        format!("{}.{}", self.schema, self.name)
    }
}

/// One page of rows. Every value is rendered as text; `None` means SQL NULL.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowPage {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// Result of running arbitrary SQL from the editor.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueryOutcome {
    /// Rows of the last statement that returned rows (text values, `None` = NULL).
    pub page: RowPage,
    /// Rows affected by statements that do not return rows (INSERT/UPDATE/DELETE).
    pub rows_affected: u64,
    /// True when more rows existed than the requested cap.
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// Comparison applied by a table filter. Value comparisons follow SQL: NULL never matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterOp {
    Equals,
    NotEquals,
    Contains,
    GreaterThan,
    LessThan,
    IsNull,
    IsNotNull,
}

impl FilterOp {
    pub const ALL: [FilterOp; 7] = [
        FilterOp::Equals,
        FilterOp::NotEquals,
        FilterOp::Contains,
        FilterOp::GreaterThan,
        FilterOp::LessThan,
        FilterOp::IsNull,
        FilterOp::IsNotNull,
    ];

    pub fn label(self) -> &'static str {
        match self {
            FilterOp::Equals => "=",
            FilterOp::NotEquals => "≠",
            FilterOp::Contains => "contains",
            FilterOp::GreaterThan => ">",
            FilterOp::LessThan => "<",
            FilterOp::IsNull => "is NULL",
            FilterOp::IsNotNull => "is not NULL",
        }
    }

    /// Whether the operator compares against a typed value.
    pub fn takes_value(self) -> bool {
        !matches!(self, FilterOp::IsNull | FilterOp::IsNotNull)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub column: String,
    pub op: FilterOp,
    pub value: String,
}

/// How a table is browsed: an optional sort column and an optional filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowView {
    pub sort: Option<(String, SortOrder)>,
    /// Conditions combined with AND.
    pub filters: Vec<Filter>,
}

impl Filter {
    /// Build a filter from the filter bar. A blank value with an operator that needs
    /// one means "no filter" (show every row), not "match empty or NULL"; use the
    /// `is NULL` operator for that.
    pub fn from_input(column: &str, op: FilterOp, value: &str) -> Option<Self> {
        if op.takes_value() && value.trim().is_empty() {
            return None;
        }
        let value = if op.takes_value() {
            value.to_string()
        } else {
            String::new()
        };
        Some(Self {
            column: column.to_string(),
            op,
            value,
        })
    }
}

/// Tables whose name or schema contains `filter` (any case), grouped by schema:
/// `public` first, other schemas alphabetically, tables in their given order.
pub fn group_tables<'a>(tables: &'a [TableRef], filter: &str) -> Vec<(String, Vec<&'a TableRef>)> {
    let filter = filter.trim().to_lowercase();
    let mut groups: Vec<(String, Vec<&TableRef>)> = Vec::new();
    for table in tables.iter().filter(|t| {
        filter.is_empty()
            || t.name.to_lowercase().contains(&filter)
            || t.schema.to_lowercase().contains(&filter)
    }) {
        match groups
            .iter_mut()
            .find(|(schema, _)| *schema == table.schema)
        {
            Some((_, members)) => members.push(table),
            None => groups.push((table.schema.clone(), vec![table])),
        }
    }
    groups.sort_by(|(a, _), (b, _)| (a != "public", a).cmp(&(b != "public", b)));
    groups
}

/// `347219` → `347,219`.
pub fn format_count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
