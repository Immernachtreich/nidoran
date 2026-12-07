//! Editing table rows in place: pending cell edits (kept in memory until saved), the
//! in-cell editor, and the save preview.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdSave, LdUndo2, LdX},
    Icon,
};

use crate::{
    db::{save_preview, CellValue, Column, Engine, InsertValue, NewValue, RowChanges, RowInsert, RowUpdate, TableRef},
    sql,
};

/// Primary-key values identifying a row (as text, None = NULL).
pub type RowKey = Vec<Option<String>>;

/// One changed cell. `old` is the value loaded from the database.
#[derive(Clone, PartialEq, Debug)]
pub struct CellEdit {
    pub key: RowKey,
    pub column: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// The pending edit of a cell, if any.
pub fn find<'a>(edits: &'a [CellEdit], key: &RowKey, column: &str) -> Option<&'a CellEdit> {
    edits.iter().find(|e| &e.key == key && e.column == column)
}

/// Record `new` for a cell. Setting it back to the loaded value drops the edit.
pub fn record(edits: &mut Vec<CellEdit>, key: RowKey, column: &str, loaded: Option<String>, new: Option<String>) {
    match edits.iter().position(|e| e.key == key && e.column == column) {
        Some(i) if edits[i].old == new => {
            edits.remove(i);
        }
        Some(i) => edits[i].new = new,
        None if loaded != new => edits.push(CellEdit { key, column: column.into(), old: loaded, new }),
        None => {}
    }
}

/// One UPDATE per edited row, in the order rows were first edited.
pub fn updates(edits: &[CellEdit], pk: &[String], columns: &[Column]) -> Vec<RowUpdate> {
    let type_of = |name: &str| columns.iter().find(|c| c.name == name).map(|c| c.data_type.clone()).unwrap_or_default();
    let mut out: Vec<(RowKey, RowUpdate)> = Vec::new();
    for e in edits {
        let value = CellValue { column: e.column.clone(), data_type: type_of(&e.column), value: e.new.clone() };
        match out.iter_mut().find(|(k, _)| *k == e.key) {
            Some((_, u)) => u.set.push(value),
            None => {
                let key = pk
                    .iter()
                    .zip(&e.key)
                    .map(|(c, v)| CellValue { column: c.clone(), data_type: type_of(c), value: v.clone() })
                    .collect();
                out.push((e.key.clone(), RowUpdate { key, set: vec![value] }));
            }
        }
    }
    out.into_iter().map(|(_, u)| u).collect()
}

/// A row added in the grid (blank, or a copy of `copy_of`), not yet in the database.
#[derive(Clone, PartialEq, Debug)]
pub struct NewRow {
    /// Local id, for keys and editing.
    pub id: u64,
    /// Shown right below this row; at the top when None or not on screen.
    pub anchor: Option<RowKey>,
    pub copy_of: Option<RowKey>,
    /// Per grid column.
    pub values: Vec<NewValue>,
    /// What the copied row showed per column, for `NewValue::Copy` cells.
    pub copied: Vec<Option<String>>,
}

impl NewRow {
    /// Text a cell shows: None for NULL, `DEFAULT` marked separately by the caller.
    pub fn text(&self, ci: usize) -> Option<String> {
        match self.values.get(ci) {
            Some(NewValue::Value(v)) => v.clone(),
            Some(NewValue::Copy) => self.copied.get(ci).cloned().flatten(),
            _ => None,
        }
    }
}

/// A copy of a loaded row: primary key columns get their default (a copied key would
/// clash), edited cells take the edited value, the rest copy from the row in SQL.
pub fn copy_row(id: u64, key: RowKey, row: &[Option<String>], edits: &[CellEdit], pk: &[String], columns: &[Column]) -> NewRow {
    let values = columns
        .iter()
        .map(|c| match find(edits, &key, &c.name) {
            _ if pk.contains(&c.name) => NewValue::Default,
            Some(e) => NewValue::Value(e.new.clone()),
            None => NewValue::Copy,
        })
        .collect();
    NewRow { id, anchor: Some(key.clone()), copy_of: Some(key), values, copied: row.to_vec() }
}

/// One INSERT per new row.
pub fn inserts(rows: &[NewRow], pk: Option<&[String]>, columns: &[Column]) -> Vec<RowInsert> {
    let type_of = |name: &str| columns.iter().find(|c| c.name == name).map(|c| c.data_type.clone()).unwrap_or_default();
    rows.iter()
        .map(|r| RowInsert {
            values: columns
                .iter()
                .zip(&r.values)
                .map(|(c, v)| InsertValue { column: c.name.clone(), data_type: c.data_type.clone(), value: v.clone() })
                .collect(),
            copy_of: r.copy_of.as_ref().zip(pk).map(|(key, pk)| {
                pk.iter()
                    .zip(key)
                    .map(|(c, v)| CellValue { column: c.clone(), data_type: type_of(c), value: v.clone() })
                    .collect()
            }),
        })
        .collect()
}

