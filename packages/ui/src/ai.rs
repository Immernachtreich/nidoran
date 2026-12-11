//! The AI assistant (opt-in, Preferences → General): plain English to SQL, and
//! explanations of errors and plans, from Claude through the Anthropic Messages API.
//!
//! What it sends: the engine, the table and column names and types of the database
//! (never rows), the question, and for explanations the SQL with its error or plan.
//! The API key is kept in `Prefs.ai_key` (in `connections.json`, mode 0600, like saved
//! passwords, and blanked in exports without passwords); `ANTHROPIC_API_KEY` is used when
//! it's empty. No Rust SDK exists, so this is a plain HTTPS request (ureq, off the UI
//! thread).

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdSparkles, LdX},
    Icon,
};
use serde_json::{json, Value};

use crate::{
    app::AppState,
    db::{Engine, SchemaTable},
    plan::{Plan, PlanNode},
};

const URL: &str = "https://api.anthropic.com/v1/messages";
const MODEL: &str = "claude-opus-5-5";
/// Schema text sent at most; bigger databases are cut (the question names what matters).
const SCHEMA_CHARS: usize = 60_000;

/// What to ask.
#[derive(Clone, PartialEq, Debug)]
pub enum Ask {
    /// Write SQL for this request.
    Write(String),
    /// Why this SQL failed with this error.
    Error { sql: String, error: String },
    /// What this plan says about this SQL.
    Plan { sql: String, plan: String },
}

/// Claude's answer: SQL (possibly empty) and a short explanation.
#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct Answer {
    pub sql: String,
    pub explanation: String,
}

/// The tables as `name(column type, …)` lines: names and types only.
pub fn schema_text(tables: &[SchemaTable]) -> String {
    let mut out = String::new();
    for t in tables {
        let name = match &t.schema {
            Some(s) => format!("{s}.{}", t.name),
            None => t.name.clone(),
        };
        let cols: Vec<String> = t.columns.iter().map(|c| format!("{} {}", c.name, c.data_type)).collect();
        let line = format!("{name}({})\n", cols.join(", "));
        if out.len() + line.len() > SCHEMA_CHARS {
            out += "… (more tables not listed)\n";
            break;
        }
        out += &line;
    }
    out
}

/// A plan as indented text.
pub fn plan_text(plan: &Plan) -> String {
    fn walk(n: &PlanNode, depth: usize, unit: &str, out: &mut String) {
        out.push_str(&format!("{}{} ({unit} {:.1}", "  ".repeat(depth), n.label, n.own));
        if let Some(r) = n.rows {
            out.push_str(&format!(", rows {r}"));
        }
        if let Some(r) = n.actual_rows {
            out.push_str(&format!(", actual rows {r}"));
        }
        out.push_str(")\n");
        for d in &n.details {
            out.push_str(&format!("{}  {d}\n", "  ".repeat(depth)));
        }
        for c in &n.children {
            walk(c, depth + 1, unit, out);
        }
    }
    let mut out = String::new();
    walk(&plan.root, 0, plan.unit, &mut out);
    for note in &plan.notes {
        out.push_str(&format!("{note}\n"));
    }
    out
}

fn dialect(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PostgreSQL",
        Engine::MySql => "MySQL",
        // Notebooks and query tabs are SQL only; Redis/MongoDB never get here.
        Engine::Sqlite | Engine::Redis | Engine::Mongo => "SQLite",
    }
}

