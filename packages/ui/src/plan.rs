//! Query plans: `EXPLAIN` per engine, parsed into one tree shape and drawn as an indented
//! tree where each node shows its share of the plan's cost (or, after ANALYZE, its time).
//!
//! - Postgres: `EXPLAIN (FORMAT JSON)`, with ANALYZE optionally (it runs the statement).
//! - MySQL: `EXPLAIN FORMAT=JSON`.
//! - SQLite: `EXPLAIN QUERY PLAN`, which has no costs; full scans are flagged instead.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCopy, LdLightbulb, LdTriangleAlert},
    Icon,
};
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
    /// Set on a full table scan: what it reads, for index suggestions.
    pub scan: Option<Scan>,
    pub children: Vec<PlanNode>,
}

/// A table read start to end.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Scan {
    /// As the plan names it (MySQL: the alias, if the query gave one).
    pub table: String,
    pub alias: Option<String>,
    /// The filter applied while scanning, if the plan reports it.
    pub condition: Option<String>,
}

/// An index that could replace a full scan.
#[derive(Clone, PartialEq, Debug)]
pub struct IndexSuggestion {
    pub table: crate::db::TableRef,
    pub columns: Vec<String>,
    pub sql: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    pub root: PlanNode,
    /// What `own` measures: "cost" or "ms".
    pub unit: &'static str,
    /// Planning / execution time and the like.
    pub notes: Vec<String>,
    /// Indexes that may help (see [`suggest`]); filled in by the caller.
    pub suggestions: Vec<IndexSuggestion>,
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
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => format!("EXPLAIN QUERY PLAN {sql}"),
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
        Engine::Redis | Engine::Mongo => Err("Explain is for SQL databases".into()),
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
            scan: (kind == "Seq Scan").then(|| Scan {
                table: p.get("Relation Name").and_then(Value::as_str).unwrap_or_default().to_string(),
                alias: p.get("Alias").and_then(Value::as_str).map(String::from),
                condition: text(p.get("Filter")),
            }),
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
    Ok(Plan { root, unit: if analyzed { "ms" } else { "cost" }, notes, suggestions: Vec::new() })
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
            scan: (access == "ALL").then(|| Scan {
                table: name.to_string(),
                alias: None,
                condition: text(t.get("attached_condition")),
            }),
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
    Ok(Plan { root, unit: "cost", notes, suggestions: Vec::new() })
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
                let full = detail.starts_with("SCAN") && !detail.contains("INDEX");
                // "SCAN t", "SCAN TABLE t AS x" (older versions), "SCAN t VIRTUAL TABLE …"
                let scan = full.then(|| {
                    let words: Vec<&str> = detail.split_whitespace().skip(1).filter(|w| *w != "TABLE").collect();
                    Scan {
                        table: words.first().copied().unwrap_or_default().to_string(),
                        alias: (words.get(1) == Some(&"AS")).then(|| words.get(2).copied().unwrap_or_default().to_string()),
                        condition: None,
                    }
                });
                PlanNode { label: detail.clone(), warn: full, scan, children: build(items, *id), ..Default::default() }
            })
            .collect()
    }
    let root = PlanNode { label: "Query".into(), children: build(&items, 0), ..Default::default() };
    Ok(Plan {
        root,
        unit: "",
        notes: vec!["SQLite reports no costs; full table scans are flagged.".into()],
        suggestions: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Index suggestions
// ---------------------------------------------------------------------------

/// Text of a name token, without its quotes.
fn unquote(word: &str) -> String {
    let w = word.trim();
    match (w.chars().next(), w.chars().last()) {
        (Some(a @ ('"' | '`')), Some(b)) if a == b && w.len() >= 2 => w[1..w.len() - 1].replace(&format!("{a}{a}"), &a.to_string()),
        _ => w.to_string(),
    }
}

/// Tables in `FROM` / `JOIN` and the aliases they get: (alias, table).
fn aliases(sql: &str) -> Vec<(String, String)> {
    use crate::sql::Kind;
    let tokens: Vec<_> = crate::sql::tokenize(sql).into_iter().filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment)).collect();
    let text = |i: usize| tokens.get(i).map_or("", |t| &sql[t.start..t.end]);
    let name = |i: usize| tokens.get(i).is_some_and(|t| matches!(t.kind, Kind::Ident | Kind::Quoted));
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let w = text(i).to_ascii_uppercase();
        if (w == "FROM" || w == "JOIN" || (w == "," && out.last().is_some())) && name(i + 1) {
            // schema.table
            let mut j = i + 1;
            while text(j + 1) == "." && name(j + 2) {
                j += 2;
            }
            let table = unquote(text(j));
            let mut k = j + 1;
            if text(k).eq_ignore_ascii_case("AS") {
                k += 1;
            }
            let alias = if name(k) { unquote(text(k)) } else { table.clone() };
            out.push((alias, table));
            i = j;
        }
        i += 1;
    }
    out
}