/// Text input shown in a cell while editing it. Enter or leaving the cell keeps the
/// value; Escape drops it.
#[component]
pub fn CellEditor(
    initial: Option<String>,
    on_commit: EventHandler<Option<String>>,
    on_cancel: EventHandler<()>,
    /// New rows only: leave the column to its default.
    on_default: Option<EventHandler<()>>,
) -> Element {
    let mut text = use_signal(|| initial.clone().unwrap_or_default());
    let mut typed = use_signal(|| false);
    // Set once the edit ends, so the blur that follows doesn't commit again.
    let mut done = use_signal(|| false);
    let initial_value = initial.clone();
    let mut finish = move |value: Option<String>| {
        if !done() {
            done.set(true);
            on_commit.call(value);
        }
    };
    // Untouched input keeps a NULL as NULL instead of turning it into ''.
    let current = move || if typed() { Some(text()) } else { initial_value.clone() };

    rsx! {
        div { class: "cell-editor",
            input {
                r#type: "text",
                value: "{text}",
                placeholder: if initial.is_none() { "NULL" } else { "" },
                spellcheck: false,
                autocomplete: "off",
                autocapitalize: "off",
                onmounted: move |e| async move {
                    let _ = e.set_focus(true).await;
                },
                oninput: move |e| {
                    text.set(e.value());
                    typed.set(true);
                },
                onkeydown: {
                    let current = current.clone();
                    move |e: KeyboardEvent| match e.key() {
                        Key::Enter => {
                            e.prevent_default();
                            finish(current());
                        }
                        Key::Escape => {
                            e.stop_propagation();
                            done.set(true);
                            on_cancel.call(());
                        }
                        _ => {}
                    }
                },
                onblur: move |_| finish(current()),
            }
            button {
                class: "null-btn",
                title: "Set to NULL",
                // Before the input's blur, so this wins.
                onmousedown: move |e| {
                    e.prevent_default();
                    finish(None);
                },
                "NULL"
            }
            if let Some(on_default) = on_default {
                button {
                    class: "null-btn",
                    title: "Use the column default",
                    onmousedown: move |e| {
                        e.prevent_default();
                        if !done() {
                            done.set(true);
                            on_default.call(());
                        }
                    },
                    "DEFAULT"
                }
            }
        }
    }
}

/// What the save dialog is doing.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SaveState {
    pub running: bool,
    pub error: Option<String>,
}

/// Everything pending, as statements to run. Edits to rows marked for deletion are dropped.
pub fn changes(
    edits: &[CellEdit],
    new_rows: &[NewRow],
    deleted: &[RowKey],
    pk: Option<&[String]>,
    columns: &[Column],
) -> RowChanges {
    let pk_names = pk.unwrap_or_default();
    let kept: Vec<CellEdit> = edits.iter().filter(|e| !deleted.contains(&e.key)).cloned().collect();
    let type_of = |name: &str| columns.iter().find(|c| c.name == name).map(|c| c.data_type.clone()).unwrap_or_default();
    RowChanges {
        updates: updates(&kept, pk_names, columns),
        inserts: inserts(new_rows, pk, columns),
        deletes: deleted
            .iter()
            .map(|key| {
                pk_names
                    .iter()
                    .zip(key)
                    .map(|(c, v)| CellValue { column: c.clone(), data_type: type_of(c), value: v.clone() })
                    .collect()
            })
            .collect(),
    }
}