/// The request body for `ask` on `engine` with `schema`.
fn body(engine: Engine, version: &str, schema: &str, ask: &Ask) -> Value {
    let system = format!(
        "You help a developer working in a {db} database ({version}) in a desktop SQL client.\n\
         Reply with JSON: \"sql\" is SQL for the editor (or \"\" when none is useful) and \
         \"explanation\" is a short plain-text explanation, a few sentences at most.\n\
         Write {db} SQL that uses only the tables and columns listed below, quoting \
         identifiers where the dialect needs it. Prefer read-only queries; if a change is \
         asked for, write it but say in the explanation what it changes. Never invent \
         columns: if something needed is missing, say so instead.\n\nTables:\n{schema}",
        db = dialect(engine),
    );
    let user = match ask {
        Ask::Write(q) => format!("Write SQL for this: {q}"),
        Ask::Error { sql, error } => {
            format!("This SQL failed. Explain why, and give fixed SQL if you can.\n\nSQL:\n{sql}\n\nError:\n{error}")
        }
        Ask::Plan { sql, plan } => format!(
            "Explain this query plan: where the time goes and what would make it faster (an index, a rewrite). \
             Put suggested SQL (e.g. CREATE INDEX) in \"sql\".\n\nSQL:\n{sql}\n\nPlan:\n{plan}"
        ),
    };
    json!({
        "model": MODEL,
        "max_tokens": 16000,
        "output_config": {
            "effort": "medium",
            "format": {
                "type": "json_schema",
                "schema": {
                    "type": "object",
                    "properties": {
                        "sql": {"type": "string"},
                        "explanation": {"type": "string"}
                    },
                    "required": ["sql", "explanation"],
                    "additionalProperties": false
                }
            }
        },
        // If a safety classifier declines, the server retries on a model suited to it.
        "fallbacks": "default",
        "system": system,
        "messages": [{"role": "user", "content": user}]
    })
}

/// The answer from a Messages API response, or why there isn't one.
fn answer(response: &Value) -> Result<Answer, String> {
    if let Some(e) = response.get("error") {
        return Err(e.get("message").and_then(Value::as_str).unwrap_or("The API returned an error").to_string());
    }
    match response.get("stop_reason").and_then(Value::as_str) {
        Some("refusal") => {
            let why = response.pointer("/stop_details/explanation").and_then(Value::as_str).unwrap_or("no reason given");
            return Err(format!("Claude declined to answer: {why}"));
        }
        Some("max_tokens") => return Err("The answer was cut short; ask for something smaller".into()),
        _ => {}
    }
    let text = response
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.iter().find(|b| b.get("type").and_then(Value::as_str) == Some("text")))
        .and_then(|b| b.get("text"))
        .and_then(Value::as_str)
        .ok_or("The answer had no text")?;
    serde_json::from_str(text).map_err(|e| format!("Could not read the answer: {e}"))
}

/// The key from Preferences, else `ANTHROPIC_API_KEY`.
fn key(state: AppState) -> Option<String> {
    let saved = state.data.peek().prefs.ai_key.trim().to_string();
    if !saved.is_empty() {
        return Some(saved);
    }
    std::env::var("ANTHROPIC_API_KEY").ok().filter(|k| !k.trim().is_empty())
}

/// Ask Claude about the database `db` on connection `conn`.
pub async fn ask(state: AppState, conn: u64, db: String, ask: Ask) -> Result<Answer, String> {
    let key = key(state).ok_or("Add an Anthropic API key in Preferences → General first")?;
    let (pool, engine, version) = {
        let sessions = state.sessions.peek();
        let s = sessions.get(&conn).ok_or("Not connected")?;
        (s.sql().ok_or("The assistant is for SQL databases")?, s.config.engine, s.version.clone())
    };
    let schema = schema_text(&pool.columns(&db).await.unwrap_or_default());
    let request = body(engine, &version, &schema, &ask).to_string();
    let response = tokio::task::spawn_blocking(move || -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .user_agent(concat!("nidoran/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(std::time::Duration::from_secs(20)))
            .timeout_global(Some(std::time::Duration::from_secs(300)))
            // Error responses carry a JSON message worth showing.
            .http_status_as_error(false)
            .build()
            .into();
        let mut res = agent
            .post(URL)
            .header("x-api-key", &key)
            .header("anthropic-version", "2026-10-21")
            .header("anthropic-beta", "server-side-fallback-2026-07-01")
            .header("content-type", "application/json")
            .send(&request)
            .map_err(|e| format!("Could not reach the Anthropic API: {e}"))?;
        let status = res.status().as_u16();
        let text = res.body_mut().read_to_string().map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|_| format!("The API answered {status}: {}", text.chars().take(300).collect::<String>()))
    })
    .await
    .map_err(|e| e.to_string())??;
    answer(&response)
}

