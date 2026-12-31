//! SQL query tab: an editor with highlighting, autocomplete, formatting, find/replace and
//! line numbers, and a grid for what the query returns.
//!
//! The editor is a transparent `<textarea>` laid over a highlighted `<pre>` of the same
//! text, plus a second `<pre>` underneath for marks (search matches, brackets, the error
//! line). The textarea is owned by the browser (undo, IME, selection keep working); a small
//! script reports its text and caret to Rust and edits it on request.
//!
//! Running: Ctrl+Enter runs the selection, else the statement at the caret; Ctrl+Shift+Enter
//! runs everything. Parameters are asked for, and statements that can lose data are
//! confirmed, before anything is sent.

use std::{
    collections::HashMap,
    ops::Range,
    sync::atomic::Ordering,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use dioxus::{core::Task, prelude::*};
use dioxus_free_icons::{
    icons::ld_icons::{
        LdArrowDown, LdArrowUp, LdCaseSensitive, LdCheck, LdEye, LdSparkles, LdCode, LdListTree, LdTimer, LdUndo2, LdCircleAlert, LdColumns3, LdHistory, LdLoaderCircle, LdPlay,
        LdRefreshCw, LdReplace, LdSave, LdSquare, LdSquareTerminal, LdTable, LdTriangleAlert, LdWandSparkles, LdX,
    },
    Icon,
};
use serde::Deserialize;

use crate::dropdown::{Opt, Select};
use crate::{
    app::AppState,
    db::{Engine, Pool, QueryOutput, QuerySession, Safety, RunError, RunId, QUERY_ROW_LIMIT},
    plan::{Plan, PlanView},
    snippets::SnippetsDialog,
    results::ResultGrid,
    sql::{self, Completion, ItemKind},
    querylog::LogEntry,
    store::HistoryEntry,
    history::HistoryDialog,
};

/// Messages from the editor script.
#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum Msg {
    /// Text and selection (UTF-16 offsets). `edit`: sent for typing, not caret moves.
    State { v: String, s: usize, e: usize, edit: bool },
    /// A key pressed while the suggestion list is open.
    Key { k: String },
    /// Ctrl+Enter: the selection, else the statement at the caret.
    Run,
    /// Ctrl+Shift+Enter
    Runall,
    Format,
    /// Ctrl+Space
    Complete,
    /// Ctrl+F
    Find,
    /// Ctrl+H
    Replace,
    /// Ctrl+G
    Goto,
}

/// Installs the shared helpers once, then wires one editor. `ID` is replaced with the
/// textarea's id.
/// - `nidoranInsert`: replace a range, keeping undo.
/// - `nidoranSelect`: focus, select a range and scroll it into view.
/// - `nidoranReveal`: scroll an offset's line into view without moving focus.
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
window.nidoranReveal ??= (id, at) => {
  const ta = document.getElementById(id);
  if (!ta) return;
  const editor = ta.closest('.sql-editor');
  const line = ta.value.slice(0, at).split('\n').length - 1;
  const lh = parseFloat(getComputedStyle(ta).lineHeight) || 20;
  const y = 10 + line * lh;
  if (y < editor.scrollTop || y + lh > editor.scrollTop + editor.clientHeight) {
    editor.scrollTop = Math.max(0, y - editor.clientHeight / 2);
  }
};
// Select the next `{{placeholder}}` at or after UTF-16 offset `from`; false if none.
window.nidoranNextPlaceholder ??= (id, from) => {
  const ta = document.getElementById(id);
  if (!ta) return false;
  const re = /\{\{[^{}\n]*\}\}/g;
  re.lastIndex = from;
  const m = re.exec(ta.value);
  if (!m) return false;
  ta.focus();
  ta.setSelectionRange(m.index, m.index + m[0].length);
  ta.dispatchEvent(new KeyboardEvent('keyup'));
  return true;
};
window.nidoranSelect ??= (id, from, to) => {
  const ta = document.getElementById(id);
  if (!ta) return;
  ta.focus();
  ta.setSelectionRange(from, to);
  window.nidoranReveal(id, from);
  // Reported like a caret move.
  ta.dispatchEvent(new KeyboardEvent('keyup'));
};
// The divider under the editor: dragging sets the editor's height in JS alone (no render per
// mouse move); Dioxus leaves the inline height alone, and tabs stay mounted, so it lasts.
if (!window.__nidoranQuerySplit) {
  window.__nidoranQuerySplit = true;
  document.addEventListener('mousedown', (e) => {
    const bar = e.button === 0 && e.target.closest && e.target.closest('.query-divider');
    const box = bar && bar.parentElement.querySelector(':scope > .sql-editor');
    if (!box) return;
    e.preventDefault();
    const view = bar.parentElement.getBoundingClientRect();
    const top = box.getBoundingClientRect().top;
    // CSS zoom (text size on phones) scales client coordinates.
    const k = box.getBoundingClientRect().height / (box.offsetHeight || 1) || 1;
    const max = (view.bottom - top) / k - 60;
    document.body.classList.add('query-resizing');
    const move = (m) => { box.style.height = Math.max(90, Math.min(max, (m.clientY - top) / k)) + 'px'; };
    const up = () => {
      document.body.classList.remove('query-resizing');
      document.removeEventListener('mousemove', move);
      document.removeEventListener('mouseup', up);
    };
    document.addEventListener('mousemove', move);
    document.addEventListener('mouseup', up);
  });
  document.addEventListener('dblclick', (e) => {
    const bar = e.target.closest && e.target.closest('.query-divider');
    const box = bar && bar.parentElement.querySelector(':scope > .sql-editor');
    if (box) box.style.height = '';
  });
}
let ta;
while (!(ta = document.getElementById(ID))) await new Promise((r) => setTimeout(r, 20));
const editor = ta.closest('.sql-editor');
const state = (edit) =>
  dioxus.send({ t: 'state', v: ta.value, s: ta.selectionStart, e: ta.selectionEnd, edit });
// Ctrl+/: comment out the selected lines with `-- `, or uncomment them if all are.
const toggleComment = () => {
  const v = ta.value, s = ta.selectionStart, e = ta.selectionEnd;
  const from = v.lastIndexOf('\n', s - 1) + 1;
  let to = v.indexOf('\n', e > s && v[e - 1] === '\n' ? e - 1 : e);
  if (to < 0) to = v.length;
  const lines = v.slice(from, to).split('\n');
  const code = lines.filter((l) => l.trim());
  const commented = code.length > 0 && code.every((l) => /^\s*--/.test(l));
  const out = lines
    .map((l) => (!l.trim() ? l : commented ? l.replace(/^(\s*)-- ?/, '$1') : l.replace(/^(\s*)/, '$1-- ')))
    .join('\n');
  window.nidoranInsert(ID, from, to, out);
  ta.setSelectionRange(from, from + out.length);
  state(false);
};
ta.addEventListener('input', () => state(true));
ta.addEventListener('mouseup', () => state(false));
ta.addEventListener('keyup', () => state(false));
ta.addEventListener('blur', () => dioxus.send({ t: 'key', k: 'Escape' }));
ta.addEventListener('keydown', (e) => {
  const mod = e.ctrlKey || e.metaKey;
  const key = e.key.toLowerCase();
  if (mod && e.key === 'Enter') {
    e.preventDefault();
    state(false);
    dioxus.send({ t: e.shiftKey ? 'runall' : 'run' });
  } else if (mod && e.shiftKey && key === 'f') {
    e.preventDefault();
    dioxus.send({ t: 'format' });
  } else if (mod && !e.shiftKey && (key === 'f' || key === 'h' || key === 'g')) {
    // Not the app-wide Ctrl+F (column search): the editor has its own find.
    e.preventDefault();
    e.stopPropagation();
    state(false);
    dioxus.send({ t: key === 'f' ? 'find' : key === 'h' ? 'replace' : 'goto' });
  } else if (mod && e.key === '/') {
    e.preventDefault();
    toggleComment();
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
    // Jump to the next snippet placeholder, else indent.
    if (e.shiftKey || !window.nidoranNextPlaceholder(ID, ta.selectionEnd)) {
      document.execCommand('insertText', false, '  ');
    }
  }
});
state(false);
"#;

