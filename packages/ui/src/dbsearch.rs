//! Database search tab: look for a value in every column of every table of a database,
//! then open a table filtered to the rows that have it.

use dioxus::{core::Task, prelude::*};
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdSearch, LdSquare, LdTable, LdTextSearch},
    Icon,
};

use crate::{
    app::AppState,
    db::{is_numeric, SchemaTable, TableRef},
};

/// A column that has the value.
#[derive(Clone, PartialEq)]
struct Hit {
    table: usize,
    column: String,
    rows: i64,
}

#[component]
pub fn SearchView(conn: u64, database: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let mut term = use_signal(String::new);
    let tables = use_signal(Vec::<SchemaTable>::new);
    let hits = use_signal(Vec::<Hit>::new);
    // Tables searched so far, tables that failed (name, error), and the running search.
    let done = use_signal(|| 0usize);
    let failed = use_signal(Vec::<(String, String)>::new);
    let task = use_signal(|| None::<Task>);
    let error = use_signal(|| None::<String>);
    // What the shown results were searched for.
    let searched = use_signal(String::new);
    let db = use_signal(|| database.clone());

    let start = move || {
        let (mut tables, mut hits, mut done, mut failed, mut task, mut error, mut searched) =
            (tables, hits, done, failed, task, error, searched);
        let value = term.peek().trim().to_string();
        if value.is_empty() || task.peek().is_some() {
            return;
        }
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else { return };
        let database = db.peek().clone();
        hits.write().clear();
        failed.write().clear();
        done.set(0);
        error.set(None);
        searched.set(value.clone());
        let handle = spawn(async move {
            let list = match pool.columns(&database).await {
                Ok(list) => list,
                Err(e) => {
                    error.set(Some(e));
                    task.set(None);
                    return;
                }
            };
            tables.set(list.clone());
            let result = pool
                .search(&database, &list, &value, |i, found| {
                    done.set(i + 1);
                    match found {
                        Ok(cols) => hits.write().extend(cols.into_iter().map(|(column, rows)| Hit { table: i, column, rows })),
                        Err(e) => failed.write().push((list[i].name.clone(), e)),
                    }
                })
                .await;
            if let Err(e) = result {
                error.set(Some(e));
            }
            task.set(None);
        });
        task.set(Some(handle));
    };
    let stop = move || {
        let mut task = task;
        let running = task.write().take();
        if let Some(t) = running {
            t.cancel();
        }
    };

    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let running = task.read().is_some();
    let total = tables.read().len();
    let list = hits.read().clone();

    rsx! {
        div { class: "table-view search-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdTextSearch }
                }
                div { class: "table-title",
                    h2 { "Search database" }
                    span { class: "muted", "{conn_name} / {db}" }
                }
            }
            div { class: "search-bar",
                input {
                    class: "search-term",
                    r#type: "search",
                    placeholder: "Value to look for in every column of every table",
                    value: "{term}",
                    spellcheck: false,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| term.set(e.value()),
                    onkeydown: move |e| {
                        if e.key() == Key::Enter {
                            start();
                        }
                    },
                }
                if running {
                    button { class: "btn btn-danger", onclick: move |_| stop(),
                        Icon { icon: LdSquare }
                        "Stop"
                    }
                } else {
                    button {
                        class: "btn btn-primary",
                        disabled: term.read().trim().is_empty(),
                        onclick: move |_| start(),
                        Icon { icon: LdSearch }
                        "Search"
                    }
                }
            }
            p { class: "hint search-hint",
                "Text columns match when they contain the value (ignoring case); numeric columns only when it is a number and equals it. Every table is read in full, so this can take a while on large databases."
            }
            if let Some(e) = error() {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            if running || total > 0 {
                div { class: "result-bar muted num",
                    if running {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        " Searching… {done} of {total} tables"
                    } else {
                        "{list.len()} columns in {done} tables have “{searched}”"
                    }
                }
            }
            div { class: "search-results",
                for (i, hit) in list.into_iter().enumerate() {
                    {
                        let t = tables.read().get(hit.table).cloned().unwrap_or_default();
                        let display = match &t.schema {
                            Some(s) if s != "public" => format!("{s}.{}", t.name),
                            _ => t.name.clone(),
                        };
                        let numeric = t
                            .columns
                            .iter()
                            .find(|c| c.name == hit.column)
                            .is_some_and(|c| engine.is_some_and(|e| is_numeric(e, &c.data_type)));
                        let filter = if numeric {
                            format!("={}", searched.peek())
                        } else {
                            searched.peek().clone()
                        };
                        let table = TableRef {
                            display: display.clone(),
                            database: db.peek().clone(),
                            schema: t.schema.clone(),
                            name: t.name.clone(),
                        };
                        let column = hit.column.clone();
                        rsx! {
                            button {
                                key: "{i}",
                                class: "search-hit",
                                title: "Open {display} filtered to these rows",
                                onclick: move |_| {
                                    state.open_filtered(conn, table.clone(), vec![(column.clone(), filter.clone())])
                                },
                                Icon { icon: LdTable }
                                span { class: "search-table", "{display}" }
                                span { class: "muted", "." }
                                span { class: "search-col", "{hit.column}" }
                                span { class: "spacer" }
                                span { class: "muted num",
                                    "{hit.rows} row"
                                    if hit.rows != 1 {
                                        "s"
                                    }
                                }
                            }
                        }
                    }
                }
                if !running && done() > 0 && hits.read().is_empty() {
                    p { class: "empty", "Not found in any table" }
                }
                for (name, e) in failed.read().iter() {
                    div {
                        key: "{name}",
                        class: "search-failed muted",
                        title: "{e}",
                        Icon { icon: LdCircleAlert }
                        "{name}: {e}"
                    }
                }
            }
        }
    }
}
