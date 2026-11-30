//! Main area for open tables: a tab bar, and per tab a grid of rows loaded a page at a time.
//! Every tab stays mounted (hidden when inactive) so switching keeps its rows and scroll.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use dioxus::{html::input_data::MouseButton, prelude::*};
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCalendarDays,
        LdBraces, LdGroup, LdSigma, LdArrowDown, LdArrowUp, LdArrowUpRight, LdChevronDown, LdChevronLeft, LdChevronRight, LdCircleAlert, LdCircleHelp, LdCopy, LdColumns3, LdEye, LdEyeOff, LdFilterX, LdLoaderCircle,
        LdPanelLeftClose, LdPanelLeftOpen, LdCopyPlus, LdDownload, LdPlus, LdRedo2, LdTrash2, LdUndo2, LdRefreshCw, LdSave, LdSquareTerminal, LdTable, LdTableProperties, LdX,
    },
    Icon,
};

use crate::structure::ForeignKey;
use crate::results::ResultGrid;
use crate::{
    datepicker::{is_date_type, DatePicker},
    app::{AppState, SearchBox, Session},
    db::{editable, is_numeric, parse_filter, Agg, Column, Filter, Sort, TableRef, FILTER_HELP},
    dataexport::ExportDataDialog,
    json::{looks_like_json, JsonCell, JsonDoc},
    db::{save_preview, NewValue},
    querylog::LogEntry,
    rowedit::{changes, copy_row, find, record, CellEdit, CellEditor, NewRow, RowKey, SaveDialog, SaveState},
    sql,
};

