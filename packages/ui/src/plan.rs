//! Query plans: `EXPLAIN` per engine, parsed into one tree shape and drawn as an indented
//! tree where each node shows its share of the plan's cost (or, after ANALYZE, its time).
//!
//! - Postgres: `EXPLAIN (FORMAT JSON)`, with ANALYZE optionally (it runs the statement).
//! - MySQL: `EXPLAIN FORMAT=JSON`.
//! - SQLite: `EXPLAIN QUERY PLAN`, which has no costs; full scans are flagged instead.

use dioxus::prelude::*;
use dioxus_free_icons::{icons::ld_icons::LdTriangleAlert, Icon};
use serde_json::Value;

use crate::db::{Engine, QueryOutput};

/// One step of a plan.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct PlanNode {
    /// e.g. `Seq Scan on users`, `ref on orders`
    pub label: String,
    /// Conditions, keys and other notes, one per line.
    pub details: Vec<String>,
    /// This node's own cost (or time, after ANALYZE), children excluded.
    pub own: f64,
    /// Estimated rows (planned) and, after ANALYZE, rows actually produced.
    pub rows: Option<f64>,
    pub actual_rows: Option<f64>,
    /// Flagged without costs to go by (SQLite full scans).
    pub warn: bool,
    pub children: Vec<PlanNode>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    pub root: PlanNode,
    /// What `own` measures: "cost" or "ms".
    pub unit: &'static str,
    /// Planning / execution time and the like.
    pub notes: Vec<String>,
}

impl Plan {
    fn total(&self) -> f64 {
        fn sum(n: &PlanNode) -> f64 {
            n.own + n.children.iter().map(sum).sum::<f64>()
        }
        sum(&self.root)
    }
}

/// The statement that asks `engine` for the plan of `sql`. `analyze` (Postgres and MySQL
/// 8.0.18+) also runs it, so it's only offered for read-only statements.
pub fn explain_sql(engine: Engine, sql: &str, analyze: bool) -> String {
    let sql = sql.trim().trim_end_matches(';');
    match engine {
        Engine::Postgres if analyze => format!("EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) {sql}"),
        Engine::Postgres => format!("EXPLAIN (FORMAT JSON) {sql}"),
        Engine::MySql => format!("EXPLAIN FORMAT=JSON {sql}"),
        Engine::Sqlite => format!("EXPLAIN QUERY PLAN {sql}"),
    }
}

