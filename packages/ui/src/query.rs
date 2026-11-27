//! SQL query tab: an editor with highlighting, autocomplete and formatting, and a
//! grid for what the query returns.
//!
//! The editor is a transparent `<textarea>` laid over a highlighted `<pre>` of the same
//! text. The textarea is owned by the browser (undo, IME, selection keep working); a small
//! script reports its text and caret to Rust and edits it on request.

use std::time::Instant;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdColumns3, LdLoaderCircle, LdPlay, LdSquareTerminal, LdTable, LdWandSparkles},
    Icon,
};
use serde::Deserialize;

use crate::{
    app::AppState,
    json::{looks_like_json, JsonCell, JsonDoc},
    db::{QueryOutput, QUERY_ROW_LIMIT},
    sql::{self, Completion, ItemKind},
};

/// Messages from the editor script.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Msg {
    /// Text and selection (UTF-16 offsets). `edit`: sent for typing, not caret moves.
    State { v: String, s: usize, e: usize, edit: bool },
    /// A key pressed while the suggestion list is open.
    Key { k: String },
    Run,
    Format,
    /// Ctrl+Space
    Complete,
}

/// Installs `nidoranInsert` (replace a range, keeping undo) once, then wires one editor.
/// `ID` is replaced with the textarea's id.
const EDITOR_JS: &str = r#"
window.nidoranInsert ??= (id, from, to, text) => {
  const ta = document.getElementById(id);
  if (!ta) return;
  ta.focus();
  ta.setSelectionRange(from, to);
  // execCommand keeps the edit on the undo stack; setRangeText is the fallback.
  if (!document.execCommand('insertText', false, text)) {
    ta.setRangeText(text, from, to, 'end');
    ta.dispatchEvent(new Event('input'));
  }
};
let ta;
while (!(ta = document.getElementById(ID))) await new Promise((r) => setTimeout(r, 20));
const editor = ta.closest('.sql-editor');
const state = (edit) =>
  dioxus.send({ t: 'state', v: ta.value, s: ta.selectionStart, e: ta.selectionEnd, edit });
ta.addEventListener('input', () => state(true));
ta.addEventListener('mouseup', () => state(false));
ta.addEventListener('keyup', () => state(false));
ta.addEventListener('blur', () => dioxus.send({ t: 'key', k: 'Escape' }));
ta.addEventListener('keydown', (e) => {
  const mod = e.ctrlKey || e.metaKey;
  if (mod && e.key === 'Enter') {
    e.preventDefault();
    state(false);
    dioxus.send({ t: 'run' });
  } else if (mod && e.shiftKey && e.key.toLowerCase() === 'f') {
    e.preventDefault();
    dioxus.send({ t: 'format' });
  } else if (mod && e.key === ' ') {
    e.preventDefault();
    state(false);
    dioxus.send({ t: 'complete' });
  } else if (!mod && editor.querySelector('.ac-popup')
             && ['ArrowDown', 'ArrowUp', 'Enter', 'Tab', 'Escape'].includes(e.key)) {
    e.preventDefault();
    dioxus.send({ t: 'key', k: e.key });
  } else if (!mod && e.key === 'Tab') {
    e.preventDefault();
    document.execCommand('insertText', false, '  ');
  }
});
state(false);
"#;