/// Preview of the statements about to run, with Save, Cancel (keep editing) and Undo (drop everything).
#[component]
pub fn SaveDialog(
    engine: Engine,
    table: TableRef,
    changes: RowChanges,
    state: SaveState,
    on_save: EventHandler<()>,
    on_cancel: EventHandler<()>,
    on_undo: EventHandler<()>,
) -> Element {
    let text = save_preview(engine, &table, &changes);
    let RowChanges { updates, inserts, deletes } = &changes;
    let cells: usize = updates.iter().map(|u| u.set.len()).sum();
    let mut parts = Vec::new();
    if cells > 0 {
        parts.push(format!("{cells} change{} in {} row{}", plural(cells), updates.len(), plural(updates.len())));
    }
    if !inserts.is_empty() {
        parts.push(format!("{} new row{}", inserts.len(), plural(inserts.len())));
    }
    if !deletes.is_empty() {
        parts.push(format!("{} deleted row{}", deletes.len(), plural(deletes.len())));
    }
    let title = format!("Save {}", parts.join(", "));
    let running = state.running;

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
            aria_label: "Save changes",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            // Enter saves; on a focused button it presses that button instead.
            onkeydown: move |e| match e.key() {
                Key::Escape if !running => on_cancel.call(()),
                Key::Enter if !running => {
                    e.prevent_default();
                    on_save.call(());
                }
                _ => {}
            },
            div { class: "guide-head", onkeydown: |e| e.stop_propagation(),
                span { class: "modal-title", "{title}" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    disabled: running,
                    onclick: move |_| on_cancel.call(()),
                    Icon { icon: LdX }
                }
            }
            pre { class: "sql-preview",
                for t in sql::tokenize(&text) {
                    span { class: t.kind.class(), "{&text[t.start..t.end]}" }
                }
            }
            p { class: "hint modal-hint",
                "Runs in one transaction. If any statement fails or a row no longer matches, nothing is saved."
            }
            if let Some(e) = &state.error {
                div { class: "alert err",
                    Icon { icon: LdCircleAlert }
                    span { class: "pre-wrap", "{e}" }
                }
            }
            div { class: "actions", onkeydown: |e| e.stop_propagation(),
                button {
                    class: "btn btn-danger",
                    disabled: running,
                    title: "Discard every pending edit, new row and delete",
                    onclick: move |_| on_undo.call(()),
                    Icon { icon: LdUndo2 }
                    "Undo changes"
                }
                span { class: "spacer" }
                button {
                    class: "btn",
                    disabled: running,
                    onclick: move |_| on_cancel.call(()),
                    "Cancel"
                }
                button {
                    class: "btn btn-primary",
                    disabled: running,
                    title: "Save (Enter)",
                    onclick: move |_| on_save.call(()),
                    if running {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Saving…"
                    } else {
                        Icon { icon: LdSave }
                        "Save"
                    }
                }
            }
        }
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_groups_edits() {
        let key = |id: &str| vec![Some(id.to_string())];
        let mut edits = Vec::new();
        record(&mut edits, key("1"), "name", Some("a".into()), Some("b".into()));
        record(&mut edits, key("2"), "name", None, Some("c".into()));
        record(&mut edits, key("1"), "note", Some("x".into()), None);
        // Editing again keeps the loaded value as `old`.
        record(&mut edits, key("1"), "name", Some("b".into()), Some("z".into()));
        assert_eq!(find(&edits, &key("1"), "name").map(|e| (e.old.clone(), e.new.clone())), Some((Some("a".into()), Some("z".into()))));
        // Back to the loaded value: no longer an edit.
        record(&mut edits, key("2"), "name", Some("c".into()), None);
        assert!(find(&edits, &key("2"), "name").is_none());
        // Unchanged value: nothing recorded.
        record(&mut edits, key("3"), "name", Some("q".into()), Some("q".into()));
        assert_eq!(edits.len(), 2);

        let columns = [
            Column { name: "id".into(), data_type: "integer".into() },
            Column { name: "name".into(), data_type: "text".into() },
            Column { name: "note".into(), data_type: "text".into() },
        ];
        // A copy: key left to its default, edited cell carried over, the rest copied in SQL.
        let copy = copy_row(7, key("1"), &[Some("1".into()), Some("a".into()), Some("x".into())], &edits, &["id".into()], &columns);
        assert_eq!(copy.values, [NewValue::Default, NewValue::Value(Some("z".into())), NewValue::Value(None)]);
        assert_eq!((copy.text(1), copy.text(2)), (Some("z".into()), None));
        let ins = inserts(&[copy], Some(&["id".into()]), &columns);
        assert_eq!(ins[0].copy_of.as_ref().map(|k| k[0].data_type.as_str()), Some("integer"));

        // Deleting row 1 drops its edits from the save.
        let all = changes(&edits, &[], &[key("1")], Some(&["id".into()]), &columns);
        assert!(all.updates.is_empty());
        assert_eq!(all.deletes, [vec![CellValue { column: "id".into(), data_type: "integer".into(), value: Some("1".into()) }]]);

        let ups = updates(&edits, &["id".into()], &columns);
        assert_eq!(ups.len(), 1);
        assert_eq!(ups[0].key[0].data_type, "integer");
        assert_eq!(ups[0].set.iter().map(|c| c.column.as_str()).collect::<Vec<_>>(), ["name", "note"]);
    }
}
