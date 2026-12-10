//! SQL dump and restore of a database. A dump is one .sql file: the tables' CREATE
//! statements (with indexes), then their rows as INSERTs, then the foreign keys, with
//! tables ordered so the ones referenced come first. Restore runs such a file (or any SQL
//! script) on a connection of its own, in one transaction where the engine allows.

use std::{
    collections::HashSet,
    io::{BufWriter, Write},
    path::PathBuf,
};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdDatabaseBackup, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    app::AppState,
    dataexport::{insert_into, literal},
    db::{is_binary, is_numeric, quote_ident, quote_mysql, Column, Engine, ObjectKind, Pool, QuerySession, RowSink, RunId, Safety, TableRef},
    importwizard::FilePickerButton,
    schemacompare::{plan_create, Phase, TablePlan},
};

/// Writes each row as an INSERT into the dump.
struct DumpSink<'a> {
    out: &'a mut BufWriter<std::fs::File>,
    engine: Engine,
    /// The table as the INSERTs name it: not database-qualified, so a restore writes into
    /// the database it runs in (the CREATEs aren't qualified either).
    target: String,
    columns: Vec<Column>,
    numeric: Vec<bool>,
    binary: Vec<bool>,
}

impl RowSink for DumpSink<'_> {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String> {
        self.columns = columns.to_vec();
        self.numeric = columns.iter().map(|c| is_numeric(self.engine, &c.data_type)).collect();
        self.binary = columns.iter().map(|c| is_binary(&c.data_type)).collect();
        Ok(())
    }

    fn row(&mut self, values: Vec<Option<String>>) -> Result<(), String> {
        let quote = if self.engine == Engine::MySql { quote_mysql } else { quote_ident };
        let names: Vec<String> = self.columns.iter().map(|c| quote(&c.name)).collect();
        let literals: Vec<String> = values
            .iter()
            .enumerate()
            .map(|(i, v)| literal(self.engine, v.as_deref(), self.numeric[i], self.binary[i]))
            .collect();
        let line = insert_into(&self.target, &names, &literals);
        self.out.write_all(line.as_bytes()).map_err(|e| e.to_string())
    }
}

/// Indices of `plans` with referenced tables first (a cycle is kept as is).
fn creation_order(plans: &[TablePlan]) -> Vec<usize> {
    let names: HashSet<&str> = plans.iter().map(|p| p.name.as_str()).collect();
    let mut order: Vec<usize> = Vec::new();
    let mut pending: Vec<usize> = (0..plans.len()).collect();
    while !pending.is_empty() {
        let placed: HashSet<&str> = order.iter().map(|&i| plans[i].name.as_str()).collect();
        let ready = pending
            .iter()
            .position(|&i| plans[i].depends.iter().all(|d| !names.contains(d.as_str()) || placed.contains(d.as_str())))
            .unwrap_or(0);
        order.push(pending.remove(ready));
    }
    order
}