#[component]
pub fn QueryView(id: u64, conn: u64, database: String, initial: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let editor_id = format!("sql-{id}");
    let mut sql = use_signal(|| initial.clone());
    // Selection as byte offsets into `sql`.
    let mut selection = use_signal(|| (initial.len(), initial.len()));
    let mut ac_open = use_signal(|| false);
    let mut ac_force = use_signal(|| false);
    let mut ac_index = use_signal(|| 0usize);
    // Set after inserting a suggestion so the edit it causes doesn't reopen the list.
    let mut ac_suppress = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<QueryOutput, String>>);
    let mut elapsed = use_signal(|| 0u128);
    let running = use_signal(|| false);
    let db = use_signal(|| database.clone());

    let session = state.sessions.read().get(&conn).map(|s| (s.pool.clone(), s.config.engine, s.config.display_name()));
    let Some((_, engine, conn_name)) = session.clone() else {
        return rsx! {};
    };
    let schema = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).map(|s| s.pool.clone());
        match pool {
            Some(pool) => pool.columns(&db()).await.unwrap_or_default(),
            None => Vec::new(),
        }
    });

    let completion: Option<Completion> = if ac_open() {
        let (start, end) = selection();
        let tables = schema.read();
        (start == end)
            .then(|| sql::complete(&sql.read(), end, tables.as_deref().unwrap_or_default(), engine, ac_force()))
            .flatten()
    } else {
        None
    };

    let run = move || {
        // Rebound so the closure stays Fn (and Copy).
        let mut running = running;
        if running() {
            return;
        }
        let (start, end) = selection();
        let text = sql.read().clone();
        // Run just the selection when there is one.
        let chosen = if start < end { text[start..end].to_string() } else { text };
        if chosen.trim().is_empty() {
            return;
        }
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else { return };
        running.set(true);
        let db = db();
        spawn(async move {
            let started = Instant::now();
            let out = pool.run(&db, &chosen).await;
            elapsed.set(started.elapsed().as_millis());
            result.set(Some(out));
            running.set(false);
        });
    };

    let insert = {
        let editor_id = editor_id.clone();
        move |from: usize, to: usize, text: String| {
            let current = sql.peek().clone();
            let (from, to) = (sql::byte_to_utf16(&current, from), sql::byte_to_utf16(&current, to));
            let call = format!(
                "window.nidoranInsert({editor_id:?}, {from}, {to}, {})",
                serde_json::to_string(&text).unwrap_or_default()
            );
            let _ = document::eval(&call);
        }
    };

    // Accept suggestion `index` of the list computed from the current text.
    // Suggestions for the current text and caret, as the list shows them.
    let suggestions = move || {
        let (_, cursor) = *selection.peek();
        let tables = schema.peek();
        sql::complete(&sql.peek(), cursor, tables.as_deref().unwrap_or_default(), engine, *ac_force.peek())
    };

    let accept = {
        let insert = insert.clone();
        move |index: usize| {
            let (mut ac_suppress, mut ac_open, mut ac_force) = (ac_suppress, ac_open, ac_force);
            let cursor = selection.peek().1;
            let found = suggestions();
            if let Some(item) = found.as_ref().and_then(|c| c.items.get(index)) {
                ac_suppress.set(true);
                insert(found.as_ref().map_or(cursor, |c| c.start), cursor, item.insert.clone());
            }
            ac_open.set(false);
            ac_force.set(false);
        }
    };

    let format_all = {
        let insert = insert.clone();
        move || {
            let current = sql.peek().clone();
            let formatted = sql::format(&current, engine);
            if formatted != current {
                insert(0, current.len(), formatted);
            }
        }
    };

    use_future({
        let editor_id = editor_id.clone();
        let accept = accept.clone();
        let format_all = format_all.clone();
        move || {
            let script = EDITOR_JS.replace("ID", &format!("{editor_id:?}"));
            let accept = accept.clone();
            let format_all = format_all.clone();
            async move {
                let mut eval = document::eval(&script);
                while let Ok(msg) = eval.recv::<Msg>().await {
                    match msg {
                        Msg::State { v, s, e, edit } => {
                            let range = (sql::utf16_to_byte(&v, s), sql::utf16_to_byte(&v, e));
                            let changed = *sql.peek() != v;
                            if !changed && *selection.peek() == range {
                                continue;
                            }
                            if changed {
                                sql.set(v);
                            }
                            selection.set(range);
                            if edit && !ac_suppress() {
                                ac_open.set(true);
                            } else if !edit {
                                // The caret moved without typing.
                                ac_open.set(false);
                                ac_force.set(false);
                            }
                            ac_suppress.set(false);
                            ac_index.set(0);
                        }
                        Msg::Key { k } => match k.as_str() {
                            "ArrowDown" => {
                                let count = suggestions().map_or(0, |c| c.items.len());
                                ac_index.set((ac_index() + 1).min(count.saturating_sub(1)));
                            }
                            "ArrowUp" => ac_index.set(ac_index().saturating_sub(1)),
                            "Enter" | "Tab" => accept(ac_index()),
                            _ => {
                                ac_open.set(false);
                                ac_force.set(false);
                            }
                        },
                        Msg::Run => run(),
                        Msg::Format => format_all(),
                        Msg::Complete => {
                            ac_force.set(true);
                            ac_open.set(true);
                            ac_index.set(0);
                        }
                    }
                }
            }
        }
    });

    let item_count = completion.as_ref().map_or(0, |c| c.items.len());
    let selected = if item_count == 0 { 0 } else { ac_index().min(item_count - 1) };
    let text = sql.read().clone();
    let tokens = sql::tokenize(&text);
    // The suggestion list hangs off the start of the word being completed.
    let split = completion.as_ref().map_or(tokens.len(), |c| tokens.partition_point(|t| t.start < c.start));
    let has_selection = selection().0 < selection().1;

    rsx! {
        div { class: "table-view query-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdSquareTerminal }
                }
                div { class: "table-title",
                    h2 { "Query" }
                    span { class: "muted", "{conn_name} / {database}" }
                }
                span { class: "spacer" }
                span { class: "muted hint",
                    "Ctrl+Enter run · Ctrl+Space suggest · Ctrl+Shift+F format"
                }
                button {
                    class: "btn",
                    title: "Format (Ctrl+Shift+F)",
                    onclick: {
                        let format_all = format_all.clone();
                        move |_| format_all()
                    },
                    Icon { icon: LdWandSparkles }
                    "Format"
                }
                button {
                    class: "btn btn-primary",
                    title: "Run (Ctrl+Enter)",
                    disabled: running(),
                    onclick: move |_| run(),
                    if running() {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                    } else {
                        Icon { icon: LdPlay }
                    }
                    if has_selection {
                        "Run selection"
                    } else {
                        "Run"
                    }
                }
            }
            div { class: "sql-editor",
                div { class: "sql-stack",
                    pre { class: "sql-highlight", aria_hidden: "true",
                        for t in tokens[..split].iter() {
                            span { class: t.kind.class(), "{&text[t.start..t.end]}" }
                        }
                        if completion.is_some() {
                            span { class: "ac-anchor",
                                Popup {
                                    completion: completion.clone(),
                                    selected,
                                    on_pick: {
                                        let accept = accept.clone();
                                        move |i| accept(i)
                                    },
                                }
                            }
                        }
                        for t in tokens[split..].iter() {
                            span { class: t.kind.class(), "{&text[t.start..t.end]}" }
                        }
                        // Keeps a trailing empty line as tall as the textarea's.
                        "\n "
                    }
                    textarea {
                        id: "{editor_id}",
                        class: "sql-input",
                        spellcheck: false,
                        autocomplete: "off",
                        autocapitalize: "off",
                        wrap: "off",
                        placeholder: "SELECT * FROM …",
                        // Set once; the browser owns the text from here on.
                        initial_value: "{initial}",
                    }
                }
            }
            Results {
                result: result(),
                elapsed: elapsed(),
                running: running(),
                conn,
                database: database.clone(),
            }
        }
    }
}