/// Read what [`explain_sql`] returned.
pub fn parse(engine: Engine, out: &QueryOutput) -> Result<Plan, String> {
    match engine {
        Engine::Postgres | Engine::MySql => {
            let text: String = out.rows.iter().filter_map(|r| r.first().cloned().flatten()).collect::<Vec<_>>().join("\n");
            let json: Value = serde_json::from_str(&text).map_err(|e| format!("Unexpected EXPLAIN output: {e}"))?;
            if engine == Engine::Postgres { parse_pg(&json) } else { parse_mysql(&json) }
        }
        Engine::Sqlite => parse_sqlite(&out.rows),
    }
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => Some(a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_pg(json: &Value) -> Result<Plan, String> {
    let top = json.get(0).ok_or("Empty plan")?;
    let plan = top.get("Plan").ok_or("No plan in EXPLAIN output")?;
    let analyzed = plan.get("Actual Total Time").is_some();
    // Returns the node and its inclusive measure (total cost, or time × loops).
    fn node(p: &Value, analyzed: bool) -> (PlanNode, f64) {
        let kind = p.get("Node Type").and_then(Value::as_str).unwrap_or("?");
        let mut label = kind.to_string();
        if let Some(join) = p.get("Join Type").and_then(Value::as_str) {
            if kind.contains("Join") || kind == "Nested Loop" {
                label = format!("{join} {label}");
            }
        }
        if let Some(rel) = p.get("Relation Name").and_then(Value::as_str) {
            label.push_str(&format!(" on {rel}"));
            if let Some(alias) = p.get("Alias").and_then(Value::as_str).filter(|a| *a != rel) {
                label.push_str(&format!(" {alias}"));
            }
        }
        if let Some(ix) = p.get("Index Name").and_then(Value::as_str) {
            label.push_str(&format!(" using {ix}"));
        }
        let mut details = Vec::new();
        for key in ["Index Cond", "Recheck Cond", "Filter", "Join Filter", "Hash Cond", "Merge Cond", "Sort Key", "Group Key", "Strategy"] {
            if let Some(v) = text(p.get(key)) {
                details.push(format!("{key}: {v}"));
            }
        }
        if let Some(removed) = num(p.get("Rows Removed by Filter")).filter(|n| *n > 0.0) {
            details.push(format!("Rows removed by filter: {removed}"));
        }
        if let Some(method) = text(p.get("Sort Method")) {
            let space = num(p.get("Sort Space Used")).map(|k| format!(" ({k} kB)")).unwrap_or_default();
            details.push(format!("Sort method: {method}{space}"));
        }
        let loops = num(p.get("Actual Loops")).unwrap_or(1.0);
        let inclusive = if analyzed {
            num(p.get("Actual Total Time")).unwrap_or(0.0) * loops
        } else {
            num(p.get("Total Cost")).unwrap_or(0.0)
        };
        let mut children = Vec::new();
        let mut below = 0.0;
        for c in p.get("Plans").and_then(Value::as_array).into_iter().flatten() {
            let (child, inc) = node(c, analyzed);
            below += inc;
            children.push(child);
        }
        let n = PlanNode {
            label,
            details,
            own: (inclusive - below).max(0.0),
            rows: num(p.get("Plan Rows")),
            actual_rows: num(p.get("Actual Rows")).map(|r| r * loops),
            warn: false,
            children,
        };
        (n, inclusive)
    }
    let (root, _) = node(plan, analyzed);
    let mut notes = Vec::new();
    for key in ["Planning Time", "Execution Time"] {
        if let Some(ms) = num(top.get(key)) {
            notes.push(format!("{key}: {ms:.3} ms"));
        }
    }
    Ok(Plan { root, unit: if analyzed { "ms" } else { "cost" }, notes })
}

fn parse_mysql(json: &Value) -> Result<Plan, String> {
    let block = json.get("query_block").ok_or("No query_block in EXPLAIN output")?;
    // Keys that hold plan steps (others are attributes).
    const SKIP: &[&str] = &["cost_info", "used_columns", "possible_keys", "used_key_parts", "key", "ref", "message"];
    fn humanize(key: &str) -> String {
        let s = key.replace('_', " ");
        let mut c = s.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }
    fn table_node(t: &Value) -> PlanNode {
        let name = t.get("table_name").and_then(Value::as_str).unwrap_or("?");
        let access = t.get("access_type").and_then(Value::as_str).unwrap_or("?");
        let mut details = Vec::new();
        if let Some(k) = text(t.get("key")) {
            details.push(format!("Key: {k}"));
        }
        if let Some(c) = text(t.get("attached_condition")) {
            details.push(format!("Condition: {c}"));
        }
        if let Some(f) = text(t.get("filtered")) {
            details.push(format!("Filtered: {f}%"));
        }
        let cost = t.get("cost_info");
        let own = num(cost.and_then(|c| c.get("read_cost"))).unwrap_or(0.0) + num(cost.and_then(|c| c.get("eval_cost"))).unwrap_or(0.0);
        let label = match access {
            "ALL" => format!("Full scan on {name}"),
            "index" => format!("Index scan on {name}"),
            other => format!("{other} on {name}"),
        };
        PlanNode {
            label,
            details,
            own,
            rows: num(t.get("rows_examined_per_scan")),
            actual_rows: None,
            warn: access == "ALL",
            children: steps(t),
        }
    }
    fn steps(obj: &Value) -> Vec<PlanNode> {
        let mut out = Vec::new();
        let Some(map) = obj.as_object() else { return out };
        for (k, v) in map {
            if SKIP.contains(&k.as_str()) {
                continue;
            }
            match v {
                Value::Object(_) if k == "table" => out.push(table_node(v)),
                Value::Object(_) => out.push(step(k, v)),
                Value::Array(items) => {
                    let kids: Vec<PlanNode> = items
                        .iter()
                        .filter(|i| i.is_object())
                        .flat_map(|i| if i.get("table").is_some() || i.get("query_block").is_some() { steps(i) } else { vec![step(k, i)] })
                        .collect();
                    if kids.is_empty() {
                        continue;
                    }
                    if k == "nested_loop" {
                        out.push(PlanNode { label: "Nested loop".into(), children: kids, ..Default::default() });
                    } else {
                        out.extend(kids);
                    }
                }
                _ => {}
            }
        }
        out
    }
    fn step(key: &str, v: &Value) -> PlanNode {
        let mut details = Vec::new();
        for flag in ["using_filesort", "using_temporary_table"] {
            if v.get(flag).and_then(Value::as_bool) == Some(true) {
                details.push(humanize(flag));
            }
        }
        if let Some(m) = text(v.get("message")) {
            details.push(m);
        }
        let own = num(v.get("cost_info").and_then(|c| c.get("sort_cost"))).unwrap_or(0.0);
        PlanNode { label: humanize(key), details, own, children: steps(v), ..Default::default() }
    }
    let mut root = step("query_block", block);
    root.label = "Query".into();
    let mut notes = Vec::new();
    if let Some(c) = text(block.get("cost_info").and_then(|c| c.get("query_cost"))) {
        notes.push(format!("Query cost: {c}"));
    }
    Ok(Plan { root, unit: "cost", notes })
}

fn parse_sqlite(rows: &[Vec<Option<String>>]) -> Result<Plan, String> {
    // id, parent, notused, detail
    let items: Vec<(i64, i64, String)> = rows
        .iter()
        .filter_map(|r| {
            let id = r.first()?.as_deref()?.parse().ok()?;
            let parent = r.get(1)?.as_deref()?.parse().ok()?;
            let detail = r.get(3)?.clone()?;
            Some((id, parent, detail))
        })
        .collect();
    if items.is_empty() && !rows.is_empty() {
        return Err("Unexpected EXPLAIN QUERY PLAN output".into());
    }
    fn build(items: &[(i64, i64, String)], parent: i64) -> Vec<PlanNode> {
        items
            .iter()
            .filter(|(_, p, _)| *p == parent)
            .map(|(id, _, detail)| {
                let scan = detail.starts_with("SCAN") && !detail.contains("INDEX");
                PlanNode { label: detail.clone(), warn: scan, children: build(items, *id), ..Default::default() }
            })
            .collect()
    }
    let root = PlanNode { label: "Query".into(), children: build(&items, 0), ..Default::default() };
    Ok(Plan { root, unit: "", notes: vec!["SQLite reports no costs; full table scans are flagged.".into()] })
}

/// The plan as an indented tree. Nodes taking at least a fifth of the total are highlighted.
#[component]
pub fn PlanView(plan: Plan) -> Element {
    let total = plan.total();
    let mut lines = Vec::new();
    fn walk(n: &PlanNode, depth: usize, out: &mut Vec<(usize, PlanNode)>) {
        out.push((depth, PlanNode { children: Vec::new(), ..n.clone() }));
        for c in &n.children {
            walk(c, depth + 1, out);
        }
    }
    walk(&plan.root, 0, &mut lines);
    rsx! {
        div { class: "plan-view",
            if !plan.notes.is_empty() {
                div { class: "result-bar muted num",
                    for (i, note) in plan.notes.iter().enumerate() {
                        span { key: "{i}", class: "plan-note", "{note}" }
                    }
                }
            }
            div { class: "plan-tree",
                for (i, (depth, n)) in lines.into_iter().enumerate() {
                    {
                        let share = if total > 0.0 { n.own / total } else { 0.0 };
                        let hot = share >= 0.2 || n.warn;
                        let pct = (share * 100.0).round();
                        let rows = match (n.rows, n.actual_rows) {
                            (Some(e), Some(a)) => format!("rows {a} (est. {e})"),
                            (Some(e), None) => format!("est. rows {e}"),
                            (None, Some(a)) => format!("rows {a}"),
                            (None, None) => String::new(),
                        };
                        let own = if plan.unit.is_empty() || n.own == 0.0 {
                            String::new()
                        } else {
                            format!("{:.2} {}", n.own, plan.unit)
                        };
                        rsx! {
                            div {
                                key: "{i}",
                                class: if hot { "plan-node hot" } else { "plan-node" },
                                style: "padding-left: {depth * 18 + 10}px",
                                div { class: "plan-line",
                                    if hot {
                                        Icon { icon: LdTriangleAlert, class: "plan-warn" }
                                    }
                                    span { class: "plan-label", "{n.label}" }
                                    span { class: "spacer" }
                                    if !rows.is_empty() {
                                        span { class: "muted num", "{rows}" }
                                    }
                                    if !own.is_empty() {
                                        span { class: "muted num plan-own", "{own}" }
                                    }
                                    if total > 0.0 {
                                        span { class: "plan-bar", title: "{pct}% of the total",
                                            span { class: "plan-fill", style: "width: {pct}%" }
                                        }
                                    }
                                }
                                for (j, d) in n.details.iter().enumerate() {
                                    div { key: "{j}", class: "plan-detail muted", "{d}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(rows: Vec<Vec<Option<String>>>) -> QueryOutput {
        QueryOutput { rows, ..Default::default() }
    }

    #[test]
    fn reads_postgres_plans() {
        let json = r#"[{"Plan": {"Node Type": "Hash Join", "Join Type": "Inner", "Total Cost": 100.0, "Plan Rows": 10,
            "Hash Cond": "(a.id = b.a_id)",
            "Plans": [
              {"Node Type": "Seq Scan", "Relation Name": "a", "Alias": "a", "Total Cost": 70.0, "Plan Rows": 1000, "Filter": "(x > 1)"},
              {"Node Type": "Hash", "Total Cost": 20.0, "Plans": [
                {"Node Type": "Index Scan", "Relation Name": "b", "Alias": "bb", "Index Name": "b_pk", "Total Cost": 15.0}
              ]}
            ]}, "Planning Time": 0.1}]"#;
        let plan = parse(Engine::Postgres, &out(vec![vec![Some(json.into())]])).unwrap();
        assert_eq!(plan.root.label, "Inner Hash Join");
        assert_eq!(plan.root.own, 10.0);
        assert_eq!(plan.root.children[0].label, "Seq Scan on a");
        assert_eq!(plan.root.children[0].details, ["Filter: (x > 1)"]);
        assert_eq!(plan.root.children[1].children[0].label, "Index Scan on b bb using b_pk");
        assert_eq!(plan.total(), 100.0);
        assert_eq!(plan.unit, "cost");
        assert_eq!(plan.notes, ["Planning Time: 0.100 ms"]);
    }

    #[test]
    fn reads_mysql_plans() {
        let json = r#"{"query_block": {"select_id": 1, "cost_info": {"query_cost": "12.50"},
            "ordering_operation": {"using_filesort": true, "nested_loop": [
              {"table": {"table_name": "o", "access_type": "ALL", "rows_examined_per_scan": 100,
                 "cost_info": {"read_cost": "1.00", "eval_cost": "10.00"}, "attached_condition": "(o.x > 1)"}},
              {"table": {"table_name": "u", "access_type": "eq_ref", "key": "PRIMARY", "rows_examined_per_scan": 1,
                 "cost_info": {"read_cost": "0.50", "eval_cost": "1.00"}}}
            ]}}}"#;
        let plan = parse(Engine::MySql, &out(vec![vec![Some(json.into())]])).unwrap();
        let order = &plan.root.children[0];
        assert_eq!(order.label, "Ordering operation");
        assert_eq!(order.details, ["Using filesort"]);
        let tables = &order.children[0].children;
        assert_eq!(tables[0].label, "Full scan on o");
        assert!(tables[0].warn);
        assert_eq!(tables[0].own, 11.0);
        assert_eq!(tables[1].label, "eq_ref on u");
        assert_eq!(plan.notes, ["Query cost: 12.50"]);
    }

    #[test]
    fn reads_sqlite_plans() {
        let row = |id: &str, parent: &str, detail: &str| vec![Some(id.into()), Some(parent.into()), Some("0".into()), Some(detail.into())];
        let plan = parse(
            Engine::Sqlite,
            &out(vec![row("2", "0", "SCAN t"), row("5", "0", "SEARCH u USING INDEX u_ix (a=?)"), row("7", "5", "LIST SUBQUERY")]),
        )
        .unwrap();
        assert_eq!(plan.root.children.len(), 2);
        assert!(plan.root.children[0].warn);
        assert!(!plan.root.children[1].warn);
        assert_eq!(plan.root.children[1].children[0].label, "LIST SUBQUERY");
    }
}