/// Write a dump of `tables` (in `database`) to `path`; `progress` is called per table.
pub async fn dump(
    pool: &Pool,
    engine: Engine,
    tables: &[TableRef],
    schema: bool,
    data: bool,
    path: &std::path::Path,
    mut progress: impl FnMut(usize),
) -> Result<u64, String> {
    let mut plans = Vec::new();
    let mut structures = Vec::new();
    for t in tables {
        let structure = pool.structure(t).await?;
        let ddl = pool.create_ddl(t).await?;
        // The target of a dump is "the same table", so the plan is written for `t` itself.
        plans.push(plan_create(engine, t, &structure, ddl));
        structures.push(structure);
    }
    let order = creation_order(&plans);
    let file = std::fs::File::create(path).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    let mut out = BufWriter::new(file);
    let w = |out: &mut BufWriter<std::fs::File>, s: &str| out.write_all(s.as_bytes()).map_err(|e| e.to_string());
    let db = tables.first().map(|t| t.database.clone()).unwrap_or_default();
    w(&mut out, &format!("-- Nidoran dump of {db} ({}), {} tables\n\n", engine.label(), tables.len()))?;
    if engine == Engine::MySql {
        w(&mut out, "SET FOREIGN_KEY_CHECKS = 0;\n\n")?;
    }
    if schema {
        w(&mut out, "-- Tables\n")?;
        for &i in &order {
            for (phase, s) in &plans[i].statements {
                if *phase != Phase::AddForeignKeys {
                    w(&mut out, &format!("{s}\n"))?;
                }
            }
        }
        w(&mut out, "\n")?;
    }
    let mut rows = 0u64;
    if data {
        for (n, &i) in order.iter().enumerate() {
            let t = &tables[i];
            w(&mut out, &format!("-- Data: {}\n", t.display))?;
            let target = match engine {
                Engine::Postgres => crate::structure::relation(t, engine),
                Engine::MySql => quote_mysql(&t.name),
                _ => quote_ident(&t.name),
            };
            // Generated columns can't be inserted into; they're computed again on restore.
            let columns = &structures[i].columns;
            let insertable: Vec<String> = columns.iter().filter(|c| c.computed.trim().is_empty()).map(|c| c.name.clone()).collect();
            let only = (insertable.len() < columns.len()).then_some(insertable.as_slice());
            let mut sink = DumpSink { out: &mut out, engine, target: target.clone(), columns: Vec::new(), numeric: Vec::new(), binary: Vec::new() };
            rows += pool.export_rows(t, &[], None, only, &mut sink).await?;
            // Postgres sequences (serial and identity columns) carry on after the restored
            // rows, so the next insert doesn't collide with them.
            if engine == Engine::Postgres {
                let table_literal = literal(engine, Some(&target), false, false);
                for c in columns.iter().filter(|c| !c.identity.is_empty() || c.default.starts_with("nextval(")) {
                    let col = quote_ident(&c.name);
                    let col_literal = literal(engine, Some(&c.name), false, false);
                    w(
                        &mut out,
                        &format!(
                            "SELECT setval(pg_get_serial_sequence({table_literal}, {col_literal}), COALESCE(MAX({col}), 0) + 1, false) FROM {target};\n"
                        ),
                    )?;
                }
            }
            w(&mut out, "\n")?;
            progress(n + 1);
        }
    }
    if schema {
        let fks: Vec<&String> =
            order.iter().flat_map(|&i| plans[i].statements.iter().filter(|(p, _)| *p == Phase::AddForeignKeys).map(|(_, s)| s)).collect();
        if !fks.is_empty() {
            w(&mut out, "-- Foreign keys\n")?;
            for s in fks {
                w(&mut out, &format!("{s}\n"))?;
            }
        }
    }
    if engine == Engine::MySql {
        w(&mut out, "\nSET FOREIGN_KEY_CHECKS = 1;\n")?;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(rows)
}

#[cfg(feature = "desktop")]
async fn save_path(name: &str) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Save dump")
        .set_file_name(name)
        .add_filter("SQL", &["sql"])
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

#[component]
pub fn DumpDialog(conn: u64, database: String, on_close: EventHandler<()>, on_done: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let db = use_signal(|| database.clone());
    let mut picked = use_signal(HashSet::<String>::new);
    let mut schema = use_signal(|| true);
    let mut data = use_signal(|| true);
    let busy = use_signal(|| None::<String>);
    let result = use_signal(|| None::<Result<String, String>>);
    let mut restore_file = use_signal(|| None::<PathBuf>);

    let tables = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql())?;
        let list = pool.objects(&db()).await.ok()?;
        let tables: Vec<TableRef> = list.into_iter().filter(|o| o.kind == ObjectKind::Table).map(|o| o.table_ref(&db.peek())).collect();
        picked.set(tables.iter().map(|t| t.display.clone()).collect());
        Some(tables)
    });
    let session = state.sessions.read().get(&conn).map(|s| (s.config.engine, s.config.safety));
    let Some((engine, safety)) = session else { return rsx! {} };

    let start_dump = move || {
        let (mut busy, mut result) = (busy, result);
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        let chosen: Vec<TableRef> =
            tables.peek().clone().flatten().unwrap_or_default().into_iter().filter(|t| picked.peek().contains(&t.display)).collect();
        if chosen.is_empty() {
            return;
        }
        let (with_schema, with_data) = (*schema.peek(), *data.peek());
        let name = format!("{}.sql", db.peek());
        spawn(async move {
            let Some(path) = save_path(&name).await else { return };
            let total = chosen.len();
            busy.set(Some(format!("Dumping 0 of {total} tables…")));
            result.set(None);
            let out = dump(&pool, engine, &chosen, with_schema, with_data, &path, |n| busy.set(Some(format!("Dumping {n} of {total} tables…")))).await;
            busy.set(None);
            result.set(Some(out.map(|rows| format!("Saved {total} tables ({rows} rows) to {}", path.display()))));
        });
    };

    let run_restore = move || {
        let (mut busy, mut result, mut restore_file) = (busy, result, restore_file);
        let Some(path) = restore_file.peek().clone() else { return };
        restore_file.set(None);
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        let database = db.peek().clone();
        busy.set(Some("Restoring…".into()));
        result.set(None);
        spawn(async move {
            let outcome = async {
                let text = std::fs::read_to_string(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
                // One transaction where the engine allows it (MySQL commits on every CREATE).
                let script = format!("BEGIN;\n{text}\nCOMMIT;");
                let session = QuerySession::default();
                let id = RunId::default();
                let started = std::time::Instant::now();
                let out = pool.run_session(&session, &database, &script, &id, 1, safety == Safety::ReadOnly).await;
                if out.is_err() && session.in_transaction() {
                    let _ = pool.run_session(&session, &database, "ROLLBACK", &id, 1, false).await;
                }
                state.log_query(
                    conn,
                    crate::querylog::LogEntry {
                        database: database.clone(),
                        source: "Restore".into(),
                        sql: format!("-- {}", path.display()),
                        millis: started.elapsed().as_millis() as u64,
                        error: out.as_ref().err().map(|e| e.message.clone()),
                        ..Default::default()
                    },
                );
                let out = out.map_err(|e| {
                    let rolled = if engine == Engine::MySql { "statements before it stay applied" } else { "nothing was changed" };
                    // Line 0 is the added BEGIN, so the script's 0-based line is the file's 1-based one.
                    let line = e.line.filter(|l| *l > 0).map(|l| format!(" at line {l}")).unwrap_or_default();
                    format!("Failed{line}; {rolled}: {}", e.message)
                })?;
                Ok::<_, String>(format!("Ran {} statements ({} rows changed)", out.statements.saturating_sub(2), out.affected))
            }
            .await;
            busy.set(None);
            if outcome.is_ok() {
                on_done.call(());
            }
            result.set(Some(outcome));
        });
    };

    let all: Vec<TableRef> = tables().flatten().unwrap_or_default();
    let names: HashSet<String> = all.iter().map(|t| t.display.clone()).collect();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal dump",
            role: "dialog",
            aria_label: "Dump and restore",
            tabindex: -1,
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                Icon { icon: LdDatabaseBackup }
                span { class: "modal-title", "Dump and restore: {db}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            div { class: "section-label", "Dump to a .sql file" }
            div { class: "dump-options",
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: schema(),
                        onchange: move |e| schema.set(e.checked()),
                    }
                    "Tables (CREATE, indexes, foreign keys)"
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: data(),
                        onchange: move |e| data.set(e.checked()),
                    }
                    "Rows (INSERT)"
                }
            }
            div { class: "compare-pick-head",
                span { class: "muted", "{picked.read().len()} of {all.len()} tables" }
                button {
                    class: "link-btn",
                    onclick: move |_| picked.set(names.clone()),
                    "All"
                }
                button {
                    class: "link-btn",
                    onclick: move |_| picked.set(HashSet::new()),
                    "None"
                }
            }
            div { class: "compare-pick-list dump-tables",
                if tables().is_none() {
                    span { class: "muted", "Loading tables…" }
                }
                for t in all.iter() {
                    label { key: "{t.display}", class: "col-item",
                        input {
                            r#type: "checkbox",
                            checked: picked.read().contains(&t.display),
                            onchange: {
                                let name = t.display.clone();
                                move |_| {
                                    let mut set = picked.write();
                                    if !set.remove(&name) {
                                        set.insert(name.clone());
                                    }
                                }
                            },
                        }
                        span { class: "col-item-name", "{t.display}" }
                    }
                }
            }
            div { class: "actions",
                button {
                    class: "btn btn-primary",
                    disabled: busy().is_some() || picked.read().is_empty() || !(schema() || data()),
                    onclick: move |_| start_dump(),
                    "Save dump…"
                }
            }
            div { class: "section-label", "Restore from a .sql file" }
            p { class: "hint",
                "Runs every statement of the file in {db}. Postgres and SQLite run it in one transaction (all or nothing); MySQL commits at each CREATE."
            }
            div { class: "actions",
                FilePickerButton {
                    label: "Choose file…",
                    title: "Restore from SQL",
                    extensions: vec!["sql".to_string()],
                    input_id: "restore-file",
                    on_pick: move |p: PathBuf| restore_file.set(Some(p)),
                    on_error: move |e: String| {
                        let mut result = result;
                        result.set(Some(Err(e)));
                    },
                }
            }
            if let Some(p) = restore_file() {
                div { class: "alert warn dump-confirm",
                    span { "Run {p.display()} in {db}?" }
                    span { class: "spacer" }
                    button {
                        class: "btn",
                        onclick: move |_| restore_file.set(None),
                        "Cancel"
                    }
                    button {
                        class: "btn btn-danger-solid",
                        onclick: move |_| run_restore(),
                        "Restore"
                    }
                }
            }
            if let Some(m) = busy() {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "{m}"
                }
            }
            match result() {
                Some(Ok(m)) => rsx! {
                    div { class: "alert ok", "{m}" }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { class: "pre-wrap", "{e}" }
                    }
                },
                None => rsx! {},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{connect, ConnConfig};

    #[tokio::test]
    async fn dumps_and_restores_sqlite() {
        let dir = std::env::temp_dir();
        let src = dir.join(format!("nidoran-dump-src-{}.db", std::process::id()));
        let dst = dir.join(format!("nidoran-dump-dst-{}.db", std::process::id()));
        let file = dir.join(format!("nidoran-dump-{}.sql", std::process::id()));
        for p in [&src, &dst] {
            let _ = std::fs::remove_file(p);
            std::fs::File::create(p).unwrap();
        }
        let open = |p: &std::path::Path| ConnConfig { engine: Engine::Sqlite, database: p.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&open(&src)).await.unwrap();
        pool.run(
            "main",
            "CREATE TABLE child (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES parent(id), note TEXT); \
             CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT, raw BLOB); \
             CREATE INDEX child_parent ON child(parent); \
             INSERT INTO parent VALUES (1, 'it''s', x'00ff'); INSERT INTO child VALUES (10, 1, NULL);",
        )
        .await
        .unwrap();
        let tables: Vec<TableRef> =
            pool.objects("main").await.unwrap().into_iter().filter(|o| o.kind == ObjectKind::Table).map(|o| o.table_ref("main")).collect();
        let rows = dump(&pool, Engine::Sqlite, &tables, true, true, &file, |_| {}).await.unwrap();
        assert_eq!(rows, 2);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.find("CREATE TABLE parent").unwrap() < text.find("CREATE TABLE child").unwrap(), "{text}");
        // Not database-qualified, so a restore writes into the database it runs in.
        assert!(text.find("INSERT INTO \"parent\"").unwrap() < text.find("INSERT INTO \"child\"").unwrap(), "{text}");

        let (target, _, _) = connect(&open(&dst)).await.unwrap();
        let session = QuerySession::default();
        target.run_session(&session, "main", &format!("BEGIN;\n{text}\nCOMMIT;"), &RunId::default(), 1, false).await.unwrap();
        let out = target.run("main", "SELECT p.name, hex(p.raw), c.id FROM child c JOIN parent p ON p.id = c.parent").await.unwrap();
        assert_eq!(out.rows, [[Some("it's".to_string()), Some("00FF".to_string()), Some("10".to_string())]]);
        pool.close().await;
        target.close().await;
        for p in [&src, &dst, &file] {
            let _ = std::fs::remove_file(p);
        }
    }
}
