//! The scratch database: a local SQLite file (`scratch.db` next to `connections.json`)
//! saved as the connection "Scratch (local)". Result sets and tables from any connection
//! are copied into it ("To scratch"), so they can be joined with SQL across servers and
//! engines. CSV files get there through the import wizard, by picking that connection.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdSquareTerminal, LdX},
    Icon,
};

use crate::{
    app::AppState,
    db::{Column, ConnConfig, Engine, Filter, ImportPlan, RowSink, Sort, TableRef},
};

/// The scratch connection's name in the sidebar.
pub const NAME: &str = "Scratch (local)";
/// Rows copied from a table at most; more is refused (filter the table first).
const TABLE_LIMIT: usize = 200_000;

fn path() -> Option<std::path::PathBuf> {
    Some(crate::store::dir()?.join("scratch.db"))
}

/// A table name made of letters, digits and `_`, starting with a letter or `_`.
pub(crate) fn table_name(from: &str) -> String {
    let mut out: String =
        from.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    out = out.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_");
    if out.is_empty() {
        out = "result".into();
    }
    if out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out.chars().take(60).collect()
}

/// Column types from the values: INTEGER or REAL when every value is one, else TEXT.
/// Repeated names (e.g. two `id`s from a join) get `_2`, `_3`….
fn columns_for(names: &[String], rows: &[Vec<Option<String>>]) -> Vec<Column> {
    let mut seen: Vec<String> = Vec::new();
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let values = || rows.iter().filter_map(|r| r.get(i).cloned().flatten());
            let any = values().next().is_some();
            let data_type = if any && values().all(|v| v.trim().parse::<i64>().is_ok()) {
                "INTEGER"
            } else if any && values().all(|v| v.trim().parse::<f64>().is_ok_and(f64::is_finite)) {
                "REAL"
            } else {
                "TEXT"
            };
            let base = if name.is_empty() { format!("column_{}", i + 1) } else { name.clone() };
            let mut unique = base.clone();
            let mut n = 1;
            while seen.iter().any(|s| s.eq_ignore_ascii_case(&unique)) {
                n += 1;
                unique = format!("{base}_{n}");
            }
            seen.push(unique.clone());
            Column { name: unique, data_type: data_type.into() }
        })
        .collect()
}

/// Rows of a table export, collected.
#[derive(Default)]
struct Collect {
    names: Vec<String>,
    rows: Vec<Vec<Option<String>>>,
}

impl RowSink for Collect {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String> {
        self.names = columns.iter().map(|c| c.name.clone()).collect();
        Ok(())
    }
    fn row(&mut self, values: Vec<Option<String>>) -> Result<(), String> {
        if self.rows.len() >= TABLE_LIMIT {
            return Err(format!("More than {TABLE_LIMIT} rows: filter the table first"));
        }
        self.rows.push(values);
        Ok(())
    }
}

/// What to copy into the scratch database.
#[derive(Clone, PartialEq)]
pub enum Source {
    /// Rows already fetched (a result set), with their column names.
    Rows { names: Vec<String>, rows: Vec<Vec<Option<String>>> },
    /// Every row of a table matching `filters`, read again with whole values.
    Table { conn: u64, table: TableRef, filters: Vec<Filter>, sort: Option<Sort> },
}

impl AppState {
    /// The scratch connection's id, saving it (and creating its file) the first time.
    pub fn scratch_conn(self) -> Result<u64, String> {
        let path = path().ok_or("No folder for app data")?;
        let file = path.display().to_string();
        if let Some(c) = self.data.peek().connections.iter().find(|c| c.engine == Engine::Sqlite && c.database == file) {
            return Ok(c.id);
        }
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(&path).map_err(|e| format!("Could not create {file}: {e}"))?;
        }
        let config = ConnConfig { name: NAME.into(), engine: Engine::Sqlite, database: file, ..Default::default() };
        let mut id = 0;
        self.update(|d| id = d.upsert(config));
        Ok(id)
    }

    /// Open a query tab on the scratch database, connecting first.
    pub fn open_scratch(self, sql: String) {
        match self.scratch_conn() {
            Ok(conn) => self.open_query_on(conn, "main".into(), sql),
            Err(e) => {
                let mut err = self.save_error;
                err.set(Some(e));
            }
        }
    }
}

