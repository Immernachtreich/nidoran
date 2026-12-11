//! Query notebooks: notes and SQL cells on one connection and database, each SQL cell
//! with its result grid and, if asked, a chart. Saved in [`Data::notebooks`] (cells only;
//! results are run again), exported as a self-contained HTML page.
//!
//! Cells run read-only work. A statement that can lose data (`sql::risky`) belongs in a
//! query tab, which asks first; on Confirm and ReadOnly connections any change does.
//!
//! [`Data::notebooks`]: crate::store::Data::notebooks

use std::{collections::HashMap, path::PathBuf, time::Instant};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdArrowDown, LdArrowUp, LdBarChart3, LdCircleAlert, LdCircleCheck, LdLoaderCircle, LdNotebookPen, LdPlay, LdPlus, LdTrash2,
        LdUpload, LdX,
    },
    Icon,
};

use crate::{
    app::AppState,
    chart::ResultChart,
    db::{Column, QueryOutput, Safety},
    results::{is_numeric_column, ResultGrid},
    sql,
    store::{Cell, Notebook, Tool},
};

/// Longest a cell may run.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
/// Rows of a result written to the HTML export.
const EXPORT_ROWS: usize = 500;

impl AppState {
    /// A new notebook on `conn` / `database`, opened in a tab.
    pub fn new_notebook(self, conn: u64, database: String) {
        let mut id = 0;
        self.update(|d| {
            id = d.notebooks.iter().map(|n| n.id).max().unwrap_or(0) + 1;
            let title = format!("Notebook {id}");
            let cells = vec![
                Cell { id: 1, sql: false, text: String::new(), chart: false },
                Cell { id: 2, sql: true, text: String::new(), chart: false },
            ];
            d.notebooks.push(Notebook { id, conn, database: database.clone(), title, cells });
        });
        self.open_object(conn, database, id.to_string(), Tool::Notebook);
    }

    /// Open a saved notebook, connecting first if needed.
    pub fn open_notebook(self, id: u64) {
        let Some(nb) = self.data.peek().notebooks.iter().find(|n| n.id == id).cloned() else { return };
        if self.sessions.peek().contains_key(&nb.conn) {
            self.open_object(nb.conn, nb.database, id.to_string(), Tool::Notebook);
            return;
        }
        let Some(config) = self.data.peek().connections.iter().find(|c| c.id == nb.conn).cloned() else { return };
        dioxus::dioxus_core::spawn_forever(async move {
            if self.connect(config).await.is_ok() {
                self.open_object(nb.conn, nb.database, id.to_string(), Tool::Notebook);
            }
        });
    }
}

/// Why a cell's SQL can't run here, if it can't.
fn refused(text: &str, safety: Safety) -> Option<String> {
    match safety {
        Safety::ReadOnly | Safety::Confirm if !sql::writes(text).is_empty() => Some(format!(
            "This connection {} changes; run them from a query tab:\n{}",
            if safety == Safety::ReadOnly { "refuses" } else { "asks before" },
            sql::writes(text).join("\n")
        )),
        _ if !sql::risky(text).is_empty() => {
            Some(format!("These can lose data; run them from a query tab, which asks first:\n{}", sql::risky(text).join("\n")))
        }
        _ => None,
    }
}