/// How a column is compared in a condition.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Use {
    Equal,
    Range,
}

/// Columns of a table (`columns`) compared in `text` (a plan's filter, or the whole
/// query), in the order they first appear. A qualified name counts only when its
/// qualifier is in `names` (the table's name or alias); columns inside function calls
/// are skipped, since a plain index wouldn't serve them.
fn compared(text: &str, columns: &[String], names: &[String]) -> Vec<(String, Use)> {
    use crate::sql::Kind;
    let tokens: Vec<_> = crate::sql::tokenize(text).into_iter().filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment)).collect();
    let word = |i: usize| tokens.get(i).map_or("", |t| &text[t.start..t.end]);
    let is_name = |i: usize| tokens.get(i).is_some_and(|t| matches!(t.kind, Kind::Ident | Kind::Quoted | Kind::Keyword | Kind::Type));
    // The operator starting at token `i` (several punctuation tokens make one, e.g. `<=`).
    let op_at = |i: usize| -> (String, usize) {
        let mut op = String::new();
        let mut j = i;
        while let Some(t) = tokens.get(j).filter(|t| t.kind == Kind::Punct && "<>=!~".contains(&text[t.start..t.end])) {
            op.push_str(&text[t.start..t.end]);
            j += 1;
        }
        if op.is_empty() {
            (word(i).to_ascii_uppercase(), i + 1)
        } else {
            (op, j)
        }
    };
    let classify = |op: &str| match op {
        "=" | "IN" | "IS" => Some(Use::Equal),
        "<" | ">" | "<=" | ">=" | "BETWEEN" | "LIKE" | "~~" => Some(Use::Range),
        _ => None,
    };
    let mut out: Vec<(String, Use)> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if !is_name(i) || (i > 0 && word(i - 1) == ".") {
            i += 1;
            continue;
        }
        // name(.name)*
        let mut parts = vec![unquote(word(i))];
        let mut j = i;
        while word(j + 1) == "." && is_name(j + 2) {
            parts.push(unquote(word(j + 2)));
            j += 2;
        }
        let column = parts.last().cloned().unwrap_or_default();
        let qualifier = (parts.len() >= 2).then(|| parts[parts.len() - 2].clone());
        let Some(column) = columns.iter().find(|c| c.eq_ignore_ascii_case(&column)).cloned() else {
            i = j + 1;
            continue;
        };
        if qualifier.as_ref().is_some_and(|q| !names.iter().any(|n| n.eq_ignore_ascii_case(q))) {
            i = j + 1;
            continue;
        }
        // Skip casts and closing brackets after the name: `(status)::text = …`.
        let mut k = j + 1;
        loop {
            if word(k) == ")" {
                k += 1;
            } else if word(k) == ":" && word(k + 1) == ":" {
                k += 3;
            } else {
                break;
            }
        }
        let (op, _) = op_at(k);
        let mut how = classify(&op);
        // Or on the right: `… = column`.
        if how.is_none() {
            let mut b = i;
            while b > 0 && word(b - 1) == "(" {
                b -= 1;
            }
            let inside_call = b < i && b > 0 && tokens.get(b - 1).is_some_and(|t| matches!(t.kind, Kind::Function | Kind::Ident));
            if !inside_call && b > 0 && word(b - 1) == "=" && !matches!(word(b.saturating_sub(2)), "<" | ">" | "!") {
                how = Some(Use::Equal);
            }
        } else {
            let mut b = i;
            while b > 0 && word(b - 1) == "(" {
                b -= 1;
            }
            if b < i && b > 0 && tokens.get(b - 1).is_some_and(|t| matches!(t.kind, Kind::Function | Kind::Ident)) {
                how = None;
            }
        }
        if let Some(how) = how {
            match out.iter_mut().find(|(c, _)| *c == column) {
                Some((_, u)) if how == Use::Equal => *u = Use::Equal,
                Some(_) => {}
                None => out.push((column, how)),
            }
        }
        i = j + 1;
    }
    out
}