#[component]
fn Popup(completion: Option<Completion>, selected: usize, on_pick: EventHandler<usize>) -> Element {
    let Some(completion) = completion else { return rsx! {} };
    rsx! {
        div { class: "ac-popup", role: "listbox",
            for (i, item) in completion.items.into_iter().enumerate() {
                div {
                    // Keyed by selection too, so moving it remounts and scrolls it into view.
                    key: "{i}-{selected}",
                    class: if i == selected { "ac-item selected" } else { "ac-item" },
                    role: "option",
                    // Keep focus (and the caret) in the textarea.
                    onmousedown: move |e| e.prevent_default(),
                    onclick: move |_| on_pick.call(i),
                    onmounted: move |e| async move {
                        if i == selected {
                            let _ = e.scroll_to(ScrollBehavior::Instant).await;
                        }
                    },
                    span { class: "ac-icon",
                        match item.kind {
                            ItemKind::Table => rsx! {
                                Icon { icon: LdTable }
                            },
                            ItemKind::Column => rsx! {
                                Icon { icon: LdColumns3 }
                            },
                            ItemKind::Keyword => rsx! {
                                span { class: "ac-kw", "K" }
                            },
                        }
                    }
                    span { class: "ac-label", "{item.label}" }
                    span { class: "ac-detail", "{item.detail}" }
                }
            }
        }
    }
}

#[component]
fn Results(
    result: Option<Result<QueryOutput, String>>,
    elapsed: u128,
    running: bool,
    conn: u64,
    database: String,
) -> Element {
    let out = match result {
        None if running => {
            return rsx! {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "Running…"
                }
            }
        }
        None => {
            return rsx! {
                p { class: "empty table-empty", "Run a query to see its results" }
            }
        }
        Some(Err(e)) => {
            return rsx! {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { class: "pre-wrap", "{e}" }
                }
            }
        }
        Some(Ok(out)) => out,
    };
    let statements = if out.statements > 1 { format!(" · {} statements", out.statements) } else { String::new() };
    let summary = if out.columns.is_empty() {
        format!("{} rows affected{statements} · {elapsed} ms", out.affected)
    } else if out.truncated {
        format!("First {QUERY_ROW_LIMIT} rows{statements} · {elapsed} ms")
    } else {
        format!("{} rows{statements} · {elapsed} ms", out.rows.len())
    };

    rsx! {
        div { class: "result-bar muted num", "{summary}" }
        if !out.columns.is_empty() {
            div { class: "grid-wrap",
                table { class: "grid",
                    thead {
                        tr {
                            th { class: "rownum", "#" }
                            for name in out.columns.iter() {
                                th {
                                    div { class: "col-head",
                                        span { class: "col-name", "{name}" }
                                    }
                                }
                            }
                        }
                    }
                    tbody {
                        for (i, row) in out.rows.iter().enumerate() {
                            tr { key: "{i}",
                                td { class: "rownum", "{i + 1}" }
                                for (ci , cell) in row.iter().enumerate() {
                                    if let Some(value) = cell.as_ref().filter(|v| looks_like_json(v)) {
                                        JsonCell {
                                            doc: JsonDoc {
                                                conn,
                                                database: database.clone(),
                                                title: format!(
                                                    "{} · row {}",
                                                    out.columns.get(ci).cloned().unwrap_or_default(),
                                                    i + 1,
                                                ),
                                                text: value.clone(),
                                            },
                                        }
                                    } else if let Some(value) = cell {
                                        td { title: "{value}", "{value}" }
                                    } else {
                                        td { class: "null", "NULL" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