/// Choices for how long a query may run, in seconds (0: no limit).
const TIMEOUTS: [(u64, &str); 5] = [(0, "No time limit"), (30, "30 s limit"), (60, "1 min limit"), (300, "5 min limit"), (900, "15 min limit")];
const DEFAULT_TIMEOUT: u64 = 300;
/// Rows per result set "Fetch more" goes up to.
const MAX_ROWS: usize = 100_000;
/// Search matches marked at most; more are counted but not drawn.
const MAX_MARKS: usize = 2000;

/// A run waiting on the user.
#[derive(Clone, PartialEq)]
enum Pending {
    /// Values for these parameters are needed first.
    Params { sql: String, offset: usize, names: Vec<String> },
    /// These statements can lose data.
    Confirm { sql: String, offset: usize, reasons: Vec<String> },
}

fn editor_id(id: u64) -> String {
    format!("sql-{id}")
}

fn eval(js: String) {
    let _ = document::eval(&js);
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Run `sql` on the tab's `session`, keeping up to `rows` rows per result set and giving up
/// after `limit` seconds (0: never). On timeout the server is asked to stop the query;
/// waiting for the call to wind down then leaves its connection usable.
#[allow(clippy::too_many_arguments)]
async fn run_limited(
    pool: &Pool,
    session: &QuerySession,
    database: &str,
    sql: &str,
    id: &RunId,
    limit: u64,
    rows: usize,
    read_only: bool,
) -> Result<QueryOutput, RunError> {
    use futures_util::future::{select, Either};
    let run = std::pin::pin!(pool.run_session(session, database, sql, id, rows, read_only));
    if limit == 0 {
        return run.await;
    }
    let timer = std::pin::pin!(tokio::time::sleep(Duration::from_secs(limit)));
    match select(run, timer).await {
        Either::Left((out, _)) => out,
        Either::Right(((), run)) => {
            let pid = id.load(Ordering::Relaxed);
            // shortcut: SQLite can't be stopped from outside; the query finishes in the background.
            if pid != 0 && pool.cancel(pid).await.is_ok() {
                let _ = run.await;
            }
            Err(RunError { message: format!("Timed out after {}", duration_label(limit)), line: None })
        }
    }
}

fn duration_label(secs: u64) -> String {
    if secs >= 60 && secs.is_multiple_of(60) { format!("{} min", secs / 60) } else { format!("{secs} s") }
}

/// Split `0..len` at every mark boundary; each piece lists the classes covering it.
fn mark_segments(len: usize, marks: &[(Range<usize>, &'static str)]) -> Vec<(Range<usize>, String)> {
    let mut cuts: Vec<usize> = vec![0, len];
    for (r, _) in marks {
        cuts.push(r.start.min(len));
        cuts.push(r.end.min(len));
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts.windows(2)
        .map(|w| {
            let classes: Vec<&str> =
                marks.iter().filter(|(r, _)| r.start <= w[0] && w[1] <= r.end && r.start < r.end).map(|(_, c)| *c).collect();
            (w[0]..w[1], classes.join(" "))
        })
        .collect()
}

/// Byte range of line `line` (0-based) of `text`, without its newline.
fn line_range(text: &str, line: usize) -> Option<Range<usize>> {
    let start = if line == 0 { 0 } else { text.match_indices('\n').nth(line - 1)?.0 + 1 };
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    Some(start..end)
}

#[component]
pub fn QueryView(id: u64, conn: u64, database: String, initial: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let editor = editor_id(id);
    let mut sql = use_signal(|| initial.clone());
    // Publish the text, so closing the tab remembers it (see `AppState::query_texts`).
    use_effect(move || {
        let text = sql();
        let mut texts = state.query_texts;
        texts.write().insert(id, text);
    });
    // Selection as byte offsets into `sql`.
    let mut selection = use_signal(|| (initial.len(), initial.len()));
    let mut ac_open = use_signal(|| false);
    let mut ac_force = use_signal(|| false);
    let mut ac_index = use_signal(|| 0usize);
    // Set after inserting a suggestion so the edit it causes doesn't reopen the list.
    let mut ac_suppress = use_signal(|| false);

    let result = use_signal(|| None::<Result<QueryOutput, RunError>>);
    // The tab's own connection, so session state and transactions last between runs;
    // whether a transaction is open on it.
    let conn_session = use_signal(QuerySession::default);
    let tx_open = use_signal(|| false);
    // Rows kept per result set, raised by "Fetch more"; the last run (text, offset), to repeat it.
    let row_limit = use_signal(|| QUERY_ROW_LIMIT);
    // The last EXPLAIN's plan, and whether it is shown instead of the results.
    let plan = use_signal(|| None::<Result<Plan, String>>);
    let mut show_plan = use_signal(|| false);
    let mut analyze = use_signal(|| false);
    let last_run = use_signal(|| None::<(String, usize)>);
    // The AI assistant's dialog: Some(None) asks for SQL, Some(Some(ask)) explains.
    let mut ai_open = use_signal(|| None::<Option<crate::ai::Ask>>);
    // Bumped per finished run, so each result gets a fresh grid (sort, filters…).
    let run_seq = use_signal(|| 0u64);
    let elapsed = use_signal(|| 0u64);
    let running = use_signal(|| false);
    let cancelling = use_signal(|| false);
    let task = use_signal(|| None::<Task>);
    let run_id = use_signal(RunId::default);
    let mut timeout_secs = use_signal(|| DEFAULT_TIMEOUT);
    // Editor line (0-based) the last error points at; cleared on the next edit.
    let mut err_line = use_signal(|| None::<usize>);
    let mut pending = use_signal(|| None::<Pending>);
    // "Preview changes": the statement, its offset, and the preview once it's back.
    type PreviewState = (String, usize, Option<Result<crate::preview::WritePreview, String>>);
    let mut write_preview = use_signal(|| None::<PreviewState>);
    // Parameter values, remembered for the next run of this tab.
    let mut param_values = use_signal(HashMap::<String, String>::new);

    // The text as last saved (or as opened), to tell whether there are unsaved edits.
    // A saved query's baseline is what was saved, so a tab reopened with unsaved edits
    // still shows them as unsaved.
    let baseline = use_signal(|| {
        let saved = state.tabs.peek().iter().find(|t| t.id == id).and_then(|t| t.saved);
        let data = state.data.peek();
        saved.and_then(|s| data.queries.iter().find(|q| q.id == s).map(|q| q.sql.clone())).unwrap_or_else(|| initial.clone())
    });
    let mut db = use_signal(|| database.clone());
    let mut editing_title = use_signal(|| None::<String>);
    let mut history_open = use_signal(|| false);
    let mut snippets_open = use_signal(|| false);

    // Find bar: Some(show replace) while open.
    let mut find = use_signal(|| None::<bool>);
    let mut find_text = use_signal(String::new);
    let mut replace_text = use_signal(String::new);
    let mut match_case = use_signal(|| false);
    let mut find_index = use_signal(|| 0usize);
    let mut goto = use_signal(|| None::<String>);
    // Worked out once per change of the text, not on every render (caret moves, the find
    // bar and the completion popup re-render too).
    let tokens = use_memo(move || sql::tokenize(&sql.read()));
    let statements = use_memo(move || sql::statements(&sql.read()));
    // Highlighted HTML, one span per token, and where each token starts in it: one DOM
    // update per change instead of a node per token to diff.
    let highlight = use_memo(move || {
        let text = sql.read();
        let mut html = String::with_capacity(text.len() * 2);
        let mut at = Vec::with_capacity(tokens.read().len() + 1);
        for t in tokens.read().iter() {
            at.push(html.len());
            let escaped = escape_html(&text[t.start..t.end]);
            match t.kind.class() {
                "" => html.push_str(&escaped),
                class => {
                    html.push_str("<span class=\"");
                    html.push_str(class);
                    html.push_str("\">");
                    html.push_str(&escaped);
                    html.push_str("</span>");
                }
            }
        }
        at.push(html.len());
        (html, at)
    });
    // Each statement's range, by the line it starts on, for the gutter's run buttons.
    let starts = use_memo(move || {
        let text = sql.read();
        let mut out = HashMap::new();
        let (mut line, mut scanned) = (0, 0);
        for r in statements.read().iter() {
            line += text[scanned..r.start].matches('\n').count();
            scanned = r.start;
            out.insert(line, r.clone());
        }
        out
    });

    // Hooks below run on every render, so the "no connection" return comes after them.
    let session = state.sessions.read().get(&conn).map(|s| (s.config.engine, s.config.display_name(), s.config.safety));
    let connected = session.is_some();
    let (engine, conn_name, safety) = session.unwrap_or((Engine::Sqlite, String::new(), Safety::default()));
    let pool = move || state.sessions.peek().get(&conn).and_then(|s| s.sql());
    let mut schema = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql());
        match pool {
            Some(pool) => pool.columns(&db()).await.unwrap_or_default(),
            None => Vec::new(),
        }
    });
    let databases = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql());
        match pool {
            Some(pool) => pool.databases().await.unwrap_or_default(),
            None => Vec::new(),
        }
    });

    use_effect(move || state.set_dirty(id, *sql.read() != *baseline.read()));

    let completion: Option<Completion> = if ac_open() {
        let (start, end) = selection();
        let tables = schema.read();
        (start == end)
            .then(|| {
                let snippets = state.data.read().all_snippets();
                sql::complete(&sql.read(), end, tables.as_deref().unwrap_or_default(), engine, ac_force(), &snippets)
            })
            .flatten()
    } else {
        None
    };

    // Replace a byte range of the editor text (undoable).
    let insert = move |from: usize, to: usize, text: String| {
        let current = sql.peek().clone();
        let (from, to) = (sql::byte_to_utf16(&current, from), sql::byte_to_utf16(&current, to));
        eval(format!(
            "window.nidoranInsert({:?}, {from}, {to}, {})",
            editor_id(id),
            serde_json::to_string(&text).unwrap_or_default()
        ));
    };
    // Focus the editor and select a byte range.
    let select = move |from: usize, to: usize| {
        let current = sql.peek().clone();
        let (from, to) = (sql::byte_to_utf16(&current, from), sql::byte_to_utf16(&current, to));
        eval(format!("window.nidoranSelect({:?}, {from}, {to})", editor_id(id)));
    };
    let reveal = move |at: usize| {
        let at = sql::byte_to_utf16(&sql.peek(), at);
        eval(format!("window.nidoranReveal({:?}, {at})", editor_id(id)));
    };
    let goto_line = move |line: usize| {
        let text = sql.peek().clone();
        if let Some(r) = line_range(&text, line) {
            select(r.start, r.start);
        }
    };

    // Send `text` (found at byte `offset` of the editor) to the server, keeping up to
    // `rows` rows per result set.
    let execute_with = move |text: String, offset: usize, rows: usize| {
        let (mut running, mut cancelling, mut result, mut elapsed, mut err_line, mut task, mut run_id, mut run_seq) =
            (running, cancelling, result, elapsed, err_line, task, run_id, run_seq);
        let (mut tx_open, mut row_limit, mut last_run) = (tx_open, row_limit, last_run);
        let Some(pool) = pool() else { return };
        let session = conn_session.peek().clone();
        let mut show_plan = show_plan;
        show_plan.set(false);
        row_limit.set(rows);
        last_run.set(Some((text.clone(), offset)));
        let database = db.peek().clone();
        let cell = RunId::default();
        run_id.set(cell.clone());
        running.set(true);
        cancelling.set(false);
        err_line.set(None);
        let limit = *timeout_secs.peek();
        let line_base = sql.peek().get(..offset).map_or(0, |s| s.matches('\n').count());
        let handle = spawn(async move {
            let started = Instant::now();
            let out = run_limited(&pool, &session, &database, &text, &cell, limit, rows, safety == Safety::ReadOnly).await;
            let millis = started.elapsed().as_millis() as u64;
            tx_open.set(session.in_transaction());
            elapsed.set(millis);
            running.set(false);
            cancelling.set(false);
            task.set(None);
            match &out {
                Err(e) => err_line.set(e.line.map(|l| l + line_base)),
                Ok(_) if sql::changes_schema(&text) => schema.restart(),
                Ok(_) => {}
            }
            let error = out.as_ref().err().map(|e| e.message.clone());
            let (rows, affected) = match &out {
                Ok(o) => ((!o.columns.is_empty()).then_some(o.rows.len()), Some(o.affected)),
                Err(_) => (None, None),
            };
            let source = "Editor".into();
            let entry = LogEntry { database: database.clone(), source, sql: text.clone(), millis, rows, affected, error: error.clone(), ..Default::default() };
            state.log_query(conn, entry);
            state.update(|d| d.push_history(HistoryEntry { conn, database, sql: text, at: now(), millis, error, starred: false }));
            *run_seq.write() += 1;
            result.set(Some(out));
        });
        task.set(Some(handle));
    };
    let execute = move |text: String, offset: usize| execute_with(text, offset, QUERY_ROW_LIMIT);
    // Show the plan of the selection, else of the statement at the caret. With `analyze`
    // (Postgres) the statement also runs, so only read-only ones are allowed.
    let explain = move |analyze: bool| {
        let (mut plan, mut show_plan, mut running, mut task, mut run_id, mut tx_open) =
            (plan, show_plan, running, task, run_id, tx_open);
        if running() {
            return;
        }
        let text = sql.peek().clone();
        let (start, end) = *selection.peek();
        let chosen = if start < end {
            text[start..end].to_string()
        } else {
            match sql::statement_at(&text, end) {
                Some(r) => text[r].to_string(),
                None => return,
            }
        };
        if analyze && !sql::read_only(&chosen) {
            plan.set(Some(Err("EXPLAIN ANALYZE runs the statement, so it is only offered for read-only queries.".into())));
            show_plan.set(true);
            return;
        }
        let Some(pool) = pool() else { return };
        let session = conn_session.peek().clone();
        let database = db.peek().clone();
        let cell = RunId::default();
        run_id.set(cell.clone());
        running.set(true);
        let limit = *timeout_secs.peek();
        let statement = crate::plan::explain_sql(engine, &chosen, analyze);
        let tables = schema.peek().clone().unwrap_or_default();
        let handle = spawn(async move {
            let out = run_limited(&pool, &session, &database, &statement, &cell, limit, QUERY_ROW_LIMIT, safety == Safety::ReadOnly).await;
            tx_open.set(session.in_transaction());
            let mut parsed = out.map_err(|e| e.message).and_then(|o| crate::plan::parse(engine, &o));
            if let Ok(p) = &mut parsed {
                // Indexes for the full scans, minus those an existing index already leads with.
                for s in crate::plan::suggest(engine, p, &chosen, &database, &tables) {
                    let covered = pool.structure(&s.table).await.is_ok_and(|st| {
                        let first = s.columns.first();
                        st.primary_key.first() == first || st.indexes.iter().chain(&st.uniques).any(|ix| ix.columns.first() == first)
                    });
                    if !covered {
                        p.suggestions.push(s);
                    }
                }
            }
            running.set(false);
            task.set(None);
            plan.set(Some(parsed));
            show_plan.set(true);
        });
        task.set(Some(handle));
    };
    // Repeat the last run keeping ten times as many rows.
    let fetch_more = move || {
        let Some((text, offset)) = last_run.peek().clone() else { return };
        if !running() {
            execute_with(text, offset, row_limit.peek().saturating_mul(10).min(MAX_ROWS));
        }
    };
    // End the open transaction (COMMIT or ROLLBACK) on the tab's connection.
    let finish_tx = move |statement: &'static str| {
        if !running() {
            execute(statement.to_string(), 0);
        }
    };
    // Ask before statements that can lose data (on a production connection: that can
    // change anything). A read-only connection refuses changes outright.
    let check = move |text: String, offset: usize| {
        let mut reasons = sql::risky(&text);
        match safety {
            Safety::ReadOnly if !sql::writes(&text).is_empty() => {
                let mut result = result;
                let list = sql::writes(&text).join("\n");
                result.set(Some(Err(RunError {
                    message: format!("This is a read-only connection; these statements change data:\n{list}"),
                    line: None,
                })));
                return;
            }
            Safety::Confirm => {
                for w in sql::writes(&text) {
                    if !reasons.iter().any(|r| r.starts_with(&w)) {
                        reasons.push(w);
                    }
                }
            }
            _ => {}
        }
        if reasons.is_empty() {
            execute(text, offset);
        } else {
            let mut pending = pending;
            pending.set(Some(Pending::Confirm { sql: text, offset, reasons }));
        }
    };
    // Pick what to run: the selection, the statement at the caret, or (`all`) everything.
    // Run `text`, found at byte `offset` of the editor: ask for parameters, then confirm.
    let run_text = move |text: String, offset: usize| {
        if running() || text.trim().is_empty() {
            return;
        }
        let names = sql::params(&text, engine);
        if names.is_empty() {
            check(text, offset);
        } else {
            let mut pending = pending;
            pending.set(Some(Pending::Params { sql: text, offset, names }));
        }
    };
    // Pick what to run: the selection, the statement at the caret, or (`all`) everything.
    let run = move |all: bool| {
        if running() {
            return;
        }
        let text = sql.peek().clone();
        let (start, end) = *selection.peek();
        let (chosen, offset) = if start < end {
            (text[start..end].to_string(), start)
        } else if all {
            (text.clone(), 0)
        } else {
            match sql::statement_at(&text, end) {
                Some(r) => (text[r.clone()].to_string(), r.start),
                None => return,
            }
        };
        run_text(chosen, offset);
    };
    // Run an UPDATE / DELETE in a transaction that is rolled back, and show what it would do.
    let start_preview = move |text: String, offset: usize| {
        let mut write_preview = write_preview;
        if !sql::params(&text, engine).is_empty() {
            write_preview.set(Some((text, offset, Some(Err("Statements with parameters can't be previewed".into())))));
            return;
        }
        let Some(pool) = pool() else { return };
        write_preview.set(Some((text.clone(), offset, None)));
        let database = db.peek().clone();
        spawn(async move {
            let out = crate::preview::preview(&pool, &database, &text).await;
            // Only if this preview is still the one showing.
            let current = write_preview.peek().as_ref().is_some_and(|(t, o, p)| *t == text && *o == offset && p.is_none());
            if current {
                write_preview.set(Some((text, offset, Some(out))));
            }
        });
    };
    let cancel = move || {
        let mut cancelling = cancelling;
        let Some(pool) = pool() else { return };
        let pid = run_id.peek().load(Ordering::Relaxed);
        let stop_waiting = move |message: String| {
            let (mut running, mut cancelling, mut task, mut result) = (running, cancelling, task, result);
            if let Some(t) = task.write().take() {
                t.cancel();
            }
            running.set(false);
            cancelling.set(false);
            result.set(Some(Err(RunError { message, line: None })));
            // The abandoned run leaves the connection unusable; the next run opens a new one.
            let mut tx_open = tx_open;
            tx_open.set(false);
        };
        if engine != Engine::Sqlite && pid != 0 {
            // The run then ends with the server's "cancelled" error.
            cancelling.set(true);
            spawn(async move {
                if let Err(e) = pool.cancel(pid).await {
                    stop_waiting(format!("Couldn't cancel on the server ({e}); stopped waiting for it"));
                }
            });
        } else {
            stop_waiting("Cancelled. SQLite may still finish the query in the background.".into());
        }
    };

    let title = state.tabs.read().iter().find(|t| t.id == id).map(|t| t.table.display.clone()).unwrap_or_default();
    let save = move || {
        let mut baseline = baseline;
        let text = sql.peek().clone();
        let mut tabs = state.tabs;
        let (saved, name) = tabs.peek().iter().find(|t| t.id == id).map(|t| (t.saved, t.table.display.clone())).unwrap_or_default();
        let mut new_id = 0;
        state.update(|d| new_id = d.save_query(saved, conn, &db.peek(), &name, &text));
        if let Some(t) = tabs.write().iter_mut().find(|t| t.id == id) {
            t.saved = Some(new_id);
        }
        baseline.set(text);
    };

    // Ctrl+S (sent by the app-wide shortcut script) saves the active query tab.
    let mut seen = use_signal(|| *state.save_request.peek());
    use_effect(move || {
        let n = (state.save_request)();
        if n != *seen.peek() {
            seen.set(n);
            if *state.active_tab.peek() == Some(id) && !*state.form_open.peek() {
                save();
            }
        }
    });

    let suggestions = move || {
        let (_, cursor) = *selection.peek();
        let tables = schema.peek();
        let snippets = state.data.peek().all_snippets();
        sql::complete(&sql.peek(), cursor, tables.as_deref().unwrap_or_default(), engine, *ac_force.peek(), &snippets)
    };
    // Accept suggestion `index` of the list computed from the current text.
    let accept = move |index: usize| {
        let (mut ac_suppress, mut ac_open, mut ac_force) = (ac_suppress, ac_open, ac_force);
        let cursor = selection.peek().1;
        let found = suggestions();
        if let Some(item) = found.as_ref().and_then(|c| c.items.get(index)) {
            ac_suppress.set(true);
            let start = found.as_ref().map_or(cursor, |c| c.start);
            insert(start, cursor, item.insert.clone());
            // A snippet: select its first placeholder.
            if item.kind == ItemKind::Snippet && item.insert.contains("{{") {
                let at = sql::byte_to_utf16(&sql.peek(), start);
                eval(format!("window.nidoranNextPlaceholder({:?}, {at})", editor_id(id)));
            }
        }
        ac_open.set(false);
        ac_force.set(false);
    };
    let format_all = move || {
        let current = sql.peek().clone();
        let formatted = sql::format(&current, engine);
        if formatted != current {
            insert(0, current.len(), formatted);
        }
    };
    // Open the find bar with the selection (if one line) as the search text.
    let open_find = move |replace: bool| {
        let (mut find, mut find_text, mut goto) = (find, find_text, goto);
        let (s, e) = *selection.peek();
        let picked = sql.peek().get(s..e).filter(|t| !t.is_empty() && !t.contains('\n')).map(String::from);
        if let Some(t) = picked {
            find_text.set(t);
        }
        goto.set(None);
        find.set(Some(replace));
        eval(format!("setTimeout(() => {{ const f = document.getElementById('find-{id}'); f?.focus(); f?.select(); }}, 30)"));
    };

    use_future(move || async move {
        let script = EDITOR_JS.replace("ID", &format!("{:?}", editor_id(id)));
        let mut channel = document::eval(&script);
        while let Ok(msg) = channel.recv::<Msg>().await {
            match msg {
                Msg::State { v, s, e, edit } => {
                    let range = (sql::utf16_to_byte(&v, s), sql::utf16_to_byte(&v, e));
                    let changed = *sql.peek() != v;
                    if !changed && *selection.peek() == range {
                        continue;
                    }
                    if changed {
                        sql.set(v);
                        err_line.set(None);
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
                Msg::Run => run(false),
                Msg::Runall => run(true),
                Msg::Format => format_all(),
                Msg::Complete => {
                    ac_force.set(true);
                    ac_open.set(true);
                    ac_index.set(0);
                }
                Msg::Find => open_find(false),
                Msg::Replace => open_find(true),
                Msg::Goto => {
                    find.set(None);
                    goto.set(Some(String::new()));
                    eval(format!("setTimeout(() => document.getElementById('goto-{id}')?.focus(), 30)"));
                }
            }
        }
    });

    let item_count = completion.as_ref().map_or(0, |c| c.items.len());
    let selected = if item_count == 0 { 0 } else { ac_index().min(item_count - 1) };
    let text = sql.read().clone();
    let tokens = tokens.read();
    // The suggestion list hangs off the start of the word being completed.
    let split = completion.as_ref().map_or(tokens.len(), |c| tokens.partition_point(|t| t.start < c.start));
    let (sel_start, sel_end) = selection();
    let has_selection = sel_start < sel_end;
    let statement_count = statements.read().len();

    // Search matches, and which one is current.
    let found: Vec<Range<usize>> =
        if find().is_some() { sql::find_all(&text, &find_text.read(), match_case()) } else { Vec::new() };
    let current = if found.is_empty() { None } else { Some(find_index().min(found.len() - 1)) };
    let step = move |forward: bool| {
        let mut find_index = find_index;
        let found = sql::find_all(&sql.peek(), &find_text.peek(), *match_case.peek());
        if found.is_empty() {
            return;
        }
        let i = (*find_index.peek()).min(found.len() - 1);
        let next = if forward { (i + 1) % found.len() } else { (i + found.len() - 1) % found.len() };
        find_index.set(next);
        reveal(found[next].start);
    };
    let close_find = move || {
        let mut find = find;
        let found = sql::find_all(&sql.peek(), &find_text.peek(), *match_case.peek());
        find.set(None);
        match found.get(*find_index.peek()) {
            Some(m) => select(m.start, m.end),
            None => eval(format!("document.getElementById({:?})?.focus()", editor_id(id))),
        }
    };

    // Marks drawn under the text.
    let mut marks: Vec<(Range<usize>, &'static str)> = Vec::new();
    if !has_selection && statement_count > 1 {
        let all = statements.read();
        if let Some(r) = all.iter().rev().find(|r| r.start <= sel_end).or(all.first()) {
            marks.push((r.clone(), "mk-stmt"));
        }
    }
    for (i, m) in found.iter().enumerate().take(MAX_MARKS) {
        marks.push((m.clone(), if Some(i) == current { "mk-find cur" } else { "mk-find" }));
    }
    if !has_selection {
        if let Some((a, b)) = sql::bracket_pair(&text, &tokens, sel_end) {
            marks.push((a..a + 1, "mk-bracket"));
            marks.push((b..b + 1, "mk-bracket"));
        }
    }
    if let Some(r) = err_line().and_then(|l| line_range(&text, l)) {
        marks.push((r.start..r.end.max(r.start), "mk-err"));
    }
    let segments = mark_segments(text.len(), &marks);
    let line_count = text.matches('\n').count() + 1;
    let starts = starts.read();

    // The statement Run would run, if it can be previewed (not on read-only connections,
    // which refuse writes anyway).
    let preview_pick: Option<(String, usize)> = if running() || safety == Safety::ReadOnly {
        None
    } else if has_selection {
        Some((text[sel_start..sel_end].to_string(), sel_start))
    } else {
        sql::statement_at(&text, sel_end).map(|r| (text[r.clone()].to_string(), r.start))
    }
    .filter(|(t, _)| crate::preview::target(t, engine, &db.read()).is_ok());
    let ai_on = state.data.read().prefs.ai;
    let run_label = if has_selection {
        "Run selection"
    } else if statement_count > 1 {
        "Run statement"
    } else {
        "Run"
    };

    if !connected {
        return rsx! {};
    }
    rsx! {
        div { class: "table-view query-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdSquareTerminal }
                }
                div { class: "table-title",
                    if let Some(name) = editing_title() {
                        input {
                            class: "title-edit",
                            value: "{name}",
                            onmounted: move |e| async move {
                                let _ = e.set_focus(true).await;
                            },
                            oninput: move |e| editing_title.set(Some(e.value())),
                            onkeydown: move |e| match e.key() {
                                Key::Enter => {
                                    if let Some(name) = editing_title() {
                                        state.rename_tab(id, &name);
                                    }
                                    editing_title.set(None);
                                }
                                Key::Escape => editing_title.set(None),
                                _ => {}
                            },
                            onblur: move |_| {
                                if let Some(name) = editing_title() {
                                    state.rename_tab(id, &name);
                                }
                                editing_title.set(None);
                            },
                        }
                    } else {
                        h2 {
                            class: "renamable",
                            title: "Click to rename",
                            onclick: {
                                let title = title.clone();
                                move |_| editing_title.set(Some(title.clone()))
                            },
                            "{title}"
                        }
                    }
                    span { class: "muted", "{conn_name} /" }
                    Select {
                        class: "db-picker",
                        title: String::from(
                            if tx_open() {
                                "Commit or roll back the open transaction first"
                            } else {
                                "Database the query runs in"
                            },
                        ),
                        disabled: tx_open(),
                        value: db(),
                        // The current database first, in case the list is still loading.
                        options: std::iter::once(db())
                            .chain(databases.read().iter().flatten().filter(|n| **n != db()).cloned())
                            .map(Opt::plain)
                            .collect::<Vec<_>>(),
                        onchange: move |value: String| {
                            db.set(value.clone());
                            let mut tabs = state.tabs;
                            let mut tabs = tabs.write();
                            if let Some(t) = tabs.iter_mut().find(|t| t.id == id) {
                                t.table.database = value;
                            }
                        },
                    }
                    button {
                        class: "icon-btn",
                        title: "Reload tables and columns for autocomplete",
                        onclick: move |_| schema.restart(),
                        Icon { icon: LdRefreshCw }
                    }
                }
                span { class: "spacer" }
                if tx_open() {
                    span {
                        class: "tx-badge",
                        title: "A transaction is open on this tab's connection. Its changes are visible only here until committed; closing the tab rolls it back.",
                        span { class: "tx-dot" }
                        "Transaction open"
                    }
                    button {
                        class: "btn btn-primary",
                        title: "COMMIT",
                        disabled: running(),
                        onclick: move |_| finish_tx("COMMIT"),
                        Icon { icon: LdCheck }
                        "Commit"
                    }
                    button {
                        class: "btn btn-danger",
                        title: "ROLLBACK",
                        disabled: running(),
                        onclick: move |_| finish_tx("ROLLBACK"),
                        Icon { icon: LdUndo2 }
                        "Rollback"
                    }
                }
                Select {
                    class: "timeout-picker",
                    title: "Stop a query that runs longer than this",
                    value: timeout_secs().to_string(),
                    options: TIMEOUTS.iter().map(|(secs, label)| Opt::new(secs, label)).collect::<Vec<_>>(),
                    onchange: move |v: String| timeout_secs.set(v.parse().unwrap_or(DEFAULT_TIMEOUT)),
                }
                div { class: "guide",
                    button {
                        class: if history_open() { "btn on" } else { "btn" },
                        title: "Queries run on this connection",
                        onclick: move |_| history_open.toggle(),
                        Icon { icon: LdHistory }
                        "History"
                    }
                    if history_open() {
                        HistoryDialog {
                            conn: Some(conn),
                            on_pick: move |h: HistoryEntry| {
                                history_open.set(false);
                                insert(0, sql.peek().len(), h.sql);
                            },
                            on_close: move |_| history_open.set(false),
                        }
                    }
                }
                button {
                    class: "btn",
                    title: "SQL snippets: type a name in the editor to insert one",
                    onclick: move |_| snippets_open.set(true),
                    Icon { icon: LdCode }
                    "Snippets"
                }
                button {
                    class: "btn",
                    title: "Format (Ctrl+Shift+F)",
                    onclick: move |_| format_all(),
                    Icon { icon: LdWandSparkles }
                    "Format"
                }
                button {
                    class: "btn",
                    title: "Save this query (Ctrl+S)",
                    disabled: text == *baseline.read()
                        && state.tabs.read().iter().any(|t| t.id == id && t.saved.is_some()),
                    onclick: move |_| save(),
                    Icon { icon: LdSave }
                    "Save"
                }
                if running() {
                    button {
                        class: "btn btn-danger",
                        title: "Stop the running query",
                        disabled: cancelling(),
                        onclick: move |_| cancel(),
                        if cancelling() {
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            "Cancelling…"
                        } else {
                            Icon { icon: LdSquare }
                            "Cancel"
                        }
                    }
                } else {
                    if statement_count > 1 && !has_selection {
                        button {
                            class: "btn",
                            title: "Run every statement (Ctrl+Shift+Enter)",
                            onclick: move |_| run(true),
                            Icon { icon: LdPlay }
                            "Run all"
                        }
                    }
                    span { class: "split-btn",
                        button {
                            class: "btn",
                            title: if analyze() { "Run the statement and show its plan with real timings (EXPLAIN ANALYZE)" } else { "Show how the database will run the statement (EXPLAIN)" },
                            onclick: move |_| explain(analyze()),
                            Icon { icon: LdListTree }
                            if analyze() {
                                "Explain analyze"
                            } else {
                                "Explain"
                            }
                        }
                        if engine == Engine::Postgres {
                            button {
                                class: if analyze() { "btn split-toggle on" } else { "btn split-toggle" },
                                title: "Toggle ANALYZE: run the statement to measure real times",
                                onclick: move |_| analyze.toggle(),
                                Icon { icon: LdTimer }
                            }
                        }
                    }
                    if let Some((text, offset)) = preview_pick.clone() {
                        button {
                            class: "btn",
                            title: "Run this UPDATE / DELETE in a transaction that is rolled back, and show the rows it would change",
                            onclick: move |_| start_preview(text.clone(), offset),
                            Icon { icon: LdEye }
                            "Preview"
                        }
                    }
                    if ai_on {
                        button {
                            class: "btn",
                            title: "Ask Claude to write SQL for what you describe",
                            onclick: move |_| ai_open.set(Some(None)),
                            Icon { icon: LdSparkles }
                            "Ask"
                        }
                        if let (Some(Err(e)), Some((text, _))) = (
                            result.read().as_ref(),
                            last_run.read().as_ref(),
                        )
                        {
                            {
                                let ask = crate::ai::Ask::Error {
                                    sql: text.clone(),
                                    error: e.message.clone(),
                                };
                                rsx! {
                                    button {
                                        class: "btn",
                                        title: "Ask Claude why the last run failed",
                                        onclick: move |_| ai_open.set(Some(Some(ask.clone()))),
                                        Icon { icon: LdSparkles }
                                        "Explain error"
                                    }
                                }
                            }
                        }
                        if let (true, Some(Ok(p))) = (show_plan(), plan.read().as_ref()) {
                            {
                                let statement = if has_selection {
                                    text[sel_start..sel_end].to_string()
                                } else {
                                    sql::statement_at(&text, sel_end)
                                        .map(|r| text[r].to_string())
                                        .unwrap_or_default()
                                };
                                let ask = crate::ai::Ask::Plan {
                                    sql: statement,
                                    plan: crate::ai::plan_text(p),
                                };
                                rsx! {
                                    button {
                                        class: "btn",
                                        title: "Ask Claude what the plan says and how to speed the query up",
                                        onclick: move |_| ai_open.set(Some(Some(ask.clone()))),
                                        Icon { icon: LdSparkles }
                                        "Explain plan"
                                    }
                                }
                            }
                        }
                    }
                    button {
                        class: "btn btn-primary",
                        title: "Run the selection, else the statement at the caret (Ctrl+Enter)",
                        onclick: move |_| run(false),
                        Icon { icon: LdPlay }
                        "{run_label}"
                    }
                }
            }
            if let Some(replace) = find() {
                div { class: "find-bar",
                    input {
                        id: "find-{id}",
                        class: "find-input",
                        placeholder: "Find",
                        spellcheck: false,
                        value: "{find_text}",
                        oninput: move |e| {
                            let value = e.value();
                            // Jump to the first match at or after the caret.
                            let all = sql::find_all(&sql.peek(), &value, *match_case.peek());
                            let caret = selection.peek().0;
                            let first = all.iter().position(|m| m.start >= caret).unwrap_or(0);
                            find_index.set(first);
                            if let Some(m) = all.get(first) {
                                reveal(m.start);
                            }
                            find_text.set(value);
                        },
                        onkeydown: move |e| match e.key() {
                            Key::Enter => step(!e.modifiers().shift()),
                            Key::Escape => close_find(),
                            _ => {}
                        },
                    }
                    span { class: "muted num find-count",
                        match current {
                            Some(i) => format!("{} of {}", i + 1, found.len()),
                            None if find_text.read().is_empty() => String::new(),
                            None => "No matches".into(),
                        }
                    }
                    button {
                        class: if match_case() { "icon-btn on" } else { "icon-btn" },
                        title: "Match case",
                        onclick: move |_| match_case.toggle(),
                        Icon { icon: LdCaseSensitive }
                    }
                    button {
                        class: "icon-btn",
                        title: "Previous (Shift+Enter)",
                        onclick: move |_| step(false),
                        Icon { icon: LdArrowUp }
                    }
                    button {
                        class: "icon-btn",
                        title: "Next (Enter)",
                        onclick: move |_| step(true),
                        Icon { icon: LdArrowDown }
                    }
                    button {
                        class: if replace { "icon-btn on" } else { "icon-btn" },
                        title: "Replace (Ctrl+H)",
                        onclick: move |_| find.set(Some(!replace)),
                        Icon { icon: LdReplace }
                    }
                    if replace {
                        input {
                            class: "find-input",
                            placeholder: "Replace with",
                            spellcheck: false,
                            value: "{replace_text}",
                            oninput: move |e| replace_text.set(e.value()),
                            onkeydown: move |e| {
                                if e.key() == Key::Escape {
                                    close_find();
                                }
                            },
                        }
                        button {
                            class: "btn btn-small",
                            disabled: current.is_none(),
                            onclick: move |_| {
                                let found = sql::find_all(&sql.peek(), &find_text.peek(), *match_case.peek());
                                if let Some(m) = found.get(*find_index.peek()) {
                                    insert(m.start, m.end, replace_text.peek().clone());
                                    eval(
                                        format!(
                                            "setTimeout(() => document.getElementById('find-{id}')?.focus(), 0)",
                                        ),
                                    );
                                }
                            },
                            "Replace"
                        }
                        button {
                            class: "btn btn-small",
                            disabled: current.is_none(),
                            onclick: move |_| {
                                let text = sql.peek().clone();
                                let found = sql::find_all(&text, &find_text.peek(), *match_case.peek());
                                let with = replace_text.peek().clone();
                                let mut out = String::with_capacity(text.len());
                                let mut last = 0;
                                for m in &found {
                                    out.push_str(&text[last..m.start]);
                                    out.push_str(&with);
                                    last = m.end;
                                }
                                out.push_str(&text[last..]);
                                insert(0, text.len(), out);
                            },
                            "Replace all"
                        }
                    }
                    span { class: "spacer" }
                    button {
                        class: "icon-btn",
                        title: "Close (Esc)",
                        onclick: move |_| close_find(),
                        Icon { icon: LdX }
                    }
                }
            }
            if let Some(line) = goto() {
                div { class: "find-bar",
                    span { class: "muted", "Go to line" }
                    input {
                        id: "goto-{id}",
                        class: "find-input goto-input",
                        r#type: "number",
                        min: "1",
                        max: "{line_count}",
                        value: "{line}",
                        oninput: move |e| goto.set(Some(e.value())),
                        onkeydown: move |e| match e.key() {
                            Key::Enter => {
                                let n = goto().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1);
                                goto.set(None);
                                goto_line(n.clamp(1, line_count) - 1);
                            }
                            Key::Escape => {
                                goto.set(None);
                                eval(format!("document.getElementById({:?})?.focus()", editor_id(id)));
                            }
                            _ => {}
                        },
                    }
                    span { class: "muted", "of {line_count}" }
                    span { class: "spacer" }
                    button {
                        class: "icon-btn",
                        title: "Close (Esc)",
                        onclick: move |_| goto.set(None),
                        Icon { icon: LdX }
                    }
                }
            }
            div { class: "sql-editor",
                div { class: "sql-stack",
                    div { class: "sql-gutter",
                        for n in 0..line_count {
                            div {
                                key: "{n}",
                                class: if err_line() == Some(n) { "gl err" } else { "gl" },
                                if let Some(r) = starts.get(&n).cloned() {
                                    button {
                                        class: "gl-run",
                                        title: "Run this statement",
                                        disabled: running(),
                                        // Keep the caret where it is.
                                        onmousedown: move |e| e.prevent_default(),
                                        onclick: move |_| {
                                            let text = sql.peek().get(r.clone()).map(String::from);
                                            if let Some(text) = text {
                                                run_text(text, r.start);
                                            }
                                        },
                                        Icon { icon: LdPlay }
                                    }
                                }
                                span { aria_hidden: "true", "{n + 1}" }
                            }
                        }
                    }
                    pre { class: "sql-marks", aria_hidden: "true",
                        for (r, class) in segments {
                            if class.is_empty() {
                                "{&text[r.start..r.end]}"
                            } else {
                                span { class, "{&text[r.start..r.end]}" }
                            }
                        }
                        "\n "
                    }
                    pre { class: "sql-highlight", aria_hidden: "true",
                        span { dangerous_inner_html: "{&highlight.read().0[..highlight.read().1[split]]}" }
                        if completion.is_some() {
                            span { class: "ac-anchor",
                                Popup {
                                    completion: completion.clone(),
                                    selected,
                                    on_pick: accept,
                                }
                            }
                        }
                        span { dangerous_inner_html: "{&highlight.read().0[highlight.read().1[split]..]}" }
                        // Keeps a trailing empty line as tall as the textarea's.
                        "\n "
                    }
                    textarea {
                        id: "{editor}",
                        class: "sql-input",
                        spellcheck: false,
                        autocomplete: "off",
                        autocapitalize: "off",
                        wrap: "off",
                        placeholder: "SELECT * FROM …   (Ctrl+Enter runs the statement at the caret)",
                        // Set once; the browser owns the text from here on.
                        initial_value: "{initial}",
                    }
                }
            }
            // Drag to resize the editor against the results (`EDITOR_JS`), double-click to reset.
            div {
                class: "pane-divider query-divider",
                role: "separator",
                aria_orientation: "horizontal",
                title: "Drag to resize, double-click to reset",
            }
            // Phones: the main actions as large buttons under the editor (the head scrolls).
            div { class: "query-touchbar",
                if running() {
                    button {
                        class: "btn btn-danger",
                        disabled: cancelling(),
                        onclick: move |_| cancel(),
                        Icon { icon: LdSquare }
                        "Cancel"
                    }
                } else {
                    button {
                        class: "btn btn-primary",
                        onclick: move |_| run(false),
                        Icon { icon: LdPlay }
                        "{run_label}"
                    }
                    if statement_count > 1 && !has_selection {
                        button { class: "btn", onclick: move |_| run(true),
                            Icon { icon: LdPlay }
                            "All"
                        }
                    }
                }
                button { class: "btn", onclick: move |_| explain(false),
                    Icon { icon: LdListTree }
                    "Explain"
                }
                button { class: "btn", onclick: move |_| format_all(),
                    Icon { icon: LdWandSparkles }
                    "Format"
                }
                button { class: "btn", onclick: move |_| snippets_open.set(true),
                    Icon { icon: LdCode }
                    "Snippets"
                }
            }
            if snippets_open() {
                SnippetsDialog { on_close: move |_| snippets_open.set(false) }
            }
            if show_plan() {
                div { class: "result-bar muted plan-bar-head",
                    span { class: "section-label", "Query plan" }
                    span { class: "spacer" }
                    button { class: "btn", onclick: move |_| show_plan.set(false), "Back to results" }
                }
                match plan() {
                    Some(Ok(p)) => rsx! {
                        PlanView {
                            plan: p,
                            on_use: move |index_sql: String| {
                                show_plan.set(false);
                                let end = sql.peek().len();
                                let sep = if sql.peek().trim().is_empty() { "" } else { "\n\n" };
                                insert(end, end, format!("{sep}{index_sql}"));
                            },
                        }
                    },
                    Some(Err(e)) => rsx! {
                        div { class: "alert err table-note",
                            Icon { icon: LdCircleAlert }
                            span { class: "pre-wrap", "{e}" }
                        }
                    },
                    None => rsx! {},
                }
            } else {
                Results {
                    // The signal, not a copy: cloning and comparing up to 100k rows on every
                    // keystroke in the editor made typing lag.
                    result,
                    seq: run_seq(),
                    elapsed: elapsed(),
                    running: running(),
                    err_line: err_line(),
                    on_goto: goto_line,
                    on_more: move |_| fetch_more(),
                    can_fetch_more: row_limit() < MAX_ROWS
                        && last_run
                            .read()
                            .as_ref()
                            .is_some_and(|(t, _)| sql::risky(t).is_empty() && sql::read_only(t)),
                    conn,
                    database: db(),
                }
            }
            match pending() {
                Some(Pending::Params { sql: text, offset, names }) => rsx! {
                    div { class: "modal-backdrop", onclick: move |_| pending.set(None) }
                    div {
                        class: "modal params",
                        role: "dialog",
                        aria_label: "Query parameters",
                        onkeydown: move |e| {
                            if e.key() == Key::Escape {
                                pending.set(None);
                            }
                        },
                        div { class: "guide-head",
                            span { class: "modal-title", "Parameters" }
                        }
                        p { class: "hint modal-hint",
                            "Numbers and NULL are used as typed; anything else is sent as quoted text."
                        }
                        for (i, name) in names.iter().cloned().enumerate() {
                            label { key: "{name}", class: "field param-field",
                                span { class: "field-label", "{name}" }
                                input {
                                    value: param_values.read().get(&name).cloned().unwrap_or_default(),
                                    spellcheck: false,
                                    onmounted: move |e| async move {
                                        if i == 0 {
                                            let _ = e.set_focus(true).await;
                                        }
                                    },
                                    oninput: {
                                        let name = name.clone();
                                        move |e: FormEvent| {
                                            param_values.write().insert(name.clone(), e.value());
                                        }
                                    },
                                    onkeydown: {
                                        let text = text.clone();
                                        move |e: KeyboardEvent| {
                                            if e.key() == Key::Enter {
                                                pending.set(None);
                                                check(sql::bind_params(&text, engine, &param_values.peek()), offset);
                                            }
                                        }
                                    },
                                }
                            }
                        }
                        div { class: "actions",
                            button { class: "btn", onclick: move |_| pending.set(None), "Cancel" }
                            button {
                                class: "btn btn-primary",
                                onclick: move |_| {
                                    pending.set(None);
                                    check(sql::bind_params(&text, engine, &param_values.peek()), offset);
                                },
                                Icon { icon: LdPlay }
                                "Run"
                            }
                        }
                    }
                },
                Some(Pending::Confirm { sql: text, offset, reasons }) => rsx! {
                    div { class: "modal-backdrop", onclick: move |_| pending.set(None) }
                    div {
                        class: "modal confirm",
                        role: "alertdialog",
                        aria_label: "Confirm run",
                        tabindex: -1,
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        onkeydown: move |e| {
                            if e.key() == Key::Escape {
                                pending.set(None);
                            }
                        },
                        div { class: "guide-head",
                            span { class: "modal-title warn-title",
                                Icon { icon: LdTriangleAlert }
                                if safety == Safety::Confirm {
                                    "Production connection: this changes data"
                                } else {
                                    "This can delete data"
                                }
                            }
                        }
                        ul { class: "risk-list",
                            for r in reasons {
                                li {
                                    code { "{r}" }
                                }
                            }
                        }
                        div { class: "actions",
                            button { class: "btn", onclick: move |_| pending.set(None), "Cancel" }
                            if crate::preview::target(&text, engine, &db.read()).is_ok() {
                                button {
                                    class: "btn",
                                    title: "Run it in a transaction that is rolled back, and show the rows it would change",
                                    onclick: {
                                        let text = text.clone();
                                        move |_| {
                                            pending.set(None);
                                            start_preview(text.clone(), offset);
                                        }
                                    },
                                    Icon { icon: LdEye }
                                    "Preview changes"
                                }
                            }
                            button {
                                class: "btn btn-danger-solid",
                                onclick: move |_| {
                                    pending.set(None);
                                    execute(text.clone(), offset);
                                },
                                "Run anyway"
                            }
                        }
                    }
                },
                None => rsx! {},
            }
            if let Some(ask) = ai_open() {
                crate::ai::AiDialog {
                    conn,
                    db: db(),
                    ask,
                    on_insert: move |new_sql: String| {
                        let end = sql.peek().len();
                        let sep = if sql.peek().trim().is_empty() { "" } else { "\n\n" };
                        insert(end, end, format!("{sep}{}", new_sql.trim()));
                    },
                    on_close: move |_| ai_open.set(None),
                }
            }
            if let Some((text, offset, state)) = write_preview() {
                crate::preview::PreviewDialog {
                    preview: state,
                    // Seeing the rows is the confirmation: it runs as previewed.
                    on_run: move |_| {
                        write_preview.set(None);
                        execute(text.clone(), offset);
                    },
                    on_close: move |_| write_preview.set(None),
                }
            }
        }
    }
}