/// The assistant's dialog: a question box for `Ask::Write` (when `ask` is None), else
/// the explanation of `ask`, asked at once. `on_insert` puts SQL in the editor.
#[component]
pub fn AiDialog(conn: u64, db: String, ask: Option<Ask>, on_insert: EventHandler<String>, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut question = use_signal(String::new);
    let result = use_signal(|| None::<Option<Result<Answer, String>>>);
    let db = use_signal(|| db);
    let run = move |a: Ask| {
        let mut result = result;
        if matches!(*result.peek(), Some(None)) {
            return;
        }
        result.set(Some(None));
        let database = db.peek().clone();
        spawn(async move {
            let out = self::ask(state, conn, database, a).await;
            result.set(Some(Some(out)));
        });
    };
    let explaining = ask.is_some();
    use_hook(move || {
        if let Some(a) = ask {
            run(a);
        }
    });
    let busy = matches!(result(), Some(None));
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal ai-dialog",
            role: "dialog",
            aria_label: "AI assistant",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title",
                    Icon { icon: LdSparkles }
                    if explaining {
                        "Explain"
                    } else {
                        "Ask for SQL"
                    }
                }
                span { class: "spacer" }
                button { class: "icon-btn", title: "Close", onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            if !explaining {
                textarea {
                    class: "ai-question",
                    rows: "3",
                    placeholder: "e.g. customers who ordered more than 3 times last month, with their total",
                    value: "{question}",
                    disabled: busy,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| question.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter && !e.modifiers().shift() {
                            e.prevent_default();
                            let q = question.peek().trim().to_string();
                            if !q.is_empty() {
                                run(Ask::Write(q));
                            }
                        }
                    },
                }
                p { class: "muted small", "Sends table and column names (not rows) and your question to Anthropic." }
            }
            match result() {
                None => rsx! {},
                Some(None) => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Thinking…"
                    }
                },
                Some(Some(Err(e))) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Some(Ok(a))) => rsx! {
                    p { class: "ai-explanation", "{a.explanation}" }
                    if !a.sql.trim().is_empty() {
                        pre { class: "ai-sql", "{a.sql}" }
                    }
                },
            }
            div { class: "actions",
                button { class: "btn", onclick: move |_| on_close.call(()), "Close" }
                if let Some(Some(Ok(a))) = result().filter(|r| matches!(r, Some(Ok(a)) if !a.sql.trim().is_empty())) {
                    button {
                        class: "btn btn-primary",
                        onclick: move |_| {
                            on_insert.call(a.sql.clone());
                            on_close.call(());
                        },
                        "Add to editor"
                    }
                } else if !explaining {
                    button {
                        class: "btn btn-primary",
                        disabled: busy || question.read().trim().is_empty(),
                        onclick: move |_| {
                            let q = question.peek().trim().to_string();
                            run(Ask::Write(q));
                        },
                        Icon { icon: LdSparkles }
                        "Ask"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Column;

    #[test]
    fn sends_names_only_and_reads_answers() {
        let tables = vec![SchemaTable {
            schema: Some("public".into()),
            name: "users".into(),
            columns: vec![Column { name: "id".into(), data_type: "int4".into() }, Column { name: "email".into(), data_type: "text".into() }],
        }];
        let schema = schema_text(&tables);
        assert_eq!(schema, "public.users(id int4, email text)\n");
        let b = body(Engine::Postgres, "17", &schema, &Ask::Write("count users".into()));
        assert_eq!(b["model"], MODEL);
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert!(b["system"].as_str().unwrap().contains("public.users(id int4, email text)"));

        let ok = json!({"stop_reason": "end_turn", "content": [{"type": "text", "text": "{\"sql\":\"SELECT 1\",\"explanation\":\"x\"}"}]});
        assert_eq!(answer(&ok).unwrap().sql, "SELECT 1");
        let refused = json!({"stop_reason": "refusal", "stop_details": {"explanation": "nope"}, "content": []});
        assert!(answer(&refused).unwrap_err().contains("nope"));
        let err = json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}});
        assert_eq!(answer(&err).unwrap_err(), "invalid x-api-key");
    }
}