/// Run one cell's SQL, logged like the editor's runs.
async fn run_sql(state: AppState, conn: u64, database: String, text: String) -> Result<QueryOutput, String> {
    let session = state.sessions.peek().get(&conn).cloned().ok_or("Not connected")?;
    if let Some(why) = refused(&text, session.config.safety) {
        return Err(why);
    }
    let pool = session.sql().ok_or("Notebooks are for SQL databases")?;
    let started = Instant::now();
    let out = tokio::time::timeout(TIMEOUT, pool.run(&database, &text))
        .await
        .unwrap_or_else(|_| Err(format!("Timed out after {}s", TIMEOUT.as_secs())));
    let rows = out.as_ref().ok().filter(|o| !o.columns.is_empty()).map(|o| o.rows.len());
    crate::nosql::log(state, conn, &database, "Notebook", text, started, rows, out.as_ref().err().cloned());
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A bar chart of the first numeric column against the first other one, as SVG.
fn chart_svg(out: &QueryOutput) -> Option<String> {
    let numeric: Vec<bool> = (0..out.columns.len()).map(|ci| is_numeric_column(&out.rows, ci)).collect();
    let label = numeric.iter().position(|n| !n).unwrap_or(0);
    let value = numeric.iter().enumerate().position(|(i, n)| *n && i != label)?;
    let bars: Vec<(String, f64)> = out
        .rows
        .iter()
        .take(60)
        .map(|r| {
            let v = r.get(value).cloned().flatten().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(0.0);
            (r.get(label).cloned().flatten().unwrap_or_default(), v)
        })
        .collect();
    let peak = bars.iter().map(|b| b.1.abs()).fold(0.0, f64::max).max(f64::MIN_POSITIVE);
    let (w, h, gap) = (720.0, 220.0, 2.0);
    let bw = (w / bars.len().max(1) as f64 - gap).max(1.0);
    let mut svg = format!("<svg viewBox=\"0 0 {w} {}\" width=\"100%\" role=\"img\" aria-label=\"{}\">", h + 20.0, escape(&out.columns[value]));
    for (i, (name, v)) in bars.iter().enumerate() {
        let bh = v.abs() / peak * h;
        let x = i as f64 * (bw + gap);
        svg += &format!(
            "<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"{bw:.1}\" height=\"{bh:.1}\" fill=\"#b56576\"><title>{}: {v}</title></rect>",
            h - bh,
            escape(name)
        );
    }
    svg += &format!("<text x=\"0\" y=\"{}\" font-size=\"11\">{}</text></svg>", h + 15.0, escape(&out.columns[value]));
    Some(svg)
}

/// The notebook as a self-contained HTML page, with the results shown now.
fn html(nb: &Notebook, results: &HashMap<u64, Result<QueryOutput, String>>) -> String {
    let mut body = format!("<h1>{}</h1>\n<p class=\"meta\">{}</p>\n", escape(&nb.title), escape(&nb.database));
    for cell in &nb.cells {
        if !cell.sql {
            for para in cell.text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
                match para.strip_prefix("# ") {
                    Some(h) => body += &format!("<h2>{}</h2>\n", escape(h)),
                    None => body += &format!("<p>{}</p>\n", escape(para).replace('\n', "<br>")),
                }
            }
            continue;
        }
        body += &format!("<pre><code>{}</code></pre>\n", escape(cell.text.trim()));
        match results.get(&cell.id) {
            Some(Ok(out)) if !out.columns.is_empty() => {
                if cell.chart {
                    body += &chart_svg(out).unwrap_or_default();
                }
                body += "<table><thead><tr>";
                for c in &out.columns {
                    body += &format!("<th>{}</th>", escape(c));
                }
                body += "</tr></thead><tbody>";
                for row in out.rows.iter().take(EXPORT_ROWS) {
                    body += "<tr>";
                    for v in row {
                        body += &match v {
                            Some(v) => format!("<td>{}</td>", escape(v)),
                            None => "<td class=\"null\">NULL</td>".into(),
                        };
                    }
                    body += "</tr>";
                }
                body += "</tbody></table>\n";
                if out.rows.len() > EXPORT_ROWS {
                    body += &format!("<p class=\"meta\">First {EXPORT_ROWS} of {} rows</p>\n", out.rows.len());
                }
            }
            Some(Ok(out)) => body += &format!("<p class=\"meta\">{} rows affected</p>\n", out.affected),
            Some(Err(e)) => body += &format!("<p class=\"err\">{}</p>\n", escape(e)),
            None => body += "<p class=\"meta\">Not run</p>\n",
        }
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
<title>{}</title><style>{STYLE}</style></head><body>\n{body}</body></html>\n",
        escape(&nb.title)
    )
}

const STYLE: &str = "body{font:15px/1.55 system-ui,sans-serif;max-width:960px;margin:32px auto;padding:0 20px;color:#1d1d24}\
h1{margin-bottom:0}.meta{color:#777;font-size:13px}.err{color:#b3261e;white-space:pre-wrap}\
pre{background:#f4f3f7;padding:10px 12px;border-radius:6px;overflow:auto}code{font:13px ui-monospace,monospace}\
table{border-collapse:collapse;font-size:13px;margin:8px 0 20px;display:block;overflow:auto;max-height:480px}\
th,td{border:1px solid #ddd;padding:4px 8px;text-align:left;white-space:nowrap}th{background:#f4f3f7;position:sticky;top:0}\
td.null{color:#999;font-style:italic}svg{margin:8px 0}";