/// Copy `source` into a new scratch table named after `name` (made unique). Returns the
/// scratch connection and the table's name.
async fn send(state: AppState, name: &str, source: Source) -> Result<(u64, String, u64), String> {
    let (names, rows) = match source {
        Source::Rows { names, rows } => (names, rows),
        Source::Table { conn, table, filters, sort } => {
            let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql()).ok_or("Not connected")?;
            let mut sink = Collect::default();
            pool.export_rows(&table, &filters, sort.as_ref(), None, &mut sink).await?;
            (sink.names, sink.rows)
        }
    };
    let conn = state.scratch_conn()?;
    if !state.sessions.peek().contains_key(&conn) {
        let config = state.data.peek().connections.iter().find(|c| c.id == conn).cloned().ok_or("No scratch connection")?;
        state.connect(config).await?;
    }
    let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql()).ok_or("Could not open the scratch database")?;
    let taken: Vec<String> = pool.objects("main").await?.into_iter().map(|o| o.name.to_lowercase()).collect();
    let base = table_name(name);
    let mut table = base.clone();
    let mut n = 1;
    while taken.contains(&table) {
        n += 1;
        table = format!("{base}_{n}");
    }
    let plan = ImportPlan {
        table: TableRef { database: "main".into(), schema: None, name: table.clone(), display: table.clone() },
        columns: columns_for(&names, &rows),
        create: true,
    };
    let count = pool.import_rows(&plan, &rows, &mut |_| {}).await?;
    Ok((conn, table, count))
}

/// "To scratch": name the new table, copy, then offer a query on it.
#[component]
pub fn SendToScratch(name: String, source: Source, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut table = use_signal(|| table_name(&name));
    // None: not sent yet; Some(None): copying; Some(Some(result)).
    type Sent = Option<Option<Result<(u64, String, u64), String>>>;
    let sent = use_signal(|| Sent::None);
    // In a signal, so the handlers below stay Copy.
    let source = use_signal(|| source);
    let go = move || {
        let mut sent = sent;
        if matches!(*sent.peek(), Some(None)) {
            return;
        }
        let (name, source) = (table.peek().clone(), source.peek().clone());
        sent.set(Some(None));
        spawn(async move {
            let result = send(state, &name, source).await;
            sent.set(Some(Some(result)));
        });
    };
    let busy = matches!(sent(), Some(None));
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal scratch-dialog",
            role: "dialog",
            aria_label: "Copy to the scratch database",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Copy to the scratch database" }
                span { class: "spacer" }
                button { class: "icon-btn", title: "Close", onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            p { class: "muted",
                "A local SQLite database (\"{NAME}\") where rows from any connection can be joined with SQL."
            }
            match sent() {
                Some(Some(Ok((conn, name, count)))) => rsx! {
                    p { "Copied {count} rows into "
                        code { "{name}" }
                        "."
                    }
                    div { class: "actions",
                        button { class: "btn", onclick: move |_| on_close.call(()), "Close" }
                        button {
                            class: "btn btn-primary",
                            onclick: move |_| {
                                state.open_query_on(conn, "main".into(), format!("SELECT *\nFROM \"{name}\";\n"));
                                on_close.call(());
                            },
                            Icon { icon: LdSquareTerminal }
                            "Query it"
                        }
                    }
                },
                other => rsx! {
                    label { class: "field",
                        span { "New table" }
                        input {
                            value: "{table}",
                            spellcheck: false,
                            disabled: busy,
                            onmounted: move |e| async move {
                                let _ = e.set_focus(true).await;
                            },
                            oninput: move |e| table.set(e.value()),
                            onkeydown: move |e| {
                                if e.key() == Key::Enter {
                                    go();
                                }
                            },
                        }
                    }
                    if let Some(Some(Err(e))) = other {
                        div { class: "alert err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    }
                    div { class: "actions",
                        button { class: "btn", onclick: move |_| on_close.call(()), "Cancel" }
                        button {
                            class: "btn btn-primary",
                            disabled: busy || table.read().trim().is_empty(),
                            onclick: move |_| go(),
                            if busy {
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Copying…"
                            } else {
                                "Copy"
                            }
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_types() {
        assert_eq!(table_name("public.Users (copy)"), "public_users_copy");
        assert_eq!(table_name("2024 sales"), "_2024_sales");
        assert_eq!(table_name("—"), "result");
        let rows = vec![vec![Some("1".into()), Some("1.5".into()), Some("x".into()), None], vec![Some("2".into()), None, Some("3".into()), None]];
        let cols = columns_for(&["id".into(), "price".into(), "id".into(), "".into()], &rows);
        let shape: Vec<(&str, &str)> = cols.iter().map(|c| (c.name.as_str(), c.data_type.as_str())).collect();
        assert_eq!(shape, [("id", "INTEGER"), ("price", "REAL"), ("id_2", "TEXT"), ("column_4", "TEXT")]);
    }

    #[tokio::test]
    async fn copies_rows_into_sqlite() {
        let path = std::env::temp_dir().join(format!("nidoran-scratch-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        let rows = vec![vec![Some("1".into()), Some("a".into())], vec![Some("2".into()), None]];
        let plan = ImportPlan {
            table: TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() },
            columns: columns_for(&["id".into(), "name".into()], &rows),
            create: true,
        };
        assert_eq!(pool.import_rows(&plan, &rows, &mut |_| {}).await.unwrap(), 2);
        let out = pool.run("main", "SELECT id + 1, name FROM t ORDER BY id").await.unwrap();
        assert_eq!(out.rows, vec![vec![Some("2".into()), Some("a".into())], vec![Some("3".into()), None]]);
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