#[component]
pub fn TableView(id: u64, conn: u64, table: TableRef, filter: Vec<(String, String)>, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let columns = use_signal(Vec::<Column>::new);
    let rows = use_signal(Vec::<Vec<Option<String>>>::new);
    let has_more = use_signal(|| false);
    let error = use_signal(|| None::<String>);
    let loading = use_signal(|| true);
    // What is typed under each column header, by column name…
    // Both start from the filters the tab opened with (e.g. following a foreign key).
    let mut filter_text = use_signal(|| filter.iter().cloned().collect::<HashMap<_, _>>());
    // …and what the rows are filtered by: a copy taken when Enter is pressed.
    let applied = use_signal(|| filter.iter().cloned().collect::<HashMap<_, _>>());
    // Bumped per request; a response is applied only if no newer request started.
    let request = use_signal(|| 0u64);
    // Row order, and the column whose header menu is open.
    let mut sort = use_signal(|| None::<Sort>);
    let mut menu = use_signal(|| None::<usize>);
    // Column whose date picker is open.
    let mut date_pick = use_signal(|| None::<usize>);
    // Cell edits not yet saved, the cell being edited (row, column index), and the save dialog.
    let mut edits = use_signal(Vec::<CellEdit>::new);
    let mut editing = use_signal(|| None::<(usize, usize)>);
    let mut saving = use_signal(|| None::<SaveState>);
    // Rows added or copied in the grid, not yet inserted; the new-row cell being edited (row id, column).
    let mut new_rows = use_signal(Vec::<NewRow>::new);
    let mut editing_new = use_signal(|| None::<(u64, usize)>);
    let next_new = use_signal(|| 1u64);
    // Loaded rows marked for deletion, by primary key.
    let mut deleted = use_signal(Vec::<RowKey>::new);
    // Undo/redo stacks of unsaved changes, and the state they were last at.
    let mut history = use_signal(Vec::<Pending>::new);
    let mut future = use_signal(Vec::<Pending>::new);
    let mut last = use_signal(Pending::default);
    // Set while undo/redo/save writes the state, so that write isn't recorded as a new step.
    let mut replaying = use_signal(|| false);
    let mut exporting = use_signal(|| false);
    // Grouped view under the grid: columns grouped by, aggregates (kind, column), and the
    // panel's share of the tab's height while dragging its divider (top, height of the tab).
    let mut group = use_signal(Vec::<String>::new);
    let mut aggs = use_signal(Vec::<(Agg, String)>::new);
    let mut split = use_signal(|| 0.4);
    let mut splitting = use_signal(|| None::<(f64, f64)>);
    let mut view_el = use_signal(|| None::<std::rc::Rc<MountedData>>);

    // Fetch the first page (append = false) or the next one (append = true).
    // Held in a signal so `load` captures only Copy handles and can be reused freely.
    // A tab's table never changes (tabs are keyed by id).
    let source = use_signal(|| table.clone());
    // Primary key columns: rows can only be edited when they can be told apart.
    // Foreign keys, for the cell buttons that open the referenced row; read in the same fetch.
    let mut foreign_keys = use_signal(Vec::<ForeignKey>::new);
    let primary_key = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).map(|s| s.pool.clone())?;
        let table = source.peek().clone();
        let s = pool.structure(&table).await.ok()?;
        foreign_keys.set(s.foreign_keys);
        Some(s.primary_key).filter(|pk| !pk.is_empty())
    });
    let load = move |append: bool| {
        let (mut columns, mut rows, mut has_more, mut error, mut loading, mut request, mut editing) =
            (columns, rows, has_more, error, loading, request, editing);
        // Row indices change on reload; pending edits are keyed by primary key and survive it.
        if !append {
            editing.set(None);
        }
        let table = source.peek().clone();
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else {
            return;
        };
        let filters: Vec<Filter> =
            applied.peek().iter().filter_map(|(col, input)| parse_filter(col, input)).collect();
        let sort = sort.peek().clone();
        let offset = if append { rows.peek().len() } else { 0 };
        let id = *request.peek() + 1;
        request.set(id);
        loading.set(true);
        spawn(async move {
            let result = pool.page(&table, offset, &filters, sort.as_ref()).await;
            if *request.peek() != id {
                return;
            }
            loading.set(false);
            match result {
                Ok(page) => {
                    error.set(None);
                    columns.set(page.columns);
                    if append {
                        rows.write().extend(page.rows);
                    } else {
                        rows.set(page.rows);
                    }
                    has_more.set(page.has_more);
                }
                Err(e) => {
                    error.set(Some(e));
                    if !append {
                        rows.set(Vec::new());
                        has_more.set(false);
                    }
                }
            }
        });
    };

    // First page once the tab opens. Reads nothing reactive, so it runs once.
    use_effect(move || load(false));

    // Filters take effect only on Enter (or Escape / clear), never while typing.
    let apply = move || {
        let mut applied = applied;
        applied.set(filter_text.peek().clone());
        load(false);
    };

    // Columns hidden from the grid (still fetched), and the column flashing after a jump.
    let hidden = use_signal(HashSet::<String>::new);
    let flash = use_signal(|| None::<String>);
    // Unique per tab, for the DOM ids used to scroll to a column.
    let grid_id = use_hook(|| NEXT_GRID_ID.fetch_add(1, Ordering::Relaxed));

    // Show a column if hidden, scroll it into view and highlight it for a second.
    let focus_column = move |name: String| {
        let (mut hidden, mut flash) = (hidden, flash);
        let Some(index) = columns.peek().iter().position(|c| c.name == name) else { return };
        hidden.write().remove(&name);
        flash.set(Some(name.clone()));
        let id = format!("g{grid_id}-c{index}");
        spawn(async move {
            // The timeout lets a just-unhidden column render before scrolling to it.
            let _ = document::eval(&format!(
                "setTimeout(() => document.getElementById({id:?})?.scrollIntoView({{block: 'nearest', inline: 'center', behavior: 'smooth'}}), 30)"
            ));
            tokio::time::sleep(FLASH).await;
            if flash.peek().as_deref() == Some(name.as_str()) {
                flash.set(None);
            }
        });
    };

    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let shown: Vec<bool> = columns.read().iter().map(|c| !hidden.read().contains(&c.name)).collect();
    let flash_index = flash.read().as_ref().and_then(|f| columns.read().iter().position(|c| &c.name == f));
    let cell_class = move |index: usize, null: bool| match (null, flash_index == Some(index)) {
        (true, true) => "null flash",
        (true, false) => "null",
        (false, true) => "flash",
        (false, false) => "",
    };
    let mut panel_open = state.columns_panel_open;
    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    let pk: Option<Vec<String>> = primary_key.read().clone().flatten();
    // Where each primary key column sits in the grid; None makes the table read-only.
    let pk_index: Option<Vec<usize>> = pk.as_ref().and_then(|pk| {
        pk.iter().map(|name| columns.read().iter().position(|c| &c.name == name)).collect()
    });
    let keys: Vec<Option<RowKey>> = rows
        .read()
        .iter()
        .map(|r| pk_index.as_ref().map(|idx| idx.iter().map(|&j| r.get(j).cloned().flatten()).collect()))
        .collect();
    let pending = edits.read().clone();
    let added = new_rows.read().clone();
    let doomed = deleted.read().clone();
    let change_count = pending.len() + added.len() + doomed.len();
    let read_only = primary_key.read().is_some() && pk_index.is_none();

    // Grid order: new rows without a visible anchor on top, copies right below their source.
    enum Line {
        Loaded(usize),
        New(usize),
    }
    let mut lines: Vec<Line> = Vec::new();
    let on_screen = |anchor: &Option<RowKey>| anchor.as_ref().is_some_and(|a| keys.iter().any(|k| k.as_ref() == Some(a)));
    lines.extend(added.iter().enumerate().filter(|(_, r)| !on_screen(&r.anchor)).map(|(n, _)| Line::New(n)));
    for (i, key) in keys.iter().enumerate() {
        lines.push(Line::Loaded(i));
        if let Some(key) = key {
            lines.extend(
                added.iter().enumerate().filter(|(_, r)| r.anchor.as_ref() == Some(key)).map(|(n, _)| Line::New(n)),
            );
        }
    }

    // Primary key of loaded row `i`, read fresh so `copy` stays Copy.
    let keys_of = move |i: usize| -> Option<Option<RowKey>> {
        let pk = primary_key.peek().clone().flatten()?;
        let cols = columns.peek();
        let idx: Option<Vec<usize>> = pk.iter().map(|n| cols.iter().position(|c| &c.name == n)).collect();
        let row = rows.peek().get(i).cloned()?;
        Some(idx.map(|idx| idx.iter().map(|&j| row.get(j).cloned().flatten()).collect()))
    };
    let add_row = move || {
        let (mut new_rows, mut next_new) = (new_rows, next_new);
        let id = next_new();
        next_new += 1;
        let values = vec![NewValue::Default; columns.peek().len()];
        new_rows.write().push(NewRow { id, anchor: None, copy_of: None, values, copied: Vec::new() });
        let _ = document::eval(&format!(
            "document.getElementById('grid-{grid_id}')?.closest('.grid-wrap')?.scrollTo({{top: 0}})"
        ));
    };
    let copy = move |i: usize| {
        let (mut new_rows, mut next_new) = (new_rows, next_new);
        let (Some(Some(key)), Some(pk)) = (keys_of(i), primary_key.peek().clone().flatten()) else { return };
        let Some(row) = rows.peek().get(i).cloned() else { return };
        let id = next_new();
        next_new += 1;
        new_rows.write().push(copy_row(id, key, &row, &edits.peek(), &pk, &columns.peek()));
    };

    let toggle_delete = move |i: usize| {
        let mut deleted = deleted;
        let Some(Some(key)) = keys_of(i) else { return };
        let mut list = deleted.write();
        match list.iter().position(|k| *k == key) {
            Some(at) => {
                list.remove(at);
            }
            None => list.push(key),
        }
    };

    let open_save = move || {
        let mut saving = saving;
        if !edits.peek().is_empty() || !new_rows.peek().is_empty() || !deleted.peek().is_empty() {
            saving.set(Some(SaveState::default()));
        }
    };
    let save = move || {
        let (mut saving, mut edits, mut new_rows, mut deleted) = (saving, edits, new_rows, deleted);
        let pk = primary_key.peek().clone().flatten();
        let Some((pool, engine)) = state.sessions.peek().get(&conn).map(|s| (s.pool.clone(), s.config.engine)) else { return };
        let all = changes(&edits.peek(), &new_rows.peek(), &deleted.peek(), pk.as_deref(), &columns.peek());
        let table = source.peek().clone();
        saving.set(Some(SaveState { running: true, error: None }));
        spawn(async move {
            let started = std::time::Instant::now();
            let result = pool.save_rows(&table, &all).await;
            let affected = (all.updates.len() + all.inserts.len() + all.deletes.len()) as u64;
            let entry = LogEntry {
                database: table.database.clone(),
                source: "Row edit".into(),
                sql: save_preview(engine, &table, &all),
                millis: started.elapsed().as_millis() as u64,
                affected: result.is_ok().then_some(affected),
                error: result.as_ref().err().cloned(),
                ..Default::default()
            };
            state.log_query(conn, entry);
            match result {
                Ok(()) => {
                    // Saved changes are in the database now; undo can't take them back.
                    let (mut history, mut future, mut replaying) = (history, future, replaying);
                    history.write().clear();
                    future.write().clear();
                    replaying.set(true);
                    edits.set(Vec::new());
                    new_rows.set(Vec::new());
                    deleted.set(Vec::new());
                    saving.set(None);
                    load(false);
                }
                Err(e) => saving.set(Some(SaveState { running: false, error: Some(e) })),
            }
        });
    };
    // Ctrl+S (from the app-wide shortcut script) opens the save preview of the active tab.
    let mut seen = use_signal(|| *state.save_request.peek());
    use_effect(move || {
        let n = (state.save_request)();
        if n != *seen.peek() {
            seen.set(n);
            if *state.active_tab.peek() == Some(id) && !*state.form_open.peek() {
                open_save();
            }
        }
    });

    // Undo/redo of unsaved changes. Every change to edits/new rows/deletes is recorded by
    // watching them, so each action (and anything that changes several at once) is one step.
    use_effect(move || {
        let now = Pending { edits: edits.read().clone(), new_rows: new_rows.read().clone(), deleted: deleted.read().clone() };
        let before = last.peek().clone();
        if now == before {
            return;
        }
        if *replaying.peek() {
            replaying.set(false);
        } else {
            let mut h = history.write();
            h.push(before);
            if h.len() > UNDO_LIMIT {
                h.remove(0);
            }
            future.write().clear();
        }
        last.set(now);
    });
    // Restore `to`, moving the current state onto `onto` (the other stack).
    let mut restore = move |to: Pending, mut onto: Signal<Vec<Pending>>| {
        onto.write().push(last.peek().clone());
        replaying.set(true);
        editing.set(None);
        editing_new.set(None);
        edits.set(to.edits);
        new_rows.set(to.new_rows);
        deleted.set(to.deleted);
    };
    let mut seen_undo = use_signal(|| (*state.undo_request.peek(), *state.redo_request.peek()));
    use_effect(move || {
        let now = ((state.undo_request)(), (state.redo_request)());
        let (undo, redo) = *seen_undo.peek();
        if now == (undo, redo) {
            return;
        }
        seen_undo.set(now);
        if *state.active_tab.peek() != Some(id) || *state.form_open.peek() || saving.peek().is_some() {
            return;
        }
        if now.0 != undo {
            let step = history.write().pop();
            if let Some(step) = step {
                restore(step, future);
            }
        } else {
            let step = future.write().pop();
            if let Some(step) = step {
                restore(step, history);
            }
        }
    });

    // Unsaved edits mark the tab, so closing it asks first.
    use_effect(move || {
        let dirty = !edits.read().is_empty() || !new_rows.read().is_empty() || !deleted.read().is_empty();
        state.set_dirty(id, dirty);
    });

    // The grouped view's rows: rerun when the grouping, the applied filters or the grid reload.
    let mut grouped = use_resource(move || async move {
        let (group, aggs, _) = (group(), aggs(), request());
        if group.is_empty() && aggs.is_empty() {
            return None;
        }
        let filters: Vec<Filter> = applied().iter().filter_map(|(c, v)| parse_filter(c, v)).collect();
        let pool = state.sessions.peek().get(&conn).map(|s| s.pool.clone())?;
        let table = source.peek().clone();
        Some(pool.aggregate(&table, &filters, &group, &aggs).await)
    });

    // Switch to form (F4): one loaded row shown as a list of fields.
    let mut form = use_signal(|| None::<usize>);
    // Actions from the grid's right-click menu and shortcuts (`GRID_NAV`).
    use_future(move || async move {
        let mut channel = grid_channel(grid_id);
        while let Ok(m) = channel.recv::<GridAction>().await {
            let (mut hidden, mut deleted, mut new_rows, mut edits, mut filter_text, mut next_new, mut panel_open) =
                (hidden, deleted, new_rows, edits, filter_text, next_new, state.columns_panel_open);
            let column = m.ci.and_then(|ci| columns.peek().get(ci).cloned());
            match m.a.as_str() {
                "refresh" => load(false),
                "save" => open_save(),
                "panel" => panel_open.toggle(),
                "new" => add_row(),
                "form" => {
                    let open = form.peek().is_some();
                    form.set(if open { None } else { Some(m.rows.first().copied().unwrap_or(0)) });
                }
                // Marks the rows for deletion, or keeps them if all are marked already.
                "delete" => {
                    let keys: Vec<RowKey> = m.rows.iter().filter_map(|&i| keys_of(i).flatten()).collect();
                    if !keys.is_empty() {
                        let mut list = deleted.write();
                        if keys.iter().all(|k| list.contains(k)) {
                            list.retain(|k| !keys.contains(k));
                        } else {
                            for k in keys {
                                if !list.contains(&k) {
                                    list.push(k);
                                }
                            }
                        }
                    }
                    if !m.news.is_empty() {
                        new_rows.write().retain(|r| !m.news.contains(&r.id));
                    }
                }
                "clone" => {
                    for &i in &m.rows {
                        copy(i);
                    }
                    let picked: Vec<NewRow> = new_rows.peek().iter().filter(|r| m.news.contains(&r.id)).cloned().collect();
                    for mut r in picked {
                        r.id = next_new();
                        next_new += 1;
                        new_rows.write().push(r);
                    }
                }
                "null" => {
                    let (Some(ci), Some(col)) = (m.ci, column) else { continue };
                    for &i in &m.rows {
                        let Some(Some(key)) = keys_of(i) else { continue };
                        let loaded = rows.peek().get(i).and_then(|r| r.get(ci).cloned()).flatten();
                        if deleted.peek().contains(&key) || !editable(&col.data_type, loaded.as_deref()) {
                            continue;
                        }
                        record(&mut edits.write(), key, &col.name, loaded, None);
                    }
                    if !m.news.is_empty() {
                        for r in new_rows.write().iter_mut().filter(|r| m.news.contains(&r.id)) {
                            if let Some(v) = r.values.get_mut(ci) {
                                *v = NewValue::Value(None);
                            }
                        }
                    }
                }
                "hide" => {
                    if let Some(col) = column {
                        hidden.write().insert(col.name);
                    }
                }
                "filter" => {
                    let (Some(ci), Some(col), Some(&i)) = (m.ci, column, m.rows.first()) else { continue };
                    let Some(value) = rows.peek().get(i).and_then(|r| r.get(ci).cloned()) else { continue };
                    filter_text.write().insert(col.name, filter_for(value));
                    apply();
                }
                "clearfilter" => {
                    filter_text.write().clear();
                    apply();
                }
                _ => {}
            }
        }
    });

    // A row added in the grid: every cell editable, DEFAULT until given a value.
    let render_new = |n: usize| -> Element {
        let Some(row) = added.get(n).cloned() else { return rsx! {} };
        let rid = row.id;
        let cols = columns.read().clone();
        rsx! {
            tr { key: "n{rid}", class: "new-row", "data-new": "{rid}",
                td {
                    class: "rownum new-mark",
                    title: if row.copy_of.is_some() { "Copied row, not saved yet" } else { "New row, not saved yet" },
                    button {
                        class: "icon-btn",
                        title: "Remove this new row",
                        onclick: move |_| new_rows.write().retain(|r| r.id != rid),
                        Icon { icon: LdX }
                    }
                }
                for (ci, col) in cols.iter().enumerate() {
                    if shown.get(ci).copied().unwrap_or(true) {
                        if editing_new() == Some((rid, ci)) {
                            td { class: "editing",
                                CellEditor {
                                    initial: row.text(ci),
                                    on_commit: move |v: Option<String>| {
                                        if let Some(r) = new_rows.write().iter_mut().find(|r| r.id == rid) {
                                            r.values[ci] = NewValue::Value(v);
                                        }
                                        editing_new.set(None);
                                    },
                                    on_cancel: move |_| editing_new.set(None),
                                    on_default: move |_| {
                                        if let Some(r) = new_rows.write().iter_mut().find(|r| r.id == rid) {
                                            r.values[ci] = NewValue::Default;
                                        }
                                        editing_new.set(None);
                                    },
                                }
                            }
                        } else {
                            td {
                                class: match row.values.get(ci) {
                                    Some(NewValue::Default) | None => "default-cell",
                                    Some(NewValue::Value(None)) => "null edited-cell",
                                    Some(NewValue::Value(Some(_))) => "edited-cell",
                                    Some(NewValue::Copy) if row.text(ci).is_none() => "null",
                                    Some(NewValue::Copy) => "",
                                },
                                title: "{col.name}",
                                tabindex: "0",
                                ondoubleclick: move |_| editing_new.set(Some((rid, ci))),
                                onkeydown: move |e: KeyboardEvent| {
                                    if e.key() == Key::Enter {
                                        editing_new.set(Some((rid, ci)));
                                    }
                                },
                                match row.values.get(ci) {
                                    Some(NewValue::Default) | None => "DEFAULT".to_string(),
                                    _ => row.text(ci).unwrap_or_else(|| "NULL".into()),
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    // One grid cell: the edited value if any, an input while editing, JSON viewer for JSON.
    let render_cell = |i: usize, ci: usize, loaded: &Option<String>| -> Element {
        let key = keys.get(i).cloned().flatten();
        let Some(column) = columns.read().get(ci).cloned() else { return rsx! {} };
        let edit = key.as_ref().and_then(|k| find(&pending, k, &column.name));
        let value = edit.map_or_else(|| loaded.clone(), |e| e.new.clone());
        let can_edit = key.as_ref().is_some_and(|k| !doomed.contains(k)) && editable(&column.data_type, loaded.as_deref());
        let class = format!(
            "{}{}",
            cell_class(ci, value.is_none()),
            if edit.is_some() { " edited-cell" } else { "" }
        );
        if editing() == Some((i, ci)) && can_edit {
            let (key, loaded, name) = (key.clone().unwrap_or_default(), loaded.clone(), column.name.clone());
            // Put focus back on the cell afterwards, so arrow keys carry on from it.
            // nth-child counts the row-number cell and skips hidden columns.
            let place = shown[..ci].iter().filter(|s| **s).count() + 2;
            let in_form = form.peek().is_some();
            let refocus = move || {
                let target = if in_form {
                    format!("#form-{grid_id} tbody tr[data-ci=\"{ci}\"] > td:nth-child(2)")
                } else {
                    format!("#grid-{grid_id} tbody tr:nth-child({}) > td:nth-child({place})", i + 1)
                };
                let _ = document::eval(&format!("setTimeout(() => document.querySelector('{target}')?.focus(), 0)"));
            };
            return rsx! {
                td { class: "{class} editing",
                    CellEditor {
                        initial: value,
                        on_commit: move |new: Option<String>| {
                            record(&mut edits.write(), key.clone(), &name, loaded.clone(), new);
                            editing.set(None);
                            refocus();
                        },
                        on_cancel: move |_| {
                            editing.set(None);
                            refocus();
                        },
                    }
                }
            };
        }
        let start = move || {
            let mut editing = editing;
            if can_edit {
                editing.set(Some((i, ci)));
            }
        };
        if let Some(text) = value.clone().filter(|v| looks_like_json(v)) {
            return rsx! {
                JsonCell {
                    class,
                    doc: JsonDoc {
                        conn,
                        database: table.database.clone(),
                        title: format!("{} · {} row {}", table.display, column.name, i + 1),
                        text,
                        // Editing in the viewer records a pending edit, like the cell editor.
                        on_save: match (can_edit, key.clone()) {
                            (true, Some(key)) => {
                                let (loaded, name) = (loaded.clone(), column.name.clone());
                                Some(
                                    EventHandler::new(move |new: String| {
                                        let mut edits = edits;
                                        record(
                                            &mut edits.write(),
                                            key.clone(),
                                            &name,
                                            loaded.clone(),
                                            Some(new),
                                        );
                                    }),
                                )
                            }
                            _ => None,
                        },
                    },
                    on_edit: can_edit.then(|| EventHandler::new(move |_| start())),
                }
            };
        }
        // A foreign key column: open the referenced table filtered to the row this one points at.
        // Needs a stored value in every column of the key.
        let link = foreign_keys.read().iter().find(|f| f.columns.contains(&column.name)).and_then(|fk| {
            let row = rows.read().get(i)?.clone();
            let cols = columns.read();
            let filter = fk
                .columns
                .iter()
                .zip(&fk.ref_columns)
                .map(|(c, rc)| {
                    let j = cols.iter().position(|x| &x.name == c)?;
                    Some((rc.clone(), filter_for(Some(row.get(j)?.clone()?))))
                })
                .collect::<Option<Vec<_>>>()?;
            Some((fk.target(&table.database), filter))
        });
        let class = if link.is_some() { format!("{class} fk-cell") } else { class };
        rsx! {
            td {
                class,
                title: value.clone().unwrap_or_default(),
                tabindex: if can_edit { "0" } else { "-1" },
                ondoubleclick: move |_| start(),
                onkeydown: move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        start();
                    }
                },
                {value.clone().unwrap_or_else(|| "NULL".into())}
                if let Some((target, filter)) = link {
                    button {
                        class: "icon-btn fk-btn",
                        title: format!("Open {} at this row", target.display),
                        tabindex: "-1",
                        ondoubleclick: move |e| e.stop_propagation(),
                        onclick: move |e| {
                            e.stop_propagation();
                            state.open_filtered(conn, target.clone(), filter.clone());
                        },
                        Icon { icon: LdArrowUpRight }
                    }
                }
            }
        }
    };
    let active_filters = applied.read().iter().filter(|(c, v)| parse_filter(c, v).is_some()).count();
    let row_count = rows.read().len();
    let form_row = form().filter(|&i| i < row_count);
    let summary = match (loading(), active_filters) {
        (true, _) => String::new(),
        (false, 0) => format!("{row_count} rows{}", if has_more() { "+" } else { "" }),
        (false, n) => format!(
            "{row_count} rows{} · {n} filter{}",
            if has_more() { "+" } else { "" },
            if n == 1 { "" } else { "s" }
        ),
    };

    rsx! {
        div {
            class: if splitting().is_some() { "table-view splitting" } else { "table-view" },
            hidden: !visible,
            onmounted: move |e| view_el.set(Some(e.data())),
            onmousemove: move |e| {
                if let Some((top, height)) = splitting() {
                    split
                        .set(
                            (1.0 - (e.client_coordinates().y - top) / height).clamp(0.15, 0.85),
                        );
                }
            },
            onmouseup: move |_| splitting.set(None),
            onmouseleave: move |_| splitting.set(None),
            div { class: "table-head",
                span { class: "object-icon k-table",
                    Icon { icon: LdTable }
                }
                div { class: "table-title",
                    h2 { "{table.display}" }
                    span { class: "muted", "{conn_name} / {table.database}" }
                }
                span { class: "spacer" }
                if loading() {
                    span { class: "muted loading-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading…"
                    }
                }
                span { class: "muted num", "{summary}" }
                if read_only {
                    span {
                        class: "tag",
                        title: "Existing rows can only be edited or copied in tables with a primary key",
                        "Read-only rows"
                    }
                }
                button {
                    class: "btn",
                    title: "Export rows to CSV, JSON, Excel or SQL",
                    disabled: columns.read().is_empty(),
                    onclick: move |_| exporting.set(true),
                    Icon { icon: LdDownload }
                    "Export"
                }
                button {
                    class: "btn",
                    title: "Add a new row (saved only when you save)",
                    disabled: columns.read().is_empty(),
                    onclick: move |_| add_row(),
                    Icon { icon: LdPlus }
                    "Add row"
                }
                if !history.read().is_empty() || !future.read().is_empty() {
                    span { class: "undo-group",
                        button {
                            class: "icon-btn",
                            title: "Undo (Ctrl+Z)",
                            disabled: history.read().is_empty(),
                            onclick: move |_| {
                                let step = history.write().pop();
                                if let Some(step) = step {
                                    restore(step, future);
                                }
                            },
                            Icon { icon: LdUndo2 }
                        }
                        button {
                            class: "icon-btn",
                            title: "Redo (Ctrl+Shift+Z)",
                            disabled: future.read().is_empty(),
                            onclick: move |_| {
                                let step = future.write().pop();
                                if let Some(step) = step {
                                    restore(step, history);
                                }
                            },
                            Icon { icon: LdRedo2 }
                        }
                    }
                }
                if change_count > 0 {
                    button {
                        class: "btn btn-primary",
                        title: "Review and save changes (Ctrl+S)",
                        onclick: move |_| open_save(),
                        Icon { icon: LdSave }
                        "Save {change_count}"
                    }
                }
                button {
                    class: "btn",
                    title: "Open a SQL query on this table",
                    onclick: move |_| {
                        let engine = state.sessions.peek().get(&conn).map(|s| s.config.engine);
                        if let Some(engine) = engine {
                            let sql = sql::select_from(&source.peek(), engine);
                            state.open_query(conn, source.peek().database.clone(), sql);
                        }
                    },
                    Icon { icon: LdSquareTerminal }
                    "Query"
                }
                button { class: "btn", onclick: move |_| load(false),
                    Icon { icon: LdRefreshCw }
                    "Refresh"
                }
                // Icon-only buttons stay together at the right edge.
                div { class: "head-icons",
                    button {
                        class: if panel_open() { "icon-btn on" } else { "icon-btn" },
                        title: if panel_open() { "Hide columns panel" } else { "Show columns panel" },
                        onclick: move |_| panel_open.toggle(),
                        Icon { icon: LdColumns3 }
                    }
                    Guide {}
                }
            }
            if let Some(e) = error() {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            // Header (and filters) stay up while reloading or after a filter error.
            if !columns.read().is_empty() {
                div { class: "table-body",
                    ColumnsPanel {
                        columns: columns.read().clone(),
                        hidden,
                        filter_text,
                        applied,
                        on_apply: move |_| apply(),
                        on_focus: focus_column,
                    }
                    if let Some(fi) = form_row {
                        div { class: "grid-wrap form-wrap",
                            div { class: "form-nav",
                                button {
                                    class: "icon-btn",
                                    title: "Previous row",
                                    disabled: fi == 0,
                                    onclick: move |_| form.set(Some(fi - 1)),
                                    Icon { icon: LdChevronLeft }
                                }
                                span { class: "muted num", "Row {fi + 1} of {row_count}" }
                                button {
                                    class: "icon-btn",
                                    title: "Next row",
                                    disabled: fi + 1 >= row_count,
                                    onclick: move |_| form.set(Some(fi + 1)),
                                    Icon { icon: LdChevronRight }
                                }
                                if keys.get(fi).cloned().flatten().is_some_and(|k| doomed.contains(&k)) {
                                    span { class: "tag", "Marked for deletion" }
                                }
                                span { class: "spacer" }
                                button {
                                    class: "btn",
                                    title: "Back to the grid (F4)",
                                    onclick: move |_| form.set(None),
                                    Icon { icon: LdTable }
                                    "Grid"
                                }
                            }
                            table {
                                class: "grid form-grid",
                                id: "form-{grid_id}",
                                "data-grid": "{grid_id}",
                                "data-kind": "form",
                                "data-editable": "{pk_index.is_some()}",
                                "data-dirty": "{change_count > 0}",
                                "data-filtered": "{active_filters > 0}",
                                tbody {
                                    for (ci, c) in columns.read().iter().cloned().enumerate() {
                                        if shown[ci] {
                                            tr {
                                                key: "{ci}",
                                                "data-row": "{fi}",
                                                "data-ci": "{ci}",
                                                td {
                                                    class: "rownum form-label",
                                                    title: "{c.name} · {c.data_type}",
                                                    span { class: "col-name", "{c.name}" }
                                                    span { class: "col-type", "{c.data_type}" }
                                                }
                                                {render_cell(fi, ci, &rows.read()[fi].get(ci).cloned().flatten())}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "grid-wrap", hidden: form_row.is_some(),
                        table {
                            class: "grid",
                            id: "grid-{grid_id}",
                            "data-grid": "{grid_id}",
                            "data-kind": "table",
                            "data-editable": "{pk_index.is_some()}",
                            "data-dirty": "{change_count > 0}",
                            "data-filtered": "{active_filters > 0}",
                            thead {
                                tr {
                                    th { class: "rownum",
                                        if active_filters > 0 {
                                            button {
                                                class: "icon-btn",
                                                title: "Clear filters",
                                                onclick: move |_| {
                                                    filter_text.write().clear();
                                                    apply();
                                                },
                                                Icon { icon: LdFilterX }
                                            }
                                        } else {
                                            "#"
                                        }
                                    }
                                    for (ci, c) in columns.read().iter().cloned().enumerate() {
                                        if shown[ci] {
                                            th {
                                                key: "{c.name}",
                                                id: "g{grid_id}-c{ci}",
                                                "data-ci": "{ci}",
                                                class: "{cell_class(ci, false)}",
                                                class: if menu() == Some(ci) { "menu-open" },
                                                class: if date_pick() == Some(ci) { "menu-open" },
                                                div {
                                                    class: "col-head",
                                                    title: "{c.name} · {c.data_type}",
                                                    span { class: "col-name", "{c.name}" }
                                                    span { class: "col-type", "{c.data_type}" }
                                                    match sort.read().as_ref().filter(|s| s.column == c.name) {
                                                        Some(s) if s.descending => rsx! {
                                                            span { class: "sort-mark", title: "Sorted descending",
                                                                Icon { icon: LdArrowDown }
                                                            }
                                                        },
                                                        Some(_) => rsx! {
                                                            span { class: "sort-mark", title: "Sorted ascending",
                                                                Icon { icon: LdArrowUp }
                                                            }
                                                        },
                                                        None => rsx! {},
                                                    }
                                                    button {
                                                        class: if menu() == Some(ci) { "icon-btn col-menu-btn on" } else { "icon-btn col-menu-btn" },
                                                        title: "Column options",
                                                        onclick: move |_| menu.set(if menu() == Some(ci) { None } else { Some(ci) }),
                                                        Icon { icon: LdChevronDown }
                                                    }
                                                }
                                                if menu() == Some(ci) {
                                                    ColumnMenu {
                                                        column: c.name.clone(),
                                                        sorted: sort.read().as_ref().filter(|s| s.column == c.name).map(|s| s.descending),
                                                        on_sort: move |order: Option<Sort>| {
                                                            sort.set(order);
                                                            menu.set(None);
                                                            load(false);
                                                        },
                                                        on_close: move |_| menu.set(None),
                                                        grouped: Some(group.read().contains(&c.name)),
                                                        aggs: aggs.read()
                                                            .iter()
                                                            .filter(|(_, n)| *n == c.name)
                                                            .map(|(a, _)| *a)
                                                            .collect::<Vec<_>>(),
                                                        numeric: engine.is_some_and(|e| is_numeric(e, &c.data_type)),
                                                        on_group: {
                                                            let name = c.name.clone();
                                                            move |_| {
                                                                let mut list = group.write();
                                                                match list.iter().position(|g| *g == name) {
                                                                    Some(at) => {
                                                                        list.remove(at);
                                                                    }
                                                                    None => list.push(name.clone()),
                                                                }
                                                                menu.set(None);
                                                            }
                                                        },
                                                        on_agg: {
                                                            let name = c.name.clone();
                                                            move |agg: Agg| {
                                                                let mut list = aggs.write();
                                                                match list.iter().position(|(a, n)| *a == agg && *n == name) {
                                                                    Some(at) => {
                                                                        list.remove(at);
                                                                    }
                                                                    None => list.push((agg, name.clone())),
                                                                }
                                                                menu.set(None);
                                                            }
                                                        },
                                                    }
                                                }
                                                input {
                                                    class: filter_class(&c.name, &filter_text.read(), &applied.read()),
                                                    r#type: "text",
                                                    placeholder: "Filter…",
                                                    title: FILTER_HELP,
                                                    spellcheck: false,
                                                    autocomplete: "off",
                                                    autocapitalize: "off",
                                                    value: filter_text.read().get(&c.name).cloned().unwrap_or_default(),
                                                    oninput: {
                                                        let name = c.name.clone();
                                                        move |e: FormEvent| {
                                                            filter_text.write().insert(name.clone(), e.value());
                                                        }
                                                    },
                                                    onkeydown: {
                                                        let name = c.name.clone();
                                                        move |e: KeyboardEvent| match e.key() {
                                                            Key::Enter => apply(),
                                                            Key::Escape => {
                                                                filter_text.write().remove(&name);
                                                                apply();
                                                            }
                                                            _ => {}
                                                        }
                                                    },
                                                }
                                                if is_date_type(&c.data_type) {
                                                    button {
                                                        class: if date_pick() == Some(ci) { "icon-btn date-btn on" } else { "icon-btn date-btn" },
                                                        title: "Pick a day or a range",
                                                        onclick: move |_| date_pick.set(if date_pick() == Some(ci) { None } else { Some(ci) }),
                                                        Icon { icon: LdCalendarDays }
                                                    }
                                                    if date_pick() == Some(ci) {
                                                        DatePicker {
                                                            value: filter_text.read().get(&c.name).cloned().unwrap_or_default(),
                                                            on_pick: {
                                                                let name = c.name.clone();
                                                                move |v: String| {
                                                                    if v.is_empty() {
                                                                        filter_text.write().remove(&name);
                                                                    } else {
                                                                        filter_text.write().insert(name.clone(), v);
                                                                    }
                                                                    date_pick.set(None);
                                                                    apply();
                                                                }
                                                            },
                                                            on_close: move |_| date_pick.set(None),
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            tbody {
                                for line in lines {
                                    match line {
                                        Line::New(n) => render_new(n),
                                        Line::Loaded(i) => rsx! {
                                            tr {
                                                key: "{i}",
                                                "data-row": "{i}",
                                                class: match keys.get(i).cloned().flatten() {
                                                    Some(k) if doomed.contains(&k) => "deleted",
                                                    Some(k) if pending.iter().any(|e| e.key == k) => "edited",
                                                    _ => "",
                                                },
                                                td { class: "rownum",
                                                    span { class: "rownum-n", "{i + 1}" }
                                                    if let Some(k) = keys.get(i).cloned().flatten() {
                                                        span { class: "row-actions",
                                                            button {
                                                                class: "icon-btn",
                                                                title: "Copy this row below (saved only when you save)",
                                                                onclick: move |_| copy(i),
                                                                Icon { icon: LdCopyPlus }
                                                            }
                                                            if doomed.contains(&k) {
                                                                button {
                                                                    class: "icon-btn",
                                                                    title: "Keep this row",
                                                                    onclick: move |_| toggle_delete(i),
                                                                    Icon { icon: LdUndo2 }
                                                                }
                                                            } else {
                                                                button {
                                                                    class: "icon-btn danger",
                                                                    title: "Delete this row (saved only when you save)",
                                                                    onclick: move |_| toggle_delete(i),
                                                                    Icon { icon: LdTrash2 }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                for (ci, cell) in rows.read().get(i).cloned().unwrap_or_default().iter().enumerate() {
                                                    if shown.get(ci).copied().unwrap_or(true) {
                                                        {render_cell(i, ci, cell)}
                                                    }
                                                }
                                            }
                                        },
                                    }
                                }
                            }
                        }
                        if row_count == 0 && !loading() && error().is_none() {
                            p { class: "empty table-empty",
                                if active_filters > 0 {
                                    "No rows match the filters"
                                } else {
                                    "No rows"
                                }
                            }
                        }
                        if has_more() {
                            div { class: "load-more",
                                button {
                                    class: "btn",
                                    disabled: loading(),
                                    onclick: move |_| load(true),
                                    "Load more"
                                }
                            }
                        }
                    }
                }
            } else if loading() {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "Loading rows…"
                }
            }
            if !group.read().is_empty() || !aggs.read().is_empty() {
                div {
                    class: "pane-divider",
                    title: "Drag to resize, double-click to reset",
                    onmousedown: move |e| {
                        e.prevent_default();
                        let Some(el) = view_el() else { return };
                        spawn(async move {
                            if let Ok(rect) = el.get_client_rect().await {
                                splitting.set(Some((rect.origin.y, rect.size.height)));
                            }
                        });
                    },
                    ondoubleclick: move |_| split.set(0.4),
                }
                div { class: "group-panel", style: "height: {split() * 100.0}%",
                    div { class: "group-head",
                        span { class: "section-label", "Grouped" }
                        for name in group() {
                            span { key: "g{name}", class: "chip",
                                "by {name}"
                                button {
                                    class: "icon-btn",
                                    title: "Remove",
                                    onclick: move |_| group.write().retain(|g| *g != name),
                                    Icon { icon: LdX }
                                }
                            }
                        }
                        for (agg, name) in aggs() {
                            span { key: "a{agg.label()}{name}", class: "chip",
                                "{agg.label().to_lowercase()}({name})"
                                button {
                                    class: "icon-btn",
                                    title: "Remove",
                                    onclick: move |_| aggs.write().retain(|(a, n)| !(*a == agg && *n == name)),
                                    Icon { icon: LdX }
                                }
                            }
                        }
                        span { class: "spacer" }
                        button {
                            class: "icon-btn",
                            title: "Refresh",
                            onclick: move |_| grouped.restart(),
                            Icon { icon: LdRefreshCw }
                        }
                        button {
                            class: "icon-btn",
                            title: "Close the grouped view",
                            onclick: move |_| {
                                group.set(Vec::new());
                                aggs.set(Vec::new());
                            },
                            Icon { icon: LdX }
                        }
                    }
                    match &*grouped.read() {
                        Some(Some(Ok(out))) => rsx! {
                            ResultGrid {
                                key: "{group:?}{aggs:?}{request}",
                                out: out.clone(),
                                summary: format!(
                                    "{} group{}{}",
                                    out.rows.len(),
                                    if out.rows.len() == 1 { "" } else { "s" },
                                    if out.truncated { " (first 1000)" } else { "" },
                                ),
                                conn,
                                database: table.database.clone(),
                            }
                        },
                        Some(Some(Err(e))) => rsx! {
                            div { class: "alert err table-note",
                                Icon { icon: LdCircleAlert }
                                span { "{e}" }
                            }
                        },
                        _ => rsx! {
                            div { class: "table-note",
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Grouping…"
                            }
                        },
                    }
                }
            }
            if exporting() {
                ExportDataDialog {
                    conn,
                    table: table.clone(),
                    filters: applied.read().iter().filter_map(|(c, v)| parse_filter(c, v)).collect::<Vec<_>>(),
                    sort: sort(),
                    visible: columns
                        .read()
                        .iter()
                        .filter(|c| !hidden.read().contains(&c.name))
                        .map(|c| c.name.clone())
                        .collect::<Vec<_>>(),
                    all_columns: columns.read().len(),
                    on_close: move |_| exporting.set(false),
                }
            }
            if let (Some(st), Some(engine)) = (saving(), engine) {
                SaveDialog {
                    engine,
                    table: table.clone(),
                    changes: changes(&pending, &added, &doomed, pk.as_deref(), &columns.read()),
                    state: st,
                    on_save: move |_| save(),
                    on_cancel: move |_| saving.set(None),
                    on_undo: move |_| {
                        edits.set(Vec::new());
                        new_rows.set(Vec::new());
                        deleted.set(Vec::new());
                        saving.set(None);
                    },
                }
            }
        }
    }
}

/// Dropdown under a column header: sort, clear sort, copy the name.
/// `sorted`: Some(descending) when the rows are sorted by this column.
#[component]
pub(crate) fn ColumnMenu(
    column: String,
    sorted: Option<bool>,
    on_sort: EventHandler<Option<Sort>>,
    on_close: EventHandler<()>,
    /// Grouping (table tabs only): whether this column is grouped by, the aggregates shown
    /// for it, and whether it is numeric (sum and average need numbers).
    #[props(default)]
    grouped: Option<bool>,
    #[props(default)]
    aggs: Vec<Agg>,
    #[props(default)]
    numeric: bool,
    #[props(default)]
    on_group: Option<EventHandler<()>>,
    #[props(default)]
    on_agg: Option<EventHandler<Agg>>,
) -> Element {
    let by = |descending: bool| Some(Sort { column: column.clone(), descending });
    let (asc, desc) = (by(false), by(true));
    let name = serde_json::to_string(&column).unwrap_or_default();

    rsx! {
        div {
            class: "col-menu",
            role: "menu",
            onmouseleave: move |_| on_close.call(()),
            button {
                class: if sorted == Some(false) { "menu-item on" } else { "menu-item" },
                onclick: move |_| on_sort.call(asc.clone()),
                Icon { icon: LdArrowUp }
                "Sort ascending"
            }
            button {
                class: if sorted == Some(true) { "menu-item on" } else { "menu-item" },
                onclick: move |_| on_sort.call(desc.clone()),
                Icon { icon: LdArrowDown }
                "Sort descending"
            }
            if sorted.is_some() {
                button { class: "menu-item", onclick: move |_| on_sort.call(None),
                    Icon { icon: LdX }
                    "Clear sort"
                }
            }
            if let (Some(grouped), Some(on_group), Some(on_agg)) = (grouped, on_group, on_agg) {
                div { class: "menu-sep" }
                button {
                    class: if grouped { "menu-item on" } else { "menu-item" },
                    onclick: move |_| on_group.call(()),
                    Icon { icon: LdGroup }
                    if grouped {
                        "Remove group by"
                    } else {
                        "Group by"
                    }
                }
                for agg in Agg::ALL.into_iter().filter(|a| numeric || !a.numeric_only()) {
                    button {
                        key: "{agg.label()}",
                        class: if aggs.contains(&agg) { "menu-item on" } else { "menu-item" },
                        onclick: move |_| on_agg.call(agg),
                        Icon { icon: LdSigma }
                        "{agg.label()}"
                    }
                }
            }
            div { class: "menu-sep" }
            button {
                class: "menu-item",
                onclick: move |_| {
                    // The async clipboard API may be missing in the webview; fall back to execCommand.
                    let _ = document::eval(&format!("{COPY_TEXT}({name})"));
                    on_close.call(());
                },
                Icon { icon: LdCopy }
                "Copy column name"
            }
        }
    }
}

pub(crate) const COPY_TEXT: &str = r#"((text) => {
  const fallback = () => {
    const ta = Object.assign(document.createElement('textarea'), { value: text });
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    ta.remove();
  };
  navigator.clipboard ? navigator.clipboard.writeText(text).catch(fallback) : fallback();
})"#;

/// How long a column stays highlighted after jumping to it.
pub(crate) const FLASH: Duration = Duration::from_secs(1);

pub(crate) static NEXT_GRID_ID: AtomicU64 = AtomicU64::new(1);

/// An action from a grid's right-click menu or shortcuts (`GRID_NAV`): loaded row indices,
/// new row ids, and the grid column of the cell it came from.
#[derive(serde::Deserialize)]
pub(crate) struct GridAction {
    pub a: String,
    pub rows: Vec<usize>,
    pub news: Vec<u64>,
    pub ci: Option<usize>,
}

/// Receives the actions of the grid marked `data-grid="{grid_id}"`.
pub(crate) fn grid_channel(grid_id: u64) -> document::Eval {
    document::eval(&format!("(window.__nidoranGrids ??= {{}})[{grid_id}] = (m) => dioxus.send(m);"))
}

/// Filter input matching exactly `value`.
// shortcut: a value with a comma becomes several `=` values (the syntax splits on commas).
pub(crate) fn filter_for(value: Option<String>) -> String {
    value.map_or_else(|| "NULL".into(), |v| format!("={v}"))
}

/// Left panel of a table tab: show/hide and jump to columns, and see/add/remove filters.
/// Filters here edit the same state as the header inputs and apply on Enter.
#[component]
pub(crate) fn ColumnsPanel(
    columns: Vec<Column>,
    hidden: Signal<HashSet<String>>,
    filter_text: Signal<HashMap<String, String>>,
    applied: Signal<HashMap<String, String>>,
    on_apply: EventHandler<()>,
    on_focus: EventHandler<String>,
) -> Element {
    let mut open = use_context::<AppState>().columns_panel_open;
    let query = use_signal(String::new);
    let mut new_column = use_signal(|| None::<String>);
    let mut new_value = use_signal(String::new);

    let q = query.read().trim().to_lowercase();
    let listed: Vec<Column> =
        columns.iter().filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q)).cloned().collect();
    let hidden_count = columns.iter().filter(|c| hidden.read().contains(&c.name)).count();
    let shown_count = columns.len() - hidden_count;
    // Applied filters in column order.
    let active: Vec<(String, String)> = columns
        .iter()
        .filter_map(|c| {
            let value = applied.read().get(&c.name)?.trim().to_string();
            parse_filter(&c.name, &value).map(|_| (c.name.clone(), value))
        })
        .collect();
    let target = new_column().filter(|n| columns.iter().any(|c| &c.name == n)).or_else(|| columns.first().map(|c| c.name.clone()));
    let all_names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();

    rsx! {
        // Always mounted so width and content can animate between open and collapsed.
        aside { class: if open() { "col-panel" } else { "col-panel collapsed" },
            button {
                class: "icon-btn col-rail",
                title: "Show columns panel",
                tabindex: if open() { "-1" } else { "0" },
                onclick: move |_| open.set(true),
                Icon { icon: LdPanelLeftOpen }
            }
            div { class: "col-panel-inner",
                div { class: "col-panel-head",
                    span { class: "section-label", "Columns" }
                    span { class: "count", "{shown_count}/{columns.len()}" }
                    button {
                        class: "icon-btn",
                        title: if hidden_count == 0 { "Hide all columns" } else { "Show all columns" },
                        onclick: move |_| {
                            let mut set = hidden.write();
                            if set.is_empty() {
                                set.extend(all_names.iter().cloned());
                            } else {
                                set.clear();
                            }
                        },
                        if hidden_count == 0 {
                            Icon { icon: LdEyeOff }
                        } else {
                            Icon { icon: LdEye }
                        }
                    }
                    button {
                        class: "icon-btn",
                        title: "Hide columns panel",
                        onclick: move |_| open.set(false),
                        Icon { icon: LdPanelLeftClose }
                    }
                }
                SearchBox { value: query, placeholder: "Search columns  (Ctrl+F)" }
                div { class: "col-list",
                    for c in listed.iter().cloned() {
                        div {
                            key: "{c.name}",
                            class: if hidden.read().contains(&c.name) { "col-item off" } else { "col-item" },
                            role: "button",
                            title: "Scroll to {c.name}",
                            onclick: {
                                let name = c.name.clone();
                                move |_| on_focus.call(name.clone())
                            },
                            input {
                                r#type: "checkbox",
                                title: "Show or hide",
                                // Toggling visibility shouldn't also scroll to the column.
                                onclick: move |e| e.stop_propagation(),
                                checked: !hidden.read().contains(&c.name),
                                onchange: {
                                    let name = c.name.clone();
                                    move |e: FormEvent| {
                                        if e.checked() {
                                            hidden.write().remove(&name);
                                        } else {
                                            hidden.write().insert(name.clone());
                                        }
                                    }
                                },
                            }
                            span { class: "col-item-name", "{c.name}" }
                            span { class: "col-type", "{c.data_type}" }
                        }
                    }
                    if listed.is_empty() {
                        p { class: "empty", "No columns match" }
                    }
                }

                div { class: "col-panel-head filters-head",
                    span { class: "section-label", "Filters" }
                    span { class: "count", "{active.len()}" }
                    if !active.is_empty() {
                        button {
                            class: "icon-btn",
                            title: "Clear filters",
                            onclick: move |_| {
                                filter_text.write().clear();
                                on_apply.call(());
                            },
                            Icon { icon: LdFilterX }
                        }
                    }
                }
                if active.is_empty() {
                    p { class: "empty", "No filters applied" }
                }
                for (name, value) in active {
                    div { key: "{name}", class: "filter-item",
                        span {
                            class: "col-item-name",
                            role: "button",
                            title: "Scroll to {name}",
                            onclick: {
                                let name = name.clone();
                                move |_| on_focus.call(name.clone())
                            },
                            "{name}"
                        }
                        code { "{value}" }
                        button {
                            class: "icon-btn",
                            title: "Remove filter",
                            onclick: {
                                let name = name.clone();
                                move |_| {
                                    filter_text.write().remove(&name);
                                    on_apply.call(());
                                }
                            },
                            Icon { icon: LdX }
                        }
                    }
                }
                if let Some(target) = target {
                    div { class: "add-filter",
                        select {
                            title: "Column to filter",
                            onchange: move |e| new_column.set(Some(e.value())),
                            for c in columns.iter() {
                                option {
                                    key: "{c.name}",
                                    value: "{c.name}",
                                    selected: c.name == target,
                                    "{c.name}"
                                }
                            }
                        }
                        input {
                            r#type: "text",
                            placeholder: "Filter, then Enter",
                            title: FILTER_HELP,
                            spellcheck: false,
                            autocomplete: "off",
                            autocapitalize: "off",
                            value: "{new_value}",
                            oninput: move |e| new_value.set(e.value()),
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter && !new_value.read().trim().is_empty() {
                                    filter_text.write().insert(target.clone(), new_value());
                                    new_value.set(String::new());
                                    on_apply.call(());
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// `active`: rows are filtered by this column. `pending`: edited but Enter not pressed yet.
pub(crate) fn filter_class(column: &str, typed: &HashMap<String, String>, applied: &HashMap<String, String>) -> &'static str {
    let get = |m: &HashMap<String, String>| m.get(column).map(|v| v.trim().to_string()).unwrap_or_default();
    let is_active = applied.get(column).is_some_and(|v| parse_filter(column, v).is_some());
    match (get(typed) != get(applied), is_active) {
        (true, _) => "col-filter pending",
        (false, true) => "col-filter active",
        (false, false) => "col-filter",
    }
}

/// Filter syntax, shown in the guide popover.
const FILTER_GUIDE: [(&str, &str); 11] = [
    ("abc", "Contains; on numeric columns, equals (default with no operator)"),
    ("!abc", "Does not contain; on numeric columns, not equal"),
    ("^abc", "Starts with"),
    ("$abc", "Ends with"),
    ("=v", "Equals"),
    ("!=v  <>v", "Not equal"),
    (">v  >=v  <v  <=v", "Greater / less than (numbers compare as numbers)"),
    ("~pat  !~pat", "LIKE / NOT LIKE with your own % and _ wildcards"),
    ("NULL  !NULL", "Is null / is not null"),
    ("a..b  a..  ..b", "Between (numbers or dates; a date end includes that whole day). Date columns have a calendar button"),
    ("=a,b  !=a,b  a,b", "Commas give several values: any of them, or none for ! and !="),
];

const SHORTCUT_GUIDE: [(&str, &str); 6] = [
    ("Ctrl+P", "Search tables (or connections)"),
    ("Ctrl+F", "Search this table's columns"),
    ("Ctrl+W", "Close the active tab"),
    ("Enter", "Apply the filters (typing alone doesn't)"),
    ("Esc", "Clear the focused filter and re-apply"),
    ("Middle-click", "Close a tab"),
];

/// "?" button opening a popover with the filter syntax and keyboard shortcuts.
#[component]
fn Guide() -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "guide",
            button {
                class: if open() { "icon-btn guide-toggle on" } else { "icon-btn guide-toggle" },
                title: "Filter syntax and shortcuts",
                onclick: move |_| open.toggle(),
                Icon { icon: LdCircleHelp }
            }
            if open() {
                // Click anywhere outside closes it.
                div {
                    class: "guide-backdrop",
                    onclick: move |_| open.set(false),
                }
                div {
                    class: "guide-pop",
                    role: "dialog",
                    aria_label: "Filter syntax and shortcuts",
                    tabindex: -1,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    onkeydown: move |e| {
                        if e.key() == Key::Escape {
                            open.set(false);
                        }
                    },
                    div { class: "guide-head",
                        span { class: "section-label", "Column filters" }
                        button {
                            class: "icon-btn",
                            title: "Close",
                            onclick: move |_| open.set(false),
                            Icon { icon: LdX }
                        }
                    }
                    p { class: "muted guide-note",
                        "Type under a column name and press Enter. Filters on several columns must all match."
                    }
                    dl { class: "guide-list",
                        for (syntax, meaning) in FILTER_GUIDE {
                            dt {
                                code { "{syntax}" }
                            }
                            dd { "{meaning}" }
                        }
                    }
                    div { class: "guide-head",
                        span { class: "section-label", "Keyboard shortcuts" }
                    }
                    dl { class: "guide-list",
                        for (keys, action) in SHORTCUT_GUIDE {
                            dt {
                                kbd { "{keys}" }
                            }
                            dd { "{action}" }
                        }
                    }
                }
            }
        }
    }
}

/// Copying from the grid: selecting a cell's text in WebKit runs the selection to the end
/// of the cell, so the clipboard got trailing newlines. Trim trailing whitespace instead.
/// Unsaved changes of a table tab, as one undo step.
#[derive(Clone, PartialEq, Default)]
struct Pending {
    edits: Vec<CellEdit>,
    new_rows: Vec<NewRow>,
    deleted: Vec<RowKey>,
}

/// Undo steps kept per tab.
const UNDO_LIMIT: usize = 200;

/// Arrow keys move focus between grid cells (installed once for every grid). Shift+Up/Down
/// (or Shift+click) highlights the rows from where the selection started; Escape clears it.
/// Only acts on a focused cell, so arrows inside an editor still move the caret.
/// Highlights are a `data-selected` attribute, which re-renders leave alone (unlike `class`).
const GRID_NAV: &str = r#"
if (!window.__nidoranGridNav) {
  window.__nidoranGridNav = true;
  const clear = (tbody) => tbody.querySelectorAll('tr[data-selected]').forEach((r) => r.removeAttribute('data-selected'));
  const select = (tbody, from, to) => {
    clear(tbody);
    const rows = Array.from(tbody.children);
    let a = rows.indexOf(from), b = rows.indexOf(to);
    if (a < 0 || b < 0) return;
    if (a > b) [a, b] = [b, a];
    for (let i = a; i <= b; i++) rows[i].setAttribute('data-selected', '');
  };
  document.addEventListener('mousedown', (e) => {
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    if (!td) {
      document.querySelectorAll('.grid tbody').forEach(clear);
      return;
    }
    const tbody = td.closest('tbody');
    if (e.shiftKey && tbody.__anchor && tbody.contains(tbody.__anchor)) {
      e.preventDefault(); // no text selection
      select(tbody, tbody.__anchor, td.parentElement);
      td.focus({ preventScroll: true });
    } else {
      clear(tbody);
      tbody.__anchor = td.parentElement;
    }
  });
  // A cell's value as shown; null for NULL.
  const cellValue = (cell) => {
    if (cell.classList.contains('null')) return null;
    const preview = cell.querySelector('.json-preview');
    return (preview || cell).textContent;
  };
  const dataCells = (tr) => Array.from(tr.children).filter((c) => !c.classList.contains('rownum'));
  // NULL is empty; quoted like a spreadsheet when the value holds the separator, a line
  // break or a quote, so pasting keeps rows and columns apart.
  const quote = (sep) => (v) => v === null ? '' : (new RegExp('[' + sep + '\\n\\r"]').test(v) ? '"' + v.replace(/"/g, '""') + '"' : v);
  const delimited = (sep, rows, headers) => {
    const q = quote(sep);
    const lines = rows.map((r) => dataCells(r).map((c) => q(cellValue(c))).join(sep));
    if (headers) lines.unshift(headers.map(q).join(sep));
    return lines.join('\n');
  };
  const headerNames = (tbody) => {
    const tr = tbody.closest('table').querySelector('thead tr');
    return tr ? dataCells(tr).map((th) => (th.querySelector('.col-name') || th).textContent) : [];
  };
  const copyText = (text) => {
    const ta = Object.assign(document.createElement('textarea'), { value: text });
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    ta.remove();
  };
  // Brief confirmation on what was copied.
  const flash = (els) => {
    els.forEach((el) => el.setAttribute('data-copied', ''));
    setTimeout(() => els.forEach((el) => el.removeAttribute('data-copied')), 400);
  };
  // Grid actions run in Rust: each grid registers a sender in __nidoranGrids under its
  // data-grid id. The target is the highlighted rows, else the cell's row.
  const send = (grid, a, td) => {
    const f = window.__nidoranGrids && window.__nidoranGrids[grid.dataset.grid];
    if (!f) return;
    const tbody = grid.querySelector('tbody');
    const sel = tbody ? Array.from(tbody.querySelectorAll('tr[data-selected]')) : [];
    const own = td && td.parentElement;
    const trs = own && !own.hasAttribute('data-selected') ? [own] : sel.length ? sel : own ? [own] : [];
    const ids = (k) => [...new Set(trs.map((r) => r.dataset[k]).filter((v) => v !== undefined).map(Number))];
    f({ a, rows: ids('row'), news: ids('new'), ci: td ? colIndex(td) : null });
  };
  // Grid column index of a cell: from its row in the form view, else from its header.
  const colIndex = (td) => {
    const tr = td.parentElement;
    if (tr.dataset.ci !== undefined) return Number(tr.dataset.ci);
    const head = td.closest('table').querySelector('thead tr');
    const th = head && dataCells(head)[dataCells(tr).indexOf(td)];
    return th && th.dataset.ci !== undefined ? Number(th.dataset.ci) : null;
  };
  const findColumn = (grid) => {
    const panel = grid.closest('.table-body') && grid.closest('.table-body').querySelector('.col-panel');
    if (!panel) return;
    if (panel.classList.contains('collapsed')) panel.querySelector('.col-rail').click();
    setTimeout(() => {
      const input = panel.querySelector('input[type=search]');
      if (input) { input.focus(); input.select(); }
    }, 60);
  };
  // Shortcuts, in a grid cell or (for whole-grid ones) anywhere in the tab outside a text field.
  const SHORTCUTS = {
    '+f5': 'refresh', 'C+r': 'refresh', '+f4': 'form', 'C+l': 'panel', 'C+delete': 'delete',
    '+insert': 'new', 'CS+c': 'clone', 'C+0': 'null', 'C+h': 'hide', 'CS+f': 'filter', 'CS+e': 'clearfilter',
  };
  const CELL_ONLY = ['null', 'hide', 'filter'];
  document.addEventListener('keydown', (e) => {
    if (e.altKey) return;
    const combo = (e.ctrlKey || e.metaKey ? 'C' : '') + (e.shiftKey ? 'S' : '') + '+' + e.key.toLowerCase();
    const a = SHORTCUTS[combo];
    if (!a) return;
    // Never let F5 / Ctrl+R reload the app's page.
    if (a === 'refresh') e.preventDefault();
    const t = e.target;
    if (!t || !t.closest || t.closest('input, textarea, select, [contenteditable=""], [contenteditable=true]')) return;
    const td = t.closest('.grid tbody td');
    const grid = td ? td.closest('[data-grid]')
      : Array.from(document.querySelectorAll('.main [data-grid]')).find((g) => g.offsetParent !== null);
    if (!grid || (!td && CELL_ONLY.includes(a))) return;
    e.preventDefault();
    send(grid, a, td);
  });
  const closeMenu = () => document.querySelectorAll('.grid-menu-backdrop, .grid-menu').forEach((el) => el.remove());
  // Right-click (long-press on touch) on a cell: grid actions and copy formats.
  document.addEventListener('contextmenu', (e) => {
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    const grid = td && td.closest('[data-grid]');
    if (!grid || td.classList.contains('editing')) return;
    e.preventDefault();
    closeMenu();
    const tbody = td.closest('tbody');
    const tr = td.parentElement;
    if (!tr.hasAttribute('data-selected')) {
      clear(tbody);
      tbody.__anchor = tr;
    }
    const sel = Array.from(tbody.querySelectorAll('tr[data-selected]'));
    const rows = sel.length ? sel : [tr];
    const kind = grid.dataset.kind; // table, form or result
    const table = kind !== 'result';
    const form = kind === 'form';
    const locked = grid.dataset.editable !== 'true';
    const copy = (text, els) => () => { copyText(text()); flash(els || rows); };
    const act = (a) => () => send(grid, a, td);
    const copyCell = ['Copy cell', null, copy(() => cellValue(td) ?? '', [td])];
    const items = [
      table && ['Refresh', 'F5 | Ctrl+R', act('refresh')],
      form ? copyCell : ['Copy without headers', 'Ctrl+C', copy(() => delimited('\t', rows, null))],
      !form && ['Copy advanced', null, null, [
        copyCell,
        ['Copy with headers', null, copy(() => delimited('\t', rows, headerNames(tbody)))],
        ['Copy as CSV', null, copy(() => delimited(',', rows, headerNames(tbody)))],
        ['Copy as JSON', null, copy(() => {
          const names = headerNames(tbody);
          const objs = rows.map((r) => Object.fromEntries(dataCells(r).map((c, i) => [names[i], cellValue(c)])));
          return JSON.stringify(objs.length === 1 ? objs[0] : objs, null, 2);
        })],
      ]],
      table && [form ? 'Switch to grid' : 'Switch to form', 'F4', act('form')],
      ['Toggle left panel', 'Ctrl+L', act('panel')],
      table && '-',
      table && ['Save', 'Ctrl+S', act('save'), null, grid.dataset.dirty !== 'true'],
      table && ['Delete row(s)', 'Ctrl+Delete', act('delete'), null, locked],
      table && ['New row', 'Insert', act('new')],
      table && ['Clone row(s)', 'Ctrl+Shift+C', act('clone'), null, locked],
      table && ['Set NULL', 'Ctrl+0', act('null'), null, locked],
      '-',
      ['Find column', 'Ctrl+F', () => findColumn(grid)],
      ['Hide column', 'Ctrl+H', act('hide')],
      ['Filter selected value', 'Ctrl+Shift+F', act('filter')],
      ['Clear filter', 'Ctrl+Shift+E', act('clearfilter'), null, grid.dataset.filtered !== 'true'],
    ].filter(Boolean);
    const build = (list, cls) => {
      const menu = Object.assign(document.createElement('div'), { className: cls, tabIndex: -1 });
      menu.setAttribute('role', 'menu');
      for (const item of list) {
        if (item === '-') {
          menu.appendChild(Object.assign(document.createElement('div'), { className: 'menu-sep' }));
          continue;
        }
        const [label, keys, run, sub, disabled] = item;
        const b = Object.assign(document.createElement('button'), { className: 'menu-item', disabled: !!disabled });
        b.setAttribute('role', 'menuitem');
        b.append(Object.assign(document.createElement('span'), { textContent: label }));
        if (keys) b.append(Object.assign(document.createElement('span'), { className: 'menu-key', textContent: keys }));
        if (sub) {
          b.append(Object.assign(document.createElement('span'), { className: 'menu-key', textContent: '›' }));
          b.setAttribute('aria-haspopup', 'menu');
          const wrap = Object.assign(document.createElement('div'), { className: 'menu-sub' });
          wrap.append(b, build(sub, 'menu submenu'));
          menu.appendChild(wrap);
          continue;
        }
        b.addEventListener('click', () => {
          closeMenu();
          run();
          td.focus({ preventScroll: true });
        });
        menu.appendChild(b);
      }
      return menu;
    };
    const backdrop = Object.assign(document.createElement('div'), { className: 'menu-backdrop grid-menu-backdrop' });
    backdrop.addEventListener('mousedown', (ev) => { ev.stopPropagation(); closeMenu(); });
    backdrop.addEventListener('contextmenu', (ev) => { ev.preventDefault(); closeMenu(); });
    const menu = build(items, 'menu grid-menu');
    menu.addEventListener('mousedown', (ev) => ev.stopPropagation()); // keep the row highlight
    menu.addEventListener('keydown', (ev) => {
      const list = ev.target.closest('.menu');
      const btns = Array.from(list.querySelectorAll(':scope > .menu-item:not(:disabled), :scope > .menu-sub > .menu-item'));
      const i = btns.indexOf(document.activeElement);
      const sub = document.activeElement.parentElement.classList.contains('menu-sub') && document.activeElement.nextElementSibling;
      if (ev.key === 'Escape') { closeMenu(); td.focus({ preventScroll: true }); }
      else if (ev.key === 'ArrowDown') btns[(i + 1) % btns.length].focus();
      else if (ev.key === 'ArrowUp') btns[(i - 1 + btns.length) % btns.length].focus();
      else if ((ev.key === 'ArrowRight' || ev.key === 'Enter') && sub) sub.querySelector('.menu-item').focus();
      else if (ev.key === 'ArrowLeft' && list.classList.contains('submenu')) list.previousElementSibling.focus();
      else return;
      ev.preventDefault();
    });
    document.body.append(backdrop, menu);
    // Keep the menu on screen; open submenus to the left when there's no room on the right.
    const r = menu.getBoundingClientRect();
    menu.style.left = Math.max(4, Math.min(e.clientX, innerWidth - r.width - 4)) + 'px';
    menu.style.top = Math.max(4, Math.min(e.clientY, innerHeight - r.height - 4)) + 'px';
    if (menu.getBoundingClientRect().right + 220 > innerWidth) menu.classList.add('flip');
    menu.querySelector('.menu-item:not(:disabled)').focus();
  });
  document.addEventListener('keydown', (e) => {
    const td = e.target;
    if (!(td instanceof HTMLTableCellElement) || !td.closest('.grid tbody')) return;
    const tbody = td.closest('tbody');
    // Ctrl+C: highlighted rows as tab-separated lines, else the focused cell. A text
    // selection inside the grid is left to the normal copy.
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'c') {
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed && sel.toString()) return;
      const rows = Array.from(tbody.querySelectorAll('tr[data-selected]'));
      e.preventDefault();
      copyText(rows.length ? delimited('\t', rows, null) : quote('\t')(cellValue(td)));
      flash(rows.length ? rows : [td]);
      return;
    }
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key === 'Escape' && !e.shiftKey) {
      clear(tbody);
      return;
    }
    const step = { ArrowLeft: [0, -1], ArrowRight: [0, 1], ArrowUp: [-1, 0], ArrowDown: [1, 0] }[e.key];
    if (!step) return;
    const row = td.parentElement;
    const col = Array.prototype.indexOf.call(row.children, td);
    let next;
    if (step[0]) {
      const r = step[0] < 0 ? row.previousElementSibling : row.nextElementSibling;
      next = r && r.children[col];
    } else {
      next = row.children[col + step[1]];
      if (next && next.classList.contains('rownum')) next = null;
    }
    e.preventDefault();
    if (e.shiftKey && step[0]) {
      if (!tbody.__anchor || !tbody.contains(tbody.__anchor)) tbody.__anchor = row;
      select(tbody, tbody.__anchor, next ? next.parentElement : row);
    } else if (!e.shiftKey && next) {
      clear(tbody);
      tbody.__anchor = next.parentElement;
    }
    if (!next) return;
    next.focus({ preventScroll: true });
    next.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  });
}
"#;

const TRIM_GRID_COPY: &str = r#"
if (!window.__nidoranGridCopy) {
  window.__nidoranGridCopy = true;
  document.addEventListener('copy', (e) => {
    const sel = window.getSelection();
    const node = sel && sel.anchorNode;
    const el = node && (node.nodeType === 1 ? node : node.parentElement);
    if (!el || !el.closest('.grid')) return;
    const text = sel.toString();
    const trimmed = text.replace(/\s+$/, '');
    if (trimmed !== text) {
      e.clipboardData.setData('text/plain', trimmed);
      e.preventDefault();
    }
  });
}
"#;

/// One tab per open table; middle-click or ✕ closes.
#[component]
pub fn TabBar() -> Element {
    let state = use_context::<AppState>();
    use_effect(|| {
        let _ = document::eval(TRIM_GRID_COPY);
        let _ = document::eval(GRID_NAV);
    });
    let mut active_tab = state.active_tab;
    let sessions = state.sessions.read();

    rsx! {
        div { class: "tab-bar", role: "tablist",
            for tab in state.tabs.read().iter().cloned() {
                div {
                    key: "{tab.id}",
                    class: if active_tab() == Some(tab.id) { "tab active" } else { "tab" },
                    role: "tab",
                    title: "{connection_name(&sessions, tab.conn)} / {tab.table.database} / {tab.table.display}",
                    onclick: move |_| active_tab.set(Some(tab.id)),
                    onmousedown: move |e| {
                        if e.trigger_button() == Some(MouseButton::Auxiliary) {
                            e.prevent_default();
                            state.close_tab(tab.id);
                        }
                    },
                    if tab.query.is_some() {
                        span { class: "object-icon k-routine",
                            Icon { icon: LdSquareTerminal }
                        }
                    } else if tab.structure {
                        span { class: "object-icon k-table",
                            Icon { icon: LdTableProperties }
                        }
                    } else if tab.json.is_some() {
                        span { class: "object-icon k-view",
                            Icon { icon: LdBraces }
                        }
                    } else {
                        span { class: "object-icon k-table",
                            Icon { icon: LdTable }
                        }
                    }
                    if let Some(color) = state.data.read().color_of(tab.conn) {
                        span { class: "color-dot", style: "background: {color}" }
                    }
                    span { class: "tab-name", "{tab.table.display}" }
                    if state.dirty_tabs.read().contains(&tab.id) {
                        span { class: "dirty-dot", title: "Unsaved changes" }
                    }
                    span { class: "tab-db", "{tab.table.database}" }
                    button {
                        class: "icon-btn tab-close",
                        title: "Close tab (Ctrl+W)",
                        onclick: move |e| {
                            e.stop_propagation();
                            state.close_tab(tab.id);
                        },
                        Icon { icon: LdX }
                    }
                }
            }
        }
    }
}

fn connection_name(sessions: &HashMap<u64, Session>, conn: u64) -> String {
    sessions.get(&conn).map(|s| s.config.display_name()).unwrap_or_default()
}
