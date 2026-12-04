//! Saved row edits of a table tab, newest first, each with the statements that undo it:
//! changed cells get their old values back, new rows are deleted (by the key the database
//! reported) and deleted rows are inserted again (read in full before the save). Saves are
//! undone last first, in one transaction.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdHistory, LdLoaderCircle, LdUndo2, LdX},
    Icon,
};

use crate::{
    dataexport::insert_sql,
    db::{is_binary, is_numeric, literal_statements, CellValue, Column, Engine, RowChanges, RowUpdate, TableRef},
    rowedit::{CellEdit, RowKey},
};

/// One save of a table tab.
#[derive(Clone, PartialEq, Debug)]
pub struct SavedChange {
    /// Unix seconds.
    pub at: u64,
    /// e.g. "2 changes in 1 row, 1 deleted row"
    pub summary: String,
    /// What undoes it, or why it can't be undone.
    pub undo: Result<Vec<String>, String>,
    pub undone: bool,
}

/// "2 changes in 1 row, 1 new row, 1 deleted row"
pub fn summary(changes: &RowChanges) -> String {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let cells: usize = changes.updates.iter().map(|u| u.set.len()).sum();
    let mut parts = Vec::new();
    if cells > 0 {
        parts.push(format!("{cells} change{} in {} row{}", plural(cells), changes.updates.len(), plural(changes.updates.len())));
    }
    if !changes.inserts.is_empty() {
        parts.push(format!("{} new row{}", changes.inserts.len(), plural(changes.inserts.len())));
    }
    if !changes.deletes.is_empty() {
        parts.push(format!("{} deleted row{}", changes.deletes.len(), plural(changes.deletes.len())));
    }
    parts.join(", ")
}

/// Updates that put edited cells back: each sets the old values, on the row as it is
/// after the save (its new key values, if the key was edited). Edits to deleted rows are
/// left out, as the save leaves them out.
pub fn reverts(edits: &[CellEdit], deleted: &[RowKey], pk: &[String], columns: &[Column]) -> Vec<RowUpdate> {
    let type_of = |name: &str| columns.iter().find(|c| c.name == name).map(|c| c.data_type.clone()).unwrap_or_default();
    let mut out: Vec<(RowKey, RowUpdate)> = Vec::new();
    for e in edits.iter().filter(|e| !deleted.contains(&e.key)) {
        let value = CellValue { column: e.column.clone(), data_type: type_of(&e.column), value: e.old.clone() };
        match out.iter_mut().find(|(k, _)| *k == e.key) {
            Some((_, u)) => u.set.push(value),
            None => {
                let key = pk
                    .iter()
                    .zip(&e.key)
                    .map(|(c, v)| {
                        let now = edits.iter().find(|x| x.key == e.key && &x.column == c).map_or(v, |x| &x.new);
                        CellValue { column: c.clone(), data_type: type_of(c), value: now.clone() }
                    })
                    .collect();
                out.push((e.key.clone(), RowUpdate { key, set: vec![value] }));
            }
        }
    }
    out.into_iter().map(|(_, u)| u).collect()
}

/// The statements that undo a save of `table`: insert `deleted` rows again (columns and
/// whole values, as `Pool::export_rows` read them), delete the new rows by their `inserted`
/// keys (on `pk`), then run `reverts`. Fails if a new row's key is unknown.
pub fn undo_statements(
    engine: Engine,
    table: &TableRef,
    reverts: Vec<RowUpdate>,
    deleted: &[(Vec<Column>, Vec<Option<String>>)],
    inserted: &[Option<Vec<Option<String>>>],
    pk: &[String],
) -> Result<Vec<String>, String> {
    if inserted.iter().any(Option::is_none) {
        return Err("The database didn't report a new row's key, so undo couldn't find it again.".into());
    }
    let mut out: Vec<String> = deleted
        .iter()
        .map(|(cols, values)| {
            let numeric: Vec<bool> = cols.iter().map(|c| is_numeric(engine, &c.data_type)).collect();
            let binary: Vec<bool> = cols.iter().map(|c| is_binary(&c.data_type)).collect();
            insert_sql(engine, table, cols, &numeric, &binary, values).trim_end().trim_end_matches(';').to_string()
        })
        .collect();
    let deletes = inserted
        .iter()
        .flatten()
        .map(|key| pk.iter().zip(key).map(|(c, v)| CellValue { column: c.clone(), data_type: String::new(), value: v.clone() }).collect())
        .collect();
    out.extend(literal_statements(engine, table, &RowChanges { deletes, ..Default::default() }));
    out.extend(literal_statements(engine, table, &RowChanges { updates: reverts, ..Default::default() }));
    Ok(out)
}

fn ago(at: u64) -> String {
    let secs = crate::querylog::now().saturating_sub(at);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        _ => format!("{} h ago", secs / 3600),
    }
}