#[cfg(feature = "desktop")]
async fn save_path(name: &str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Export notebook")
        .set_file_name(name)
        .add_filter("HTML", &["html"])
        .save_file()
        .await
        .map(|f| f.path().to_path_buf())
}

#[cfg(not(feature = "desktop"))]
async fn save_path(name: &str) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("nidoran-exports");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

/// A cell's result: running, or done.
#[derive(Clone, PartialEq)]
enum Run {
    Running,
    Done(Result<QueryOutput, String>),
}

#[component]
pub fn NotebookView(id: u64, conn: u64, db: String, notebook: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let nb_id: u64 = notebook.parse().unwrap_or(0);
    // Edited here and written back after a second of quiet (each write rewrites the file).
    let mut draft = use_signal(|| state.data.peek().notebooks.iter().find(|n| n.id == nb_id).cloned());
    let mut dirty = use_signal(|| false);
    let results = use_signal(HashMap::<u64, Run>::new);
    // In a signal, so the handlers below stay Copy.
    let database = use_signal(|| db.clone());
    let mut confirm_delete = use_signal(|| false);
    let exported = use_signal(|| None::<Result<PathBuf, String>>);
    let save = move || {
        let mut dirty = dirty;
        if !*dirty.peek() {
            return;
        }
        let Some(nb) = draft.peek().clone() else { return };
        dirty.set(false);
        state.update(|d| {
            if let Some(n) = d.notebooks.iter_mut().find(|n| n.id == nb.id) {
                *n = nb;
            }
        });
    };
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            save();
        }
    });
    use_drop(save);
    // The tab shows the notebook's title.
    use_effect(move || {
        let Some(title) = draft.read().as_ref().map(|n| n.title.clone()) else { return };
        let mut tabs = state.tabs;
        let stale = tabs.peek().iter().any(|t| t.id == id && t.table.display != title);
        if stale {
            if let Some(t) = tabs.write().iter_mut().find(|t| t.id == id) {
                t.table.display = title;
            }
        }
    });
    let mut edit = move |change: &dyn Fn(&mut Notebook)| {
        if let Some(nb) = draft.write().as_mut() {
            change(nb);
        }
        dirty.set(true);
    };
    let run_cell = move |cid: u64| {
        let mut results = results;
        let Some(text) = draft.peek().as_ref().and_then(|n| n.cells.iter().find(|c| c.id == cid).map(|c| c.text.clone())) else { return };
        if text.trim().is_empty() || matches!(results.peek().get(&cid), Some(Run::Running)) {
            return;
        }
        results.write().insert(cid, Run::Running);
        let db = database.peek().clone();
        spawn(async move {
            let out = run_sql(state, conn, db, text).await;
            results.write().insert(cid, Run::Done(out));
        });
    };
    // Every SQL cell in order, stopping at the first that fails.
    let run_all = move || {
        let mut results = results;
        let cells: Vec<(u64, String)> = draft
            .peek()
            .as_ref()
            .map(|n| n.cells.iter().filter(|c| c.sql && !c.text.trim().is_empty()).map(|c| (c.id, c.text.clone())).collect())
            .unwrap_or_default();
        let db = database.peek().clone();
        spawn(async move {
            for (cid, text) in cells {
                results.write().insert(cid, Run::Running);
                let out = run_sql(state, conn, db.clone(), text).await;
                let failed = out.is_err();
                results.write().insert(cid, Run::Done(out));
                if failed {
                    break;
                }
            }
        });
    };
    let export = move || {
        let mut exported = exported;
        let Some(nb) = draft.peek().clone() else { return };
        let done: HashMap<u64, Result<QueryOutput, String>> = results
            .peek()
            .iter()
            .filter_map(|(k, r)| match r {
                Run::Done(out) => Some((*k, out.clone())),
                Run::Running => None,
            })
            .collect();
        let page = html(&nb, &done);
        spawn(async move {
            let name = format!("{}.html", crate::scratch::table_name(&nb.title));
            let Some(path) = save_path(&name).await else { return };
            exported.set(Some(std::fs::write(&path, page).map(|_| path).map_err(|e| e.to_string())));
        });
    };

    let Some(nb) = draft() else {
        return rsx! {
            div { class: "table-view", hidden: !visible,
                p { class: "empty", "This notebook was deleted" }
            }
        };
    };
    let count = nb.cells.len();
    let next_id = nb.cells.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    rsx! {
        div { class: "table-view notebook", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdNotebookPen }
                }
                input {
                    class: "nb-title",
                    value: "{nb.title}",
                    aria_label: "Notebook title",
                    oninput: move |e| {
                        let v = e.value();
                        edit(&|n| n.title = v.clone());
                    },
                }
                span { class: "muted", "{db}" }
                span { class: "spacer" }
                button { class: "btn", title: "Run every SQL cell in order", onclick: move |_| run_all(),
                    Icon { icon: LdPlay }
                    "Run all"
                }
                button {
                    class: "btn",
                    title: "Save as an HTML page with the results shown",
                    onclick: move |_| export(),
                    Icon { icon: LdUpload }
                    "Export HTML"
                }
                button {
                    class: if confirm_delete() { "btn btn-danger-solid" } else { "btn" },
                    title: "Delete this notebook",
                    onmouseleave: move |_| confirm_delete.set(false),
                    onclick: move |_| {
                        if !confirm_delete() {
                            confirm_delete.set(true);
                            return;
                        }
                        let mut draft = draft;
                        draft.set(None);
                        state.update(|d| d.notebooks.retain(|n| n.id != nb_id));
                        state.discard_tab(id);
                    },
                    Icon { icon: LdTrash2 }
                    if confirm_delete() {
                        "Delete?"
                    }
                }
            }
            if let Some(r) = exported() {
                match r {
                    Ok(path) => rsx! {
                        div { class: "alert ok",
                            Icon { icon: LdCircleCheck }
                            span { "Saved to {path.display()}" }
                        }
                    },
                    Err(e) => rsx! {
                        div { class: "alert err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    },
                }
            }
            div { class: "nb-cells",
                for (i, cell) in nb.cells.iter().cloned().enumerate() {
                    {
                    let lines = cell.text.lines().count().max(if cell.sql { 3 } else { 2 });
                    rsx! {
                    div {
                        key: "{cell.id}",
                        class: if cell.sql { "nb-cell sql" } else { "nb-cell note" },
                        div { class: "nb-cell-bar",
                            span { class: "nb-kind",
                                if cell.sql {
                                    "SQL"
                                } else {
                                    "Note"
                                }
                            }
                            span { class: "spacer" }
                            if cell.sql {
                                button {
                                    class: if cell.chart { "icon-btn on" } else { "icon-btn" },
                                    title: "Chart the result (also in the export)",
                                    onclick: move |_| edit(&|n| {
                                        if let Some(c) = n.cells.iter_mut().find(|c| c.id == cell.id) {
                                            c.chart = !c.chart;
                                        }
                                    }),
                                    Icon { icon: LdBarChart3 }
                                }
                                button {
                                    class: "icon-btn",
                                    title: "Run this cell (Ctrl+Enter)",
                                    onclick: move |_| run_cell(cell.id),
                                    Icon { icon: LdPlay }
                                }
                            }
                            button {
                                class: "icon-btn",
                                title: "Move up",
                                disabled: i == 0,
                                onclick: move |_| edit(&|n| n.cells.swap(i, i - 1)),
                                Icon { icon: LdArrowUp }
                            }
                            button {
                                class: "icon-btn",
                                title: "Move down",
                                disabled: i + 1 >= count,
                                onclick: move |_| edit(&|n| n.cells.swap(i, i + 1)),
                                Icon { icon: LdArrowDown }
                            }
                            button {
                                class: "icon-btn",
                                title: "Delete this cell",
                                onclick: move |_| edit(&|n| n.cells.retain(|c| c.id != cell.id)),
                                Icon { icon: LdX }
                            }
                        }
                        textarea {
                            class: if cell.sql { "nb-text mono" } else { "nb-text" },
                            rows: "{lines}",
                            spellcheck: !cell.sql,
                            placeholder: if cell.sql { "SELECT …   (Ctrl+Enter runs)" } else { "Notes. A line starting with \"# \" is a heading in the export." },
                            value: "{cell.text}",
                            oninput: move |e| {
                                let v = e.value();
                                edit(&|n| {
                                    if let Some(c) = n.cells.iter_mut().find(|c| c.id == cell.id) {
                                        c.text = v.clone();
                                    }
                                });
                            },
                            onkeydown: move |e| {
                                if cell.sql && e.key() == Key::Enter && e.modifiers().ctrl() {
                                    e.prevent_default();
                                    run_cell(cell.id);
                                }
                            },
                        }
                        if cell.sql {
                            match results.read().get(&cell.id).cloned() {
                                None => rsx! {},
                                Some(Run::Running) => rsx! {
                                    div { class: "table-note",
                                        Icon { icon: LdLoaderCircle, class: "spin" }
                                        "Running…"
                                    }
                                },
                                Some(Run::Done(Err(e))) => rsx! {
                                    div { class: "alert err",
                                        Icon { icon: LdCircleAlert }
                                        span { "{e}" }
                                    }
                                },
                                Some(Run::Done(Ok(out))) if out.columns.is_empty() => rsx! {
                                    p { class: "muted", "{out.affected} rows affected" }
                                },
                                Some(Run::Done(Ok(out))) => {
                                    let columns: Vec<Column> = out
                                        .columns
                                        .iter()
                                        .zip(out.types.iter().chain(std::iter::repeat(&String::new())))
                                        .map(|(n, t)| Column { name: n.clone(), data_type: t.clone() })
                                        .collect();
                                    let numeric: Vec<bool> = (0..columns.len()).map(|ci| is_numeric_column(&out.rows, ci)).collect();
                                    let summary = format!("{} rows", out.rows.len());
                                    rsx! {
                                        if cell.chart && numeric.iter().any(|n| *n) {
                                            ResultChart {
                                                columns,
                                                rows: out.rows.clone(),
                                                numeric,
                                                on_close: move |_| edit(&|n| {
                                                    if let Some(c) = n.cells.iter_mut().find(|c| c.id == cell.id) {
                                                        c.chart = false;
                                                    }
                                                }),
                                            }
                                        }
                                        div { class: "nb-result",
                                            ResultGrid { out, summary, conn, database: db.clone() }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    }
                    }
                }
                div { class: "nb-add",
                    button {
                        class: "btn",
                        onclick: move |_| edit(&|n| n.cells.push(Cell { id: next_id, sql: false, text: String::new(), chart: false })),
                        Icon { icon: LdPlus }
                        "Note"
                    }
                    button {
                        class: "btn",
                        onclick: move |_| edit(&|n| n.cells.push(Cell { id: next_id, sql: true, text: String::new(), chart: false })),
                        Icon { icon: LdPlus }
                        "SQL"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_a_notebook_should_not_run() {
        assert!(refused("SELECT 1", Safety::Off).is_none());
        assert!(refused("INSERT INTO t VALUES (1)", Safety::Off).is_none());
        assert!(refused("DELETE FROM t", Safety::Off).is_some(), "no WHERE: can lose data");
        assert!(refused("INSERT INTO t VALUES (1)", Safety::Confirm).is_some());
        assert!(refused("SELECT 1", Safety::ReadOnly).is_none());
    }

    #[test]
    fn exports_html() {
        let nb = Notebook {
            id: 1,
            conn: 1,
            database: "shop".into(),
            title: "Sales <Q1>".into(),
            cells: vec![
                Cell { id: 1, sql: false, text: "# Totals\n\nBy month".into(), chart: false },
                Cell { id: 2, sql: true, text: "SELECT m, n FROM t".into(), chart: true },
                Cell { id: 3, sql: true, text: "SELECT 2".into(), chart: false },
            ],
        };
        let out = QueryOutput {
            columns: vec!["m".into(), "n".into()],
            rows: vec![vec![Some("jan".into()), Some("3".into())], vec![Some("feb".into()), None]],
            ..Default::default()
        };
        let page = html(&nb, &HashMap::from([(2, Ok(out))]));
        assert!(page.contains("<title>Sales &lt;Q1&gt;</title>"));
        assert!(page.contains("<h2>Totals</h2>") && page.contains("<p>By month</p>"));
        assert!(page.contains("<svg") && page.contains("<td>jan</td>") && page.contains("class=\"null\""));
        assert!(page.contains("Not run"), "cell 3 has no result");
    }
}