fn scans(n: &PlanNode, out: &mut Vec<Scan>) {
    if let Some(s) = &n.scan {
        out.push(s.clone());
    }
    for c in &n.children {
        scans(c, out);
    }
}

/// Indexes for the tables `plan` scans in full, on the columns the scan filters by:
/// equality columns first, then one range column, three at most. Without a filter in the
/// plan (SQLite), the query's conditions on the table are used. Tables are looked up in
/// `tables` (of `database`); a scan that filters nothing gets no suggestion.
pub fn suggest(engine: Engine, plan: &Plan, sql: &str, database: &str, tables: &[crate::db::SchemaTable]) -> Vec<IndexSuggestion> {
    let mut found = Vec::new();
    scans(&plan.root, &mut found);
    let from = aliases(sql);
    let mut out: Vec<IndexSuggestion> = Vec::new();
    for scan in found {
        // MySQL names the alias; map it back to the table.
        let name = from.iter().find(|(a, _)| a.eq_ignore_ascii_case(&scan.table)).map_or(scan.table.clone(), |(_, t)| t.clone());
        let Some(t) = tables
            .iter()
            .filter(|t| t.name.eq_ignore_ascii_case(&name))
            .min_by_key(|t| t.schema.as_deref() != Some("public"))
        else {
            continue;
        };
        let mut names = vec![t.name.clone(), scan.table.clone()];
        names.extend(scan.alias.clone());
        names.extend(from.iter().filter(|(_, tb)| tb.eq_ignore_ascii_case(&t.name)).map(|(a, _)| a.clone()));
        let text = match (&scan.condition, engine) {
            (Some(c), _) => c.clone(),
            (None, Engine::Sqlite) => sql.to_string(),
            (None, _) => continue,
        };
        let columns: Vec<String> = t.columns.iter().map(|c| c.name.clone()).collect();
        let used = compared(&text, &columns, &names);
        let mut cols: Vec<String> = used.iter().filter(|(_, u)| *u == Use::Equal).map(|(c, _)| c.clone()).collect();
        cols.extend(used.iter().find(|(_, u)| *u == Use::Range).map(|(c, _)| c.clone()));
        cols.truncate(3);
        if cols.is_empty() || out.iter().any(|s| s.table.name == t.name && s.columns == cols) {
            continue;
        }
        let quote = if engine == Engine::MySql { crate::db::quote_mysql } else { crate::db::quote_ident };
        let mut index = format!("idx_{}_{}", t.name, cols.join("_")).to_lowercase().replace(|c: char| !c.is_alphanumeric() && c != '_', "_");
        index.truncate(60);
        let relation = match &t.schema {
            Some(s) if engine == Engine::Postgres => format!("{}.{}", quote(s), quote(&t.name)),
            _ => quote(&t.name),
        };
        let list: Vec<String> = cols.iter().map(|c| quote(c)).collect();
        let display = match &t.schema {
            Some(s) if s != "public" => format!("{s}.{}", t.name),
            _ => t.name.clone(),
        };
        out.push(IndexSuggestion {
            table: crate::db::TableRef { database: database.into(), schema: t.schema.clone(), name: t.name.clone(), display },
            sql: format!("CREATE INDEX {} ON {relation} ({});", quote(&index), list.join(", ")),
            columns: cols,
        });
    }
    out
}