/// The tab's saves, newest first, with Undo on the latest one not yet undone.
#[component]
pub fn SavesMenu(saves: Vec<SavedChange>, on_undo: EventHandler<usize>) -> Element {
    let mut open = use_signal(|| false);
    // Only the newest save still in effect can be undone; older ones follow in turn.
    let next = saves.iter().position(|s| !s.undone);
    rsx! {
        div { class: "guide",
            button {
                class: if open() { "btn on" } else { "btn" },
                title: "Saves made in this tab, and undoing them",
                onclick: move |_| open.toggle(),
                Icon { icon: LdHistory }
                "Saves"
            }
            if open() {
                div {
                    class: "guide-backdrop",
                    onclick: move |_| open.set(false),
                }
                div {
                    class: "guide-pop saves-pop",
                    role: "dialog",
                    aria_label: "Saved changes",
                    div { class: "guide-head",
                        span { class: "section-label", "Saved in this tab · newest first" }
                    }
                    for (i, s) in saves.into_iter().enumerate() {
                        div {
                            key: "{i}",
                            class: if s.undone { "save-item undone" } else { "save-item" },
                            div { class: "save-text",
                                span { "{s.summary}" }
                                span { class: "muted num",
                                    "{ago(s.at)}"
                                    if s.undone {
                                        " · undone"
                                    }
                                }
                                if let Err(why) = &s.undo {
                                    span { class: "muted save-why", "{why}" }
                                }
                            }
                            if Some(i) == next && s.undo.is_ok() {
                                button {
                                    class: "btn",
                                    onclick: move |_| {
                                        open.set(false);
                                        on_undo.call(i);
                                    },
                                    Icon { icon: LdUndo2 }
                                    "Undo…"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Confirmation before undoing a save, showing the statements.
#[component]
pub fn UndoSaveDialog(
    change: SavedChange,
    running: bool,
    error: Option<String>,
    on_run: EventHandler<()>,
    on_cancel: EventHandler<()>,
) -> Element {
    let text = change.undo.clone().unwrap_or_default().iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n\n");
    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| {
                if !running {
                    on_cancel.call(());
                }
            },
        }
        div {
            class: "modal",
            role: "dialog",
            aria_label: "Undo save",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape && !running {
                    on_cancel.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Undo save: {change.summary}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    disabled: running,
                    onclick: move |_| on_cancel.call(()),
                    Icon { icon: LdX }
                }
            }
            p { class: "hint",
                "Runs in one transaction; if a row was changed or removed since, nothing is undone."
            }
            pre { class: "sql-preview", "{text}" }
            if let Some(e) = error {
                div { class: "alert err",
                    Icon { icon: LdCircleAlert }
                    span { class: "pre-wrap", "{e}" }
                }
            }
            div { class: "actions",
                button {
                    class: "btn",
                    disabled: running,
                    onclick: move |_| on_cancel.call(()),
                    "Cancel"
                }
                button {
                    class: "btn btn-primary",
                    disabled: running,
                    onclick: move |_| on_run.call(()),
                    if running {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                    } else {
                        Icon { icon: LdUndo2 }
                    }
                    "Undo save"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{InsertValue, NewValue, RowInsert, RowSink};

    struct Rows(Vec<Column>, Vec<Vec<Option<String>>>);
    impl RowSink for Rows {
        fn columns(&mut self, c: &[Column]) -> Result<(), String> {
            self.0 = c.to_vec();
            Ok(())
        }
        fn row(&mut self, v: Vec<Option<String>>) -> Result<(), String> {
            self.1.push(v);
            Ok(())
        }
    }

    #[tokio::test]
    async fn undoes_a_save() {
        let path = std::env::temp_dir().join(format!("nidoran-undo-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, raw BLOB); INSERT INTO t VALUES (1, 'a', x'00ff'), (2, 'b', NULL), (3, 'c', NULL)")
            .await
            .unwrap();
        let t = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let all = |pool: crate::db::Pool, t: TableRef| async move {
            let mut rows = Rows(Vec::new(), Vec::new());
            pool.export_rows(&t, &[], None, None, &mut rows).await.unwrap();
            rows
        };
        let before = all(pool.clone(), t.clone()).await;
        let columns = before.0.clone();
        let pk = vec!["id".to_string()];
        let cell = |c: &str, v: &str| CellValue { column: c.into(), data_type: String::new(), value: Some(v.into()) };

        // Edit row 2 (name, and its key), add a row, delete row 1.
        let edits = vec![
            CellEdit { key: vec![Some("2".into())], column: "name".into(), old: Some("b".into()), new: Some("B".into()) },
            CellEdit { key: vec![Some("2".into())], column: "id".into(), old: Some("2".into()), new: Some("20".into()) },
        ];
        let changes = RowChanges {
            updates: vec![RowUpdate { key: vec![cell("id", "2")], set: vec![cell("name", "B"), cell("id", "20")] }],
            inserts: vec![RowInsert {
                values: vec![
                    InsertValue { column: "id".into(), data_type: String::new(), value: NewValue::Default },
                    InsertValue { column: "name".into(), data_type: String::new(), value: NewValue::Value(Some("new".into())) },
                ],
                copy_of: None,
            }],
            deletes: vec![vec![cell("id", "1")]],
        };
        let mut gone = Rows(Vec::new(), Vec::new());
        let one = [crate::db::Filter { column: "id".into(), op: crate::db::FilterOp::Eq, values: vec!["1".into()] }];
        pool.export_rows(&t, &one, None, None, &mut gone).await.unwrap();
        let inserted = pool.save_rows(&t, &changes, &pk).await.unwrap();
        assert_eq!(inserted, [Some(vec![Some("21".to_string())])], "SQLite returns the new key");

        let undo = undo_statements(
            Engine::Sqlite,
            &t,
            reverts(&edits, &[], &pk, &columns),
            &[(gone.0.clone(), gone.1[0].clone())],
            &inserted,
            &pk,
        )
        .unwrap();
        pool.apply_sql("main", &undo).await.unwrap();
        let after = all(pool.clone(), t.clone()).await;
        let mut sorted = after.1.clone();
        sorted.sort();
        assert_eq!(sorted, before.1, "{undo:?}");
        // Running it again fails as a whole: the rows aren't there to change.
        assert!(pool.apply_sql("main", &undo).await.is_err());
        assert_eq!(all(pool.clone(), t.clone()).await.1.len(), 3);
        assert!(undo_statements(Engine::Sqlite, &t, Vec::new(), &[], &[None], &pk).is_err());
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