/// Below the editor: what the last run returned, one tab per result set.
#[component]
fn Results(
    result: ReadSignal<Option<Result<QueryOutput, RunError>>>,
    seq: u64,
    elapsed: u64,
    running: bool,
    err_line: Option<usize>,
    on_goto: EventHandler<usize>,
    on_more: EventHandler<()>,
    can_fetch_more: bool,
    conn: u64,
    database: String,
) -> Element {
    let mut picked = use_signal(|| 0usize);
    // A new run shows its last result set.
    let mut seen = use_signal(|| seq);
    let result = result.read();
    if *seen.peek() != seq {
        seen.set(seq);
        let last = match &*result {
            Some(Ok(out)) => out.sets.len().saturating_sub(1),
            _ => 0,
        };
        picked.set(last);
    }
    let out = match &*result {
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
            let message = e.message.clone();
            return rsx! {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { class: "pre-wrap", "{message}" }
                    if let Some(line) = err_line {
                        button {
                            class: "link-btn",
                            onclick: move |_| on_goto.call(line),
                            "Go to line {line + 1}"
                        }
                    }
                }
            }
        }
        Some(Ok(out)) => out,
    };
    let set_count = out.sets.len();
    let current = picked().min(set_count.saturating_sub(1));
    let shown = if set_count > 1 { out.set(current) } else { out.clone() };
    let statements = if out.statements > 1 { format!(" · {} statements", out.statements) } else { String::new() };
    let rerun = if running { " · running again…" } else { "" };
    let summary = if shown.columns.is_empty() {
        format!("{} rows affected{statements} · {elapsed} ms{rerun}", out.affected)
    } else if shown.truncated {
        format!("First {} rows{statements} · {elapsed} ms{rerun}", shown.rows.len())
    } else {
        format!("{} rows{statements} · {elapsed} ms{rerun}", shown.rows.len())
    };
    let truncated = shown.truncated;
    rsx! {
        if set_count > 1 {
            div { class: "result-sets", role: "tablist",
                for i in 0..set_count {
                    button {
                        key: "{i}",
                        class: if i == current { "result-set on" } else { "result-set" },
                        role: "tab",
                        title: "{out.sets[i].columns.join(\", \")}",
                        onclick: move |_| picked.set(i),
                        "Result {i + 1}"
                        span { class: "muted num", " {out.sets[i].rows.len()}" }
                    }
                }
            }
        }
        if shown.columns.is_empty() {
            div { class: "result-bar muted num", "{summary}" }
        } else {
            ResultGrid {
                key: "{seq}-{current}",
                out: shown,
                summary,
                conn,
                database,
            }
            if truncated && can_fetch_more {
                div { class: "result-bar muted fetch-more",
                    span { "More rows exist than were kept." }
                    button {
                        class: "btn",
                        disabled: running,
                        title: "Run the query again, keeping ten times as many rows",
                        onclick: move |_| on_more.call(()),
                        "Fetch more"
                    }
                }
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
                            ItemKind::Snippet => rsx! {
                                Icon { icon: LdCode }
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


/// `s` safe as HTML text.
fn escape_html(s: &str) -> std::borrow::Cow<'_, str> {
    if !s.contains(['&', '<', '>']) {
        return s.into();
    }
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_marks_into_segments() {
        let segs = mark_segments(10, &[(2..6, "a"), (4..8, "b")]);
        let shown: Vec<(Range<usize>, &str)> = segs.iter().map(|(r, c)| (r.clone(), c.as_str())).collect();
        assert_eq!(shown, [(0..2, ""), (2..4, "a"), (4..6, "a b"), (6..8, "b"), (8..10, "")]);
        assert_eq!(line_range("a\nbc\n", 1), Some(2..4));
        assert_eq!(line_range("a", 3), None);
    }

    #[tokio::test]
    async fn runs_reports_error_lines_and_times_out() {
        let opts: sqlx::sqlite::SqliteConnectOptions = "sqlite::memory:".parse().unwrap();
        let pool = Pool::Sqlite(sqlx::sqlite::SqlitePoolOptions::new().max_connections(2).connect_with(opts).await.unwrap());
        let id = RunId::default();
        let session = QuerySession::default();

        let out = run_limited(&pool, &session, "main", "SELECT 1 AS n, 'x' AS s", &id, 0, QUERY_ROW_LIMIT, false).await.unwrap();
        assert_eq!(out.columns, ["n", "s"]);
        assert_eq!(out.types.len(), 2);

        let err = run_limited(&pool, &session, "main", "SELECT 1;\n\nSELEC 2", &id, 0, QUERY_ROW_LIMIT, false).await.unwrap_err();
        assert_eq!(err.line, Some(2), "{}", err.message);

        let slow = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < 100000000) SELECT count(*) FROM c";
        let err = run_limited(&pool, &session, "main", slow, &id, 1, QUERY_ROW_LIMIT, false).await.unwrap_err();
        assert_eq!(err.message, "Timed out after 1 s");

        // The session keeps temp tables and transactions between runs; every result set
        // is returned, each up to the row limit, and later statements still run.
        let session = QuerySession::default();
        let run = |sql: &'static str, rows: usize| {
            let (pool, session, id) = (pool.clone(), session.clone(), id.clone());
            async move { run_limited(&pool, &session, "main", sql, &id, 0, rows, false).await }
        };
        run("CREATE TEMP TABLE t (a INTEGER); INSERT INTO t VALUES (1), (2), (3)", 10).await.unwrap();
        let out = run("SELECT a FROM t ORDER BY a; SELECT 'x' AS b; INSERT INTO t VALUES (4)", 2).await.unwrap();
        assert_eq!(out.sets.len(), 2);
        assert_eq!((out.sets[0].rows.len(), out.sets[0].truncated), (2, true));
        assert_eq!(out.columns, ["b"], "the last set is also the output's own");
        assert_eq!(out.set(0).columns, ["a"]);
        assert!(!session.in_transaction());
        run("BEGIN; DELETE FROM t", 10).await.unwrap();
        assert!(session.in_transaction());
        run("ROLLBACK", 10).await.unwrap();
        assert!(!session.in_transaction());
        let out = run("SELECT count(*) FROM t", 10).await.unwrap();
        assert_eq!(out.rows, [[Some("4".to_string())]]);
    }
}