/// The plan as an indented tree. Nodes taking at least a fifth of the total are highlighted.
#[component]
pub fn PlanView(plan: Plan, #[props(default)] on_use: Option<EventHandler<String>>) -> Element {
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
            if !plan.suggestions.is_empty() {
                div { class: "plan-suggest",
                    div { class: "plan-suggest-head",
                        Icon { icon: LdLightbulb }
                        span { class: "section-label", "Indexes that may help" }
                        span { class: "muted",
                            "These tables are read in full and filtered. Check how often they are written, and try the plan again after adding one."
                        }
                    }
                    for (i, s) in plan.suggestions.iter().cloned().enumerate() {
                        div { key: "{i}", class: "plan-suggest-item",
                            code { "{s.sql}" }
                            span { class: "spacer" }
                            button {
                                class: "icon-btn",
                                title: "Copy",
                                onclick: {
                                    let text = s.sql.clone();
                                    move |_| {
                                        let arg = serde_json::to_string(&text).unwrap_or_default();
                                        let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                                    }
                                },
                                Icon { icon: LdCopy }
                            }
                            if let Some(on_use) = on_use {
                                button {
                                    class: "btn",
                                    title: "Add the statement to the end of the editor",
                                    onclick: {
                                        let text = s.sql.clone();
                                        move |_| on_use.call(text.clone())
                                    },
                                    "Add to editor"
                                }
                            }
                        }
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

    fn table(schema: Option<&str>, name: &str, cols: &[&str]) -> crate::db::SchemaTable {
        crate::db::SchemaTable {
            schema: schema.map(String::from),
            name: name.into(),
            columns: cols.iter().map(|c| crate::db::Column { name: c.to_string(), data_type: String::new() }).collect(),
        }
    }

    #[test]
    fn suggests_indexes_for_filtered_full_scans() {
        let tables = [
            table(Some("public"), "orders", &["id", "status", "created_at", "user_id", "total"]),
            table(Some("public"), "users", &["id", "email", "name", "age"]),
        ];
        // Postgres: from the scan's filter, equality first, casts skipped.
        let json = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "o", "Total Cost": 500.0,
            "Filter": "((created_at > '2024-01-01'::date) AND ((status)::text = 'open'::text))"}}]"#;
        let plan = parse(Engine::Postgres, &out(vec![vec![Some(json.into())]])).unwrap();
        let s = suggest(Engine::Postgres, &plan, "select * from orders o where …", "shop", &tables);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].columns, ["status", "created_at"]);
        assert_eq!(s[0].sql, r#"CREATE INDEX "idx_orders_status_created_at" ON "public"."orders" ("status", "created_at");"#);
        // A scan without a filter reads everything anyway: nothing to suggest.
        let json = r#"[{"Plan": {"Node Type": "Seq Scan", "Relation Name": "orders", "Alias": "orders", "Total Cost": 500.0}}]"#;
        let plan = parse(Engine::Postgres, &out(vec![vec![Some(json.into())]])).unwrap();
        assert!(suggest(Engine::Postgres, &plan, "select * from orders", "shop", &tables).is_empty());

        // MySQL names the alias; `!=` can't use an index.
        let json = r#"{"query_block": {"table": {"table_name": "o", "access_type": "ALL",
            "attached_condition": "((`shop`.`o`.`user_id` = 5) and (`shop`.`o`.`total` > 10) and (`shop`.`o`.`status` <> 'x'))"}}}"#;
        let plan = parse(Engine::MySql, &out(vec![vec![Some(json.into())]])).unwrap();
        let s = suggest(Engine::MySql, &plan, "SELECT * FROM orders AS o WHERE o.user_id = 5", "shop", &tables);
        assert_eq!(s[0].columns, ["user_id", "total"]);
        assert_eq!(s[0].sql, "CREATE INDEX `idx_orders_user_id_total` ON `orders` (`user_id`, `total`);");

        // SQLite: no filter in the plan, so the query's conditions on that table.
        let row = |detail: &str| vec![Some("2".into()), Some("0".into()), Some("0".into()), Some(detail.into())];
        let plan = parse(Engine::Sqlite, &out(vec![row("SCAN u")])).unwrap();
        let sql = "SELECT * FROM users u JOIN orders o ON o.user_id = u.id \
                   WHERE lower(u.email) = 'x' AND u.age >= 30 AND 'a' = u.name AND o.total > 1";
        let s = suggest(Engine::Sqlite, &plan, sql, "main", &[table(None, "users", &["id", "email", "name", "age"]), table(None, "orders", &["id", "user_id", "total"])]);
        assert_eq!(s[0].columns, ["id", "name", "age"], "email is inside a function; orders' columns aren't this table's");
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
