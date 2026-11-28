//! Reading `EXPLAIN (ANALYZE, FORMAT JSON)` into a flat, indented list of plan steps.

use serde_json::Value;

/// Ratio between estimated and actual rows from which a step is flagged.
const MISESTIMATE_RATIO: f64 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct PlanNode {
    /// Nesting level; the root step is 0.
    pub depth: usize,
    /// E.g. "Seq Scan on orders o", "Index Scan using customers_pkey on customers c".
    pub label: String,
    /// The condition that shapes the step (Filter, Index Cond, Hash Cond, …), if any.
    pub detail: Option<String>,
    /// Time in this step alone, children excluded, over all loops.
    pub self_ms: f64,
    /// Time including children, over all loops.
    pub total_ms: f64,
    pub estimated_rows: f64,
    /// Rows over all loops.
    pub actual_rows: f64,
}

impl PlanNode {
    /// Estimated and actual rows differ by MISESTIMATE_RATIO or more; a hint of stale
    /// statistics or a missing index.
    pub fn misestimated(&self) -> bool {
        let (estimated, actual) = (self.estimated_rows.max(1.0), self.actual_rows.max(1.0));
        estimated / actual >= MISESTIMATE_RATIO || actual / estimated >= MISESTIMATE_RATIO
    }

    /// Fraction of the execution time spent in this step alone.
    pub fn share(&self, execution_ms: f64) -> f64 {
        if execution_ms > 0.0 {
            (self.self_ms / execution_ms).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Explain {
    pub planning_ms: f64,
    pub execution_ms: f64,
    /// Steps in plan order (parent before children).
    pub nodes: Vec<PlanNode>,
}

fn number(node: &Value, key: &str) -> f64 {
    node.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn text<'a>(node: &'a Value, key: &str) -> Option<&'a str> {
    node.get(key).and_then(Value::as_str)
}

fn label(node: &Value) -> String {
    // JSON names INSERT/UPDATE/DELETE steps "ModifyTable"; the operation reads better.
    let node_type = text(node, "Node Type").unwrap_or("?");
    let mut label = match text(node, "Operation") {
        Some(operation) if node_type == "ModifyTable" => operation.to_string(),
        _ => node_type.to_string(),
    };
    if let Some(index) = text(node, "Index Name") {
        label.push_str(&format!(" using {index}"));
    }
    if let Some(relation) = text(node, "Relation Name") {
        label.push_str(&format!(" on {relation}"));
        if let Some(alias) = text(node, "Alias").filter(|alias| *alias != relation) {
            label.push_str(&format!(" {alias}"));
        }
    }
    if let Some(join) = text(node, "Join Type") {
        label.push_str(&format!(" ({join})"));
    }
    label
}

fn detail(node: &Value) -> Option<String> {
    [
        "Hash Cond",
        "Merge Cond",
        "Index Cond",
        "Recheck Cond",
        "Join Filter",
        "Filter",
    ]
    .iter()
    .find_map(|key| text(node, key).map(|value| format!("{key}: {value}")))
}

/// Total time of a node over all its loops.
fn inclusive_ms(node: &Value) -> f64 {
    number(node, "Actual Total Time") * number(node, "Actual Loops").max(1.0)
}

fn flatten(node: &Value, depth: usize, out: &mut Vec<PlanNode>) {
    let children: &[Value] = node
        .get("Plans")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let total_ms = inclusive_ms(node);
    let children_ms: f64 = children.iter().map(inclusive_ms).sum();
    out.push(PlanNode {
        depth,
        label: label(node),
        detail: detail(node),
        self_ms: (total_ms - children_ms).max(0.0),
        total_ms,
        estimated_rows: number(node, "Plan Rows"),
        actual_rows: number(node, "Actual Rows") * number(node, "Actual Loops").max(1.0),
    });
    for child in children {
        flatten(child, depth + 1, out);
    }
}

pub fn parse_plan(json: &str) -> Result<Explain, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|err| format!("Unreadable plan: {err}"))?;
    let root = value.get(0).ok_or("Empty plan")?;
    let plan = root.get("Plan").ok_or("Plan missing from EXPLAIN output")?;
    let mut nodes = Vec::new();
    flatten(plan, 0, &mut nodes);
    Ok(Explain {
        planning_ms: number(root, "Planning Time"),
        execution_ms: number(root, "Execution Time"),
        nodes,
    })
}
