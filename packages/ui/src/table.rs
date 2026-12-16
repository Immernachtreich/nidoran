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
        LdActivity, LdCalendarDays, LdLayoutList, LdDiff, LdHeartPulse, LdTextSearch,
        LdBraces, LdGitCompareArrows, LdGroup, LdSigma, LdBarChart3, LdPanelRightOpen, LdColumns2, LdFlaskConical, LdNotebookPen, LdArrowDown, LdArrowUp, LdArrowUpRight, LdChevronDown, LdChevronLeft, LdChevronRight, LdCircleAlert, LdCircleHelp, LdCopy, LdColumns3, LdEye, LdEyeOff, LdFilterX, LdLoaderCircle,
        LdPanelLeftClose, LdPanelLeftOpen, LdUpload, LdPlus, LdRedo2, LdUndo2, LdRefreshCw, LdSave, LdSquareTerminal, LdTable, LdTableProperties, LdX, LdHistory, LdTrash2,
    },
    Icon,
};

use crate::store::ClosedKind;
use crate::structure::ForeignKey;
use crate::results::ResultGrid;
use crate::refs::ReferencedBy;
use crate::savelog::{SavedChange, SavesMenu, UndoSaveDialog};
use crate::{
    store::Tool,
    cellview::{CellView, CellViewer},
    datepicker::{is_date_type, DatePicker},
    app::{AppState, SearchBox, Session},
    db::{editable, is_numeric, parse_filter, Agg, Column, Filter, FilterOp, QueryOutput, Safety, Sort, TableRef, FILTER_HELP},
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
    // What the last paste left out, and why.
    let mut paste_note = use_signal(|| None::<String>);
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
    let mut to_scratch = use_signal(|| false);
    // The cell open in the value viewer.
    let mut viewing = use_signal(|| None::<CellView>);
    // Saves made in this tab, newest first, and the one whose undo is being confirmed
    // (index, running, error).
    let saves = use_signal(Vec::<SavedChange>::new);
    let mut undoing = use_signal(|| None::<(usize, bool, Option<String>)>);
    // The row whose referencing rows are listed: its title and (column, value) pairs.
    let mut refs_for = use_signal(|| None::<(String, Vec<(String, Option<String>)>)>);
    // Row details side panel (details.rs): whether it's open, and the row it shows.
    let mut details = use_signal(|| false);
    let mut detail_row = use_signal(|| None::<usize>);
    // Grouping: with columns to group by or aggregates, the top of the tab lists the groups
    // and the row grid below shows the rows of the selected group, by its key values (one per
    // grouped column). `split` is the row grid's share of the height, set by dragging the
    // divider (top, height of the tab while dragging).
    let mut group = use_signal(Vec::<String>::new);
    let mut aggs = use_signal(Vec::<(Agg, String)>::new);
    let selected_group = use_signal(|| None::<Vec<Option<String>>>);
    // Bumped to refetch the groups (refresh, save); the version keys their grid per fetch.
    let group_reload = use_signal(|| 0u64);
    let group_version = use_signal(|| 0u64);
    let mut split = use_signal(|| 0.6);
    let mut splitting = use_signal(|| None::<(f64, f64)>);
    let mut view_el = use_signal(|| None::<std::rc::Rc<MountedData>>);
    // The selected group as filters on its key columns.
    let group_filters = move || -> Vec<Filter> {
        if group.peek().is_empty() && aggs.peek().is_empty() {
            return Vec::new();
        }
        let Some(values) = selected_group.peek().clone() else { return Vec::new() };
        group
            .peek()
            .iter()
            .zip(values)
            .map(|(column, value)| match value {
                Some(v) => Filter { column: column.clone(), op: FilterOp::Eq, values: vec![v] },
                None => Filter { column: column.clone(), op: FilterOp::IsNull, values: Vec::new() },
            })
            .collect()
    };

    // Fetch the first page (append = false) or the next one (append = true).
    // Held in a signal so `load` captures only Copy handles and can be reused freely.
    // A tab's table never changes (tabs are keyed by id).
    let source = use_signal(|| table.clone());
    // Primary key columns: rows can only be edited when they can be told apart.
    // Foreign keys, for the cell buttons that open the referenced row; read in the same fetch.
    let mut foreign_keys = use_signal(Vec::<ForeignKey>::new);
    let primary_key = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql())?;
        let table = source.peek().clone();
        let s = pool.structure(&table).await.ok()?;
        foreign_keys.set(s.foreign_keys);
        Some(s.primary_key).filter(|pk| !pk.is_empty())
    });
    // Watch mode: cells (row index, column) whose value changed in the last refresh of the
    // same view, flashed for a moment, and how many rows that was. `view` is what the last
    // load showed (filters and sort), so a new filter or sort isn't taken for changes.
    // Column profile being shown: the column and, once counted, the profile.
    let mut profiling = use_signal(|| None::<(String, Option<Result<crate::profile::Profile, String>>)>);
    let changed = use_signal(HashSet::<(usize, usize)>::new);
    let changed_rows = use_signal(|| None::<usize>);
    let view = use_signal(String::new);
    let load = move |append: bool| {
        let (mut columns, mut rows, mut has_more, mut error, mut loading, mut request, mut editing) =
            (columns, rows, has_more, error, loading, request, editing);
        let (mut changed, mut changed_rows, mut view) = (changed, changed_rows, view);
        // Row indices change on reload; pending edits are keyed by primary key and survive it.
        if !append {
            editing.set(None);
        }
        let table = source.peek().clone();
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else {
            return;
        };
        let mut filters: Vec<Filter> =
            applied.peek().iter().filter_map(|(col, input)| parse_filter(col, input)).collect();
        filters.extend(group_filters());
        let sort = sort.peek().clone();
        let tiebreak = primary_key.peek().clone().flatten().unwrap_or_default();
        let offset = if append { rows.peek().len() } else { 0 };
        let id = *request.peek() + 1;
        request.set(id);
        loading.set(true);
        spawn(async move {
            let result = pool.page(&table, offset, &filters, sort.as_ref(), &tiebreak).await;
            if *request.peek() != id {
                return;
            }
            loading.set(false);
            match result {
                Ok(page) => {
                    error.set(None);
                    let this_view = format!("{filters:?}{sort:?}");
                    if !append {
                        let same_view = *view.peek() == this_view && *columns.peek() == page.columns && !rows.peek().is_empty();
                        let diff = if same_view { diff_rows(&rows.peek(), &page.rows, &page.columns, &tiebreak) } else { HashSet::new() };
                        let count = diff.iter().map(|(r, _)| *r).collect::<HashSet<_>>().len();
                        changed.set(diff);
                        changed_rows.set(same_view.then_some(count));
                        if same_view && count > 0 {
                            spawn(async move {
                                tokio::time::sleep(Duration::from_millis(2500)).await;
                                // Unless a newer load has replaced it.
                                if *request.peek() == id {
                                    changed.set(HashSet::new());
                                }
                            });
                        }
                    }
                    view.set(this_view);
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
    // Refresh (button, F5): the rows and, when grouping, the groups.
    let refresh = move || {
        let mut group_reload = group_reload;
        group_reload += 1;
        load(false);
    };

    // Auto refresh: seconds between refreshes while on, and the interval it starts with
    // (the last one picked). The refresh dropdown's position while it is open.
    let mut auto_every = use_signal(|| None::<u64>);
    let mut auto_secs = use_signal(|| 10u64);
    let mut refresh_menu = use_signal(|| None::<(f64, f64)>);
    let mut refresh_anchor = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut toggle_auto = move || {
        let next = if auto_every.peek().is_some() { None } else { Some(*auto_secs.peek()) };
        auto_every.set(next);
    };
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
    use_grid_cleanup(grid_id);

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
    let conn_read_only = state.sessions.read().get(&conn).is_some_and(|s| s.config.safety == Safety::ReadOnly);
    let pk: Option<Vec<String>> = primary_key.read().clone().flatten().filter(|_| !conn_read_only);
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

    // Changes when the grid shows different rows (or columns), so GRID_NAV drops a cell
    // selection that would otherwise stay painted on whatever rows now sit there. An auto
    // refresh that brings back the same rows keeps it.
    let generation = grid_generation(|h| {
        use std::hash::Hash;
        keys.hash(h);
        if pk_index.is_none() {
            rows.read().hash(h);
        }
        for line in &lines {
            match line {
                Line::Loaded(i) => (0u8, *i).hash(h),
                Line::New(n) => (1u8, *n).hash(h),
            }
        }
        shown.hash(h);
    });

    // Primary key of loaded row `i`, read fresh so `copy` stays Copy.
    let keys_of = move |i: usize| -> Option<Option<RowKey>> {
        let pk = primary_key.peek().clone().flatten()?;
        let cols = columns.peek();
        let idx: Option<Vec<usize>> = pk.iter().map(|n| cols.iter().position(|c| &c.name == n)).collect();
        let row = rows.peek().get(i).cloned()?;
        Some(idx.map(|idx| idx.iter().map(|&j| row.get(j).cloned().flatten()).collect()))
    };
    // A read-only connection allows no edits at all.
    let locked = move || state.sessions.peek().get(&conn).is_some_and(|s| s.config.safety == Safety::ReadOnly);
    let add_row = move || {
        if locked() {
            return;
        }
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

    let open_save = move || {
        let mut saving = saving;
        if locked() {
            return;
        }
        if !edits.peek().is_empty() || !new_rows.peek().is_empty() || !deleted.peek().is_empty() {
            saving.set(Some(SaveState::default()));
        }
    };
    let save = move || {
        let (mut saving, mut edits, mut new_rows, mut deleted) = (saving, edits, new_rows, deleted);
        let pk = primary_key.peek().clone().flatten();
        let Some((pool, engine)) = state.sessions.peek().get(&conn).and_then(|s| Some((s.sql()?, s.config.engine))) else { return };
        let all = changes(&edits.peek(), &new_rows.peek(), &deleted.peek(), pk.as_deref(), &columns.peek());
        let table = source.peek().clone();
        let pk_names = pk.clone().unwrap_or_default();
        let reverts = crate::savelog::reverts(&edits.peek(), &deleted.peek(), &pk_names, &columns.peek());
        let doomed = all.deletes.clone();
        saving.set(Some(SaveState { running: true, error: None }));
        spawn(async move {
            // Deleted rows are read whole first, so undo can put them back.
            let gone = deleted_rows(&pool, &table, &doomed).await;
            let started = std::time::Instant::now();
            let result = pool.save_rows(&table, &all, &pk_names).await;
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
                Ok(inserted) => {
                    let undo = gone.and_then(|gone| {
                        crate::savelog::undo_statements(engine, &table, reverts, &gone, &inserted, &pk_names)
                    });
                    let change = SavedChange { at: crate::querylog::now(), summary: crate::savelog::summary(&all), undo, undone: false };
                    let mut saves = saves;
                    saves.write().insert(0, change);
                    // Saved changes are in the database now; Ctrl+Z can't take them back
                    // (the Saves menu can).
                    let (mut history, mut future, mut replaying) = (history, future, replaying);
                    history.write().clear();
                    future.write().clear();
                    replaying.set(true);
                    edits.set(Vec::new());
                    new_rows.set(Vec::new());
                    deleted.set(Vec::new());
                    saving.set(None);
                    // Saved rows may have moved between groups or changed their totals.
                    let mut group_reload = group_reload;
                    group_reload += 1;
                    load(false);
                }
                Err(e) => saving.set(Some(SaveState { running: false, error: Some(e) })),
            }
        });
    };
    // Undo save `i` (the newest still in effect) in one transaction, then reload.
    let undo_save = move |i: usize| {
        let (mut undoing, mut saves) = (undoing, saves);
        let Some(statements) = saves.peek().get(i).and_then(|s| s.undo.clone().ok()) else { return };
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        let database = source.peek().database.clone();
        undoing.set(Some((i, true, None)));
        spawn(async move {
            let started = std::time::Instant::now();
            let result = pool.apply_sql(&database, &statements).await;
            state.log_query(
                conn,
                LogEntry {
                    database: database.clone(),
                    source: "Undo save".into(),
                    sql: statements.iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n"),
                    millis: started.elapsed().as_millis() as u64,
                    affected: result.is_ok().then_some(statements.len() as u64),
                    error: result.as_ref().err().cloned(),
                    ..Default::default()
                },
            );
            match result {
                Ok(()) => {
                    if let Some(s) = saves.write().get_mut(i) {
                        s.undone = true;
                    }
                    undoing.set(None);
                    let mut group_reload = group_reload;
                    group_reload += 1;
                    load(false);
                }
                Err(e) => undoing.set(Some((i, false, Some(e)))),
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

    // The groups: rerun when the grouping or the applied filters change, or on refresh.
    // Not on every row reload, since picking a group reloads the rows.
    let mut grouped = use_resource(move || async move {
        let (group, aggs, _) = (group(), aggs(), group_reload());
        if group.is_empty() && aggs.is_empty() {
            return None;
        }
        let filters: Vec<Filter> = applied().iter().filter_map(|(c, v)| parse_filter(c, v)).collect();
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql())?;
        let table = source.peek().clone();
        let out = pool.aggregate(&table, &filters, &group, &aggs).await;
        let mut group_version = group_version;
        group_version += 1;
        Some(out)
    });
    // Show the rows of group `r` (a row of the groups' output) in the grid.
    let pick_group = move |r: usize| {
        let mut selected_group = selected_group;
        let key = match &*grouped.peek() {
            Some(Some(Ok(out))) => group_key(out, &group.peek(), r),
            _ => None,
        };
        if key.is_some() && *selected_group.peek() != key {
            selected_group.set(key);
            load(false);
        }
    };
    // Keep a group selected while grouping: the first one when the grouping changes or the
    // selected group is gone after a refresh. Back to all rows once grouping is off.
    use_effect(move || {
        let mut selected_group = selected_group;
        let next = match &*grouped.read() {
            Some(Some(Ok(out))) => {
                let keys: Vec<_> = (0..out.rows.len()).filter_map(|r| group_key(out, &group.peek(), r)).collect();
                let current = selected_group.peek().clone();
                if current.as_ref().is_some_and(|c| keys.contains(c)) {
                    return;
                }
                keys.into_iter().next()
            }
            Some(None) => None,
            _ => return,
        };
        if *selected_group.peek() != next {
            selected_group.set(next);
            load(false);
        }
    });

    // Switch to form (F4): one loaded row shown as a list of fields.
    let mut form = use_signal(|| None::<usize>);
    // Ticks once a second while auto refresh is on. A tick is skipped (and the count kept) while
    // the tab is hidden, a page is loading, or a cell, the form view or the save dialog is open,
    // so a refresh never pulls rows out from under the user.
    use_future(move || async move {
        let mut waited = 0u64;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(every) = *auto_every.peek() else {
                waited = 0;
                continue;
            };
            waited += 1;
            let busy = *state.active_tab.peek() != Some(id)
                || *state.form_open.peek()
                || *loading.peek()
                || editing.peek().is_some()
                || editing_new.peek().is_some()
                || saving.peek().is_some()
                || form.peek().is_some();
            if waited >= every && !busy {
                waited = 0;
                refresh();
            }
        }
    });
    // Actions from the grid's right-click menu and shortcuts (`GRID_NAV`).
    use_future(move || async move {
        let mut channel = grid_channel(grid_id);
        while let Ok(m) = channel.recv::<GridAction>().await {
            let (mut hidden, mut deleted, mut new_rows, mut edits, mut filter_text, mut next_new, mut panel_open) =
                (hidden, deleted, new_rows, edits, filter_text, next_new, state.columns_panel_open);
            let column = m.ci.and_then(|ci| columns.peek().get(ci).cloned());
            match m.a.as_str() {
                "refresh" => refresh(),
                "autorefresh" => toggle_auto(),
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
                // Ctrl+V: tab-separated lines (a copied row, or cells from a spreadsheet) fill
                // the cell's row from that column on; a whole copied row fills the row from
                // the first column. Lines past the picked row go into existing rows below
                // it, then into new rows.
                "paste" => {
                    use crate::rowedit::Field;
                    let Some(text) = m.text.filter(|_| !locked()) else { continue };
                    let names: Vec<String> = columns.peek().iter().map(|c| c.name.clone()).collect();
                    // Several cells selected: the pasted value (or block) fills all of them.
                    let fill = m.sel.as_ref().and_then(|s| {
                        crate::rowedit::plan_fill(crate::rowedit::parse_tsv(&text), m.cut.clone(), s.rows.len(), s.cols.len())
                    });
                    if let (Some(fill), Some(sel)) = (fill, m.sel) {
                        let types: Vec<String> = columns.peek().iter().map(|c| c.data_type.clone()).collect();
                        let (mut skipped, mut no_key) = (0, 0);
                        for (&(kind, target), line) in sel.rows.iter().zip(fill) {
                            let cells = sel.cols.iter().copied().zip(line).filter(|(ci, _)| *ci < names.len());
                            if kind == 1 {
                                if let Some(r) = new_rows.write().iter_mut().find(|r| r.id == target) {
                                    for (ci, v) in cells {
                                        let Some(v) = v else {
                                            skipped += 1;
                                            continue;
                                        };
                                        if let Some(slot) = r.values.get_mut(ci) {
                                            *slot = match v {
                                                Field::Text(v) => NewValue::Value(Some(v)),
                                                Field::Null => NewValue::Value(None),
                                                Field::Blank => NewValue::Default,
                                            };
                                        }
                                    }
                                }
                                continue;
                            }
                            let i = target as usize;
                            let Some(Some(key)) = keys_of(i) else {
                                no_key += 1;
                                continue;
                            };
                            if deleted.peek().contains(&key) {
                                continue;
                            }
                            let row = rows.peek().get(i).cloned().unwrap_or_default();
                            for (ci, v) in cells {
                                let Some(v) = v else {
                                    skipped += 1;
                                    continue;
                                };
                                let loaded = row.get(ci).cloned().flatten();
                                let new = match v {
                                    Field::Text(v) => Some(v),
                                    Field::Null | Field::Blank => None,
                                };
                                if editable(&types[ci], loaded.as_deref()) {
                                    record(&mut edits.write(), key.clone(), &names[ci], loaded, new);
                                }
                            }
                        }
                        let mut notes = Vec::new();
                        if skipped > 0 {
                            notes.push(format!("{skipped} cell(s) left out: the grid showed the copied value cut short, so the copy isn't the whole value"));
                        }
                        if no_key > 0 {
                            notes.push(format!("{no_key} row(s) not pasted: rows of a table without a primary key can't be edited"));
                        }
                        paste_note.set((!notes.is_empty()).then(|| notes.join(". ")));
                        continue;
                    }
                    let hidden_now = hidden.peek().clone();
                    let visible: Vec<usize> = (0..names.len()).filter(|&i| !hidden_now.contains(&names[i])).collect();
                    let plan = crate::rowedit::plan_paste(crate::rowedit::parse_tsv(&text), &visible, &names, m.ci, m.cut);
                    let pk = primary_key.peek().clone().flatten().unwrap_or_default();
                    let skip_pk = |ci: usize| plan.copied_rows && pk.contains(&names[ci]);
                    let types: Vec<String> = columns.peek().iter().map(|c| c.data_type.clone()).collect();
                    let loaded_count = rows.peek().len();
                    let more_rows = has_more();
                    let target_new = m.news.first().copied();
                    let target_row = if target_new.is_some() { None } else { m.rows.first().copied() };
                    let mut notes = Vec::new();
                    if plan.skipped > 0 {
                        notes.push(format!("{} value(s) left out: the grid showed them cut short, so the copy isn't the whole value", plan.skipped));
                    }
                    let (mut no_key, mut past_page) = (0, 0);
                    for (k, line) in plan.lines.into_iter().enumerate() {
                        let new_value = |v: Field| match v {
                            Field::Text(v) => NewValue::Value(Some(v)),
                            Field::Null => NewValue::Value(None),
                            Field::Blank => NewValue::Default,
                        };
                        // The picked new row takes the first line.
                        if let (0, Some(rid)) = (k, target_new) {
                            if let Some(r) = new_rows.write().iter_mut().find(|r| r.id == rid) {
                                for (ci, v) in line.into_iter().filter(|(ci, _)| !skip_pk(*ci)) {
                                    if let Some(slot) = r.values.get_mut(ci) {
                                        *slot = new_value(v);
                                    }
                                }
                            }
                            continue;
                        }
                        // Existing rows from the picked one down.
                        if let Some(t) = target_row {
                            let i = t + k;
                            if i < loaded_count {
                                let Some(Some(key)) = keys_of(i) else {
                                    no_key += 1;
                                    continue;
                                };
                                if deleted.peek().contains(&key) {
                                    continue;
                                }
                                let row = rows.peek()[i].clone();
                                for (ci, v) in line.into_iter().filter(|(ci, _)| !skip_pk(*ci)) {
                                    let loaded = row.get(ci).cloned().flatten();
                                    let new = match v {
                                        Field::Text(v) => Some(v),
                                        Field::Null | Field::Blank => None,
                                    };
                                    if editable(&types[ci], loaded.as_deref()) {
                                        record(&mut edits.write(), key.clone(), &names[ci], loaded, new);
                                    }
                                }
                                continue;
                            }
                            // Past the loaded page while the table has more rows: those
                            // lines were meant for rows not loaded, not for new ones.
                            if more_rows {
                                past_page += 1;
                                continue;
                            }
                        }
                        let mut values = vec![NewValue::Default; names.len()];
                        for (ci, v) in line.into_iter().filter(|(ci, _)| !skip_pk(*ci)) {
                            values[ci] = new_value(v);
                        }
                        let id = next_new();
                        next_new += 1;
                        new_rows.write().push(NewRow { id, anchor: None, copy_of: None, values, copied: Vec::new() });
                    }
                    if no_key > 0 {
                        notes.push(format!("{no_key} line(s) not pasted: rows of a table without a primary key can't be edited"));
                    }
                    if past_page > 0 {
                        notes.push(format!("{past_page} line(s) not pasted: they go past the loaded rows (load more rows first)"));
                    }
                    paste_note.set((!notes.is_empty()).then(|| notes.join(". ")));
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
                // The cell cursor moved to another row (reported while the details are open).
                "row" => {
                    if let Some(&i) = m.rows.first() {
                        detail_row.set(Some(i));
                    }
                }
                // Rows elsewhere whose foreign keys point at this row.
                "refs" => {
                    let Some(&i) = m.rows.first() else { continue };
                    let Some(row) = rows.peek().get(i).cloned() else { continue };
                    let values = columns.peek().iter().map(|c| c.name.clone()).zip(row).collect();
                    refs_for.set(Some((format!("row {}", i + 1), values)));
                }
                // F3: the whole value, fetched again by primary key (the grid's is cut short).
                "view" => {
                    let (Some(ci), Some(col), Some(&i)) = (m.ci, column, m.rows.first()) else { continue };
                    let loaded = rows.peek().get(i).and_then(|r| r.get(ci).cloned()).flatten();
                    let title = format!("{} · row {}", col.name, i + 1);
                    let pk = primary_key.peek().clone().flatten();
                    let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql());
                    match (pk, keys_of(i).flatten(), pool) {
                        (Some(pk), Some(key), Some(pool)) => {
                            viewing.set(Some(CellView { title: title.clone(), column: col.clone(), value: None }));
                            let table = source.peek().clone();
                            spawn(async move {
                                let value = crate::cellview::fetch(&pool, &table, &col.name, &pk, &key).await;
                                if let Some(v) = viewing.write().as_mut().filter(|v| v.title == title) {
                                    v.value = Some(value);
                                }
                            });
                        }
                        _ => viewing.set(Some(CellView { title, column: col, value: Some(Ok(loaded)) })),
                    }
                }
                // Double-click or Enter on a cell.
                "edit" => {
                    let Some(ci) = m.ci else { continue };
                    if let Some(&rid) = m.news.first() {
                        editing_new.set(Some((rid, ci)));
                    } else if let Some(&i) = m.rows.first() {
                        let Some(Some(key)) = keys_of(i) else { continue };
                        let loaded = rows.peek().get(i).and_then(|r| r.get(ci).cloned()).flatten();
                        let ty = columns.peek().get(ci).map(|c| c.data_type.clone()).unwrap_or_default();
                        if !deleted.peek().contains(&key) && editable(&ty, loaded.as_deref()) {
                            editing.set(Some((i, ci)));
                        }
                    }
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
                                            if let Some(slot) = r.values.get_mut(ci) {
                                                *slot = NewValue::Value(v);
                                            }
                                        }
                                        editing_new.set(None);
                                    },
                                    on_cancel: move |_| editing_new.set(None),
                                    on_default: move |_| {
                                        if let Some(r) = new_rows.write().iter_mut().find(|r| r.id == rid) {
                                            if let Some(slot) = r.values.get_mut(ci) {
                                                *slot = NewValue::Default;
                                            }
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
        // Borrowed: this runs for every cell on the page.
        let key = keys.get(i).and_then(Option::as_ref);
        let cols = columns.read();
        let Some(column) = cols.get(ci) else { return rsx! {} };
        let edit = key.filter(|_| !pending.is_empty()).and_then(|k| find(&pending, k, &column.name));
        let value = edit.map_or_else(|| loaded.clone(), |e| e.new.clone());
        let can_edit = key.is_some_and(|k| !doomed.contains(k)) && editable(&column.data_type, loaded.as_deref());
        let class = format!(
            "{}{}{}",
            cell_class(ci, value.is_none()),
            if edit.is_some() { " edited-cell" } else { "" },
            if changed.read().contains(&(i, ci)) { " cell-changed" } else { "" }
        );
        if editing() == Some((i, ci)) && can_edit {
            let (key, loaded, name) = (key.cloned().unwrap_or_default(), loaded.clone(), column.name.clone());
            // Put focus back on the cell afterwards, so arrow keys carry on from it.
            // nth-child counts the row-number cell and skips hidden columns.
            let place = shown[..ci].iter().filter(|s| **s).count() + 2;
            let in_form = form.peek().is_some();
            let refocus = move || {
                let target = if in_form {
                    format!("#form-{grid_id} tbody tr[data-ci=\"{ci}\"] > td:nth-child(2)")
                } else {
                    // By row index: new rows sit among the loaded ones, so nth-child would miss.
                    format!("#grid-{grid_id} tbody tr[data-row=\"{i}\"] > td:nth-child({place})")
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
                        error: None,
                        conn,
                        database: table.database.clone(),
                        title: format!("{} · {} row {}", table.display, column.name, i + 1),
                        text,
                        // Editing in the viewer records a pending edit, like the cell editor.
                        on_save: match (can_edit, key.cloned()) {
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
            let all = rows.read();
            let row = all.get(i)?;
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
            // Editing on double-click / Enter and the tooltip come from GRID_NAV.
            td {
                class,
                tabindex: if can_edit { "0" } else { "-1" },
                // A loaded value that may be cut short (or a binary preview): copying it
                // doesn't give the whole value, so a paste skips it.
                "data-cut": edit.is_none() && loaded.is_some()
                    && !editable(&column.data_type, loaded.as_deref()),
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
    let grouping = !group.read().is_empty() || !aggs.read().is_empty();
    // What the rows below the groups are: the selected group's key values.
    let group_caption = selected_group.read().as_ref().filter(|_| grouping).map(|values| {
        let parts: Vec<String> = group
            .read()
            .iter()
            .zip(values)
            .map(|(c, v)| match v {
                Some(v) => format!("{c} = {v}"),
                None => format!("{c} is NULL"),
            })
            .collect();
        if parts.is_empty() { "All rows".to_string() } else { parts.join(" · ") }
    });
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
                if conn_read_only {
                    span {
                        class: "tag",
                        title: "This connection is set to read-only (Edit connection → Safety)",
                        "Read-only connection"
                    }
                } else if read_only {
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
                    Icon { icon: LdUpload }
                    "Export"
                }
                button {
                    class: "btn",
                    title: "Copy the rows (with the filters) to the scratch database, to join them with rows from other connections",
                    disabled: columns.read().is_empty(),
                    onclick: move |_| to_scratch.set(true),
                    Icon { icon: LdFlaskConical }
                    "To scratch"
                }
                button {
                    class: "btn",
                    title: "Add a new row (saved only when you save)",
                    hidden: conn_read_only,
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
                if !saves.read().is_empty() {
                    SavesMenu {
                        saves: saves(),
                        on_undo: move |i| undoing.set(Some((i, false, None))),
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
                    class: if details() { "btn on" } else { "btn" },
                    title: "Show the current row's fields and the rows that refer to it",
                    onclick: move |_| details.toggle(),
                    Icon { icon: LdPanelRightOpen }
                    "Details"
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
                div {
                    class: "split-btn",
                    onmounted: move |e| refresh_anchor.set(Some(e.data())),
                    button {
                        class: if auto_every().is_some() { "btn on" } else { "btn" },
                        title: "Refresh (F5)",
                        onclick: move |_| refresh(),
                        Icon { icon: LdRefreshCw }
                        if let Some(secs) = auto_every() {
                            "Refresh · {secs}s"
                        } else {
                            "Refresh"
                        }
                        // What the last refresh changed (watch mode).
                        if let Some(n) = changed_rows().filter(|n| *n > 0) {
                            span {
                                class: "change-count",
                                title: "Rows that changed in the last refresh",
                                "{n}"
                            }
                        }
                    }
                    button {
                        class: if auto_every().is_some() { "btn split-caret on" } else { "btn split-caret" },
                        title: "Auto refresh",
                        onclick: move |_| async move {
                            let anchor = refresh_anchor.peek().clone();
                            let Some(anchor) = anchor else { return };
                            if let Ok(r) = anchor.get_client_rect().await {
                                refresh_menu.set(Some((r.origin.x, r.origin.y + r.size.height + 4.0)));
                            }
                        },
                        Icon { icon: LdChevronDown }
                    }
                }
                if let Some((x, y)) = refresh_menu() {
                    div {
                        class: "menu-backdrop",
                        onclick: move |_| refresh_menu.set(None),
                        oncontextmenu: move |e| {
                            e.prevent_default();
                            refresh_menu.set(None);
                        },
                    }
                    div {
                        class: "menu refresh-menu",
                        role: "menu",
                        style: "left: {x}px; top: {y}px",
                        tabindex: -1,
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        onkeydown: move |e| {
                            if e.key() == Key::Escape {
                                refresh_menu.set(None);
                            }
                        },
                        button {
                            class: "menu-item",
                            role: "menuitem",
                            onclick: move |_| {
                                refresh_menu.set(None);
                                refresh();
                            },
                            "Refresh"
                            span { class: "menu-key", "F5 | Ctrl+R" }
                        }
                        div { class: "menu-sep" }
                        button {
                            class: "menu-item",
                            role: "menuitem",
                            onclick: move |_| {
                                refresh_menu.set(None);
                                toggle_auto();
                            },
                            if auto_every().is_some() {
                                "Stop auto refresh"
                            } else {
                                "Start auto refresh"
                            }
                            span { class: "menu-key", "Ctrl+Shift+R" }
                        }
                        for (i, secs) in AUTO_REFRESH_SECS.into_iter().enumerate() {
                            button {
                                key: "{secs}",
                                class: if auto_every() == Some(secs) { "menu-item on" } else { "menu-item" },
                                role: "menuitem",
                                onclick: move |_| {
                                    refresh_menu.set(None);
                                    auto_secs.set(secs);
                                    auto_every.set(Some(secs));
                                },
                                match (i, secs) {
                                    (0, 1) => "Refresh every 1 second".to_string(),
                                    (0, _) => format!("Refresh every {secs} seconds"),
                                    _ => format!("…{secs} seconds"),
                                }
                            }
                        }
                    }
                }
                // Icon-only buttons stay together at the right edge.
                div { class: "head-icons",
                    CardsToggle {}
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
            if let Some(note) = paste_note() {
                div { class: "alert warn table-note",
                    Icon { icon: LdCircleAlert }
                    span { class: "spacer", "{note}" }
                    button {
                        class: "icon-btn",
                        title: "Dismiss",
                        onclick: move |_| paste_note.set(None),
                        Icon { icon: LdX }
                    }
                }
            }
            if grouping {
                div { class: "group-panel",
                    div { class: "grouped-head",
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
                                key: "{group:?}{aggs:?}{group_version}",
                                out: out.clone(),
                                on_row: move |r: usize| pick_group(r),
                                current: (0..out.rows.len())
                                    .find(|&r| group_key(out, &group.read(), r) == *selected_group.read()),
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
                    ondoubleclick: move |_| split.set(0.6),
                }
            }
            // The rows: the whole table, or while grouping the selected group's rows.
            div {
                class: if grouping { "rows-pane grouped" } else { "rows-pane" },
                style: if grouping { "height: {split() * 100.0}%" },
                if let Some(caption) = group_caption {
                    div { class: "result-bar muted group-caption",
                        span { class: "section-label", "Rows" }
                        span { class: "ellipsis", title: "{caption}", "{caption}" }
                    }
                }
                if grouping && selected_group.read().is_none() {
                    p { class: "empty table-empty", "Select a group above to see its rows" }
                } else {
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
                            // After the grid on screen (CSS order), but here so it isn't
                            // remounted with the grid.
                            if details() {
                                {
                                    let row_count = rows.read().len();
                                    let at = detail_row().filter(|&i| i < row_count);
                                    let values = at
                                        .map(|i| {
                                            columns
                                                .read()
                                                .iter()
                                                .map(|c| c.name.clone())
                                                .zip(rows.read()[i].iter().cloned())
                                                .collect::<Vec<_>>()
                                        });
                                    let label = at.map(|i| format!("row {}", i + 1)).unwrap_or_default();
                                    rsx! {
                                        crate::details::RowDetails {
                                            conn,
                                            table: source(),
                                            columns: columns(),
                                            values,
                                            label,
                                            on_close: move |_| details.set(false),
                                        }
                                    }
                                }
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
                                                            span { class: "col-name",
                                                                "{c.name}"
                                                            }
                                                            span { class: "col-type",
                                                                "{c.data_type}"
                                                            }
                                                        }
                                                        {render_cell(fi, ci, &rows.read()[fi].get(ci).cloned().flatten())}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            div {
                                class: "grid-wrap",
                                class: if (state.cards)() { "cards" },
                                hidden: form_row.is_some(),
                                table {
                                    class: "grid",
                                    id: "grid-{grid_id}",
                                    "data-grid": "{grid_id}",
                                    "data-kind": "table",
                                    "data-track-row": if details() { "true" },
                                    "data-editable": "{pk_index.is_some()}",
                                    "data-dirty": "{change_count > 0}",
                                    "data-filtered": "{active_filters > 0}",
                                    thead {
                                        tr {
                                            th { class: "rownum",
                                                ColumnsToggle {}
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
                                                        // Selection stats sum numeric columns only (GRID_NAV).
                                                        "data-num": "{engine.is_some_and(|e| is_numeric(e, &c.data_type))}",
                                                        class: "{cell_class(ci, false)}",
                                                        class: if menu() == Some(ci) { "menu-open" },
                                                        class: if date_pick() == Some(ci) { "menu-open" },
                                                        div {
                                                            class: "col-head",
                                                            title: "{c.name} · {c.data_type}",
                                                            span { class: "col-name",
                                                                "{c.name}"
                                                            }
                                                            span { class: "col-type",
                                                                "{c.data_type}"
                                                            }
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
                                                                on_profile: {
                                                                    let (name, numeric) = (
                                                                        c.name.clone(),
                                                                        engine.is_some_and(|e| is_numeric(e, &c.data_type)),
                                                                    );
                                                                    move |_| {
                                                                        let name = name.clone();
                                                                        profiling.set(Some((name.clone(), None)));
                                                                        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else {
                                                                            return
                                                                        };
                                                                        let mut filters: Vec<Filter> = applied
                                                                            .peek()
                                                                            .iter()
                                                                            .filter_map(|(col, input)| parse_filter(col, input))
                                                                            .collect();
                                                                        filters.extend(group_filters());
                                                                        let table = source.peek().clone();
                                                                        spawn(async move {
                                                                            let p = crate::profile::for_table(
                                                                                    &pool,
                                                                                    &table,
                                                                                    &filters,
                                                                                    &name,
                                                                                    numeric,
                                                                                )
                                                                                .await;
                                                                            if profiling
                                                                                .peek()
                                                                                .as_ref()
                                                                                .is_some_and(|(n, r)| *n == name && r.is_none())
                                                                            {
                                                                                profiling.set(Some((name, Some(p))));
                                                                            }
                                                                        });
                                                                    }
                                                                },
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
                                                        FilterInput {
                                                            column: c.name.clone(),
                                                            filter_text,
                                                            applied,
                                                            on_apply: move |_| apply(),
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
                                    tbody { "data-gen": "{generation}",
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
                                                        // Row actions live in the right-click menu and shortcuts (Ctrl+Delete, Ctrl+Shift+C).
                                                        td { class: "rownum", "{i + 1}" }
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
                }
            }
            if let Some(view) = viewing() {
                CellViewer { view, on_close: move |_| viewing.set(None) }
            }
            if let Some((column, profile)) = profiling() {
                crate::profile::ProfileDialog {
                    column,
                    profile,
                    on_close: move |_| profiling.set(None),
                }
            }
            if let Some((i, running, error)) = undoing() {
                if let Some(change) = saves.read().get(i).cloned() {
                    UndoSaveDialog {
                        change,
                        running,
                        error,
                        on_cancel: move |_| undoing.set(None),
                        on_run: move |_| undo_save(i),
                    }
                }
            }
            if let Some((title, values)) = refs_for() {
                ReferencedBy {
                    conn,
                    table: table.clone(),
                    values,
                    title,
                    on_close: move |_| refs_for.set(None),
                }
            }
            if to_scratch() {
                crate::scratch::SendToScratch {
                    name: source.read().name.clone(),
                    source: crate::scratch::Source::Table {
                        conn,
                        table: source(),
                        filters: applied
                            .read()
                            .iter()
                            .filter_map(|(c, v)| parse_filter(c, v))
                            .chain(group_filters())
                            .collect::<Vec<_>>(),
                        sort: sort(),
                    },
                    on_close: move |_| to_scratch.set(false),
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
    /// "Profile column" (profile.rs).
    #[props(default)]
    on_profile: Option<EventHandler<()>>,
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
            if let Some(on_profile) = on_profile {
                button {
                    class: "menu-item",
                    title: "Empty values, distinct values, most common, min / max and distribution",
                    onclick: move |_| {
                        on_close.call(());
                        on_profile.call(());
                    },
                    Icon { icon: LdBarChart3 }
                    "Profile column"
                }
            }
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
/// Auto-refresh intervals offered in the refresh dropdown, in seconds.
const AUTO_REFRESH_SECS: [u64; 6] = [1, 5, 10, 15, 30, 60];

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
    /// Pasted text (`paste`).
    #[serde(default)]
    pub text: Option<String>,
    /// For a paste of what the grid last copied: per line and field, 1 if the grid showed
    /// it cut short, 2 if it was NULL, 0 otherwise.
    #[serde(default)]
    pub cut: Option<Vec<Vec<u8>>>,
    /// For a paste into a selection of several cells: its rows, top to bottom, and columns.
    #[serde(default)]
    pub sel: Option<PasteSelection>,
}

/// The selected cells a paste fills (`GridAction::sel`).
#[derive(serde::Deserialize)]
pub(crate) struct PasteSelection {
    /// Per selected row: `[0, index]` for a loaded row, `[1, id]` for a new one.
    pub rows: Vec<(u8, u64)>,
    /// Grid column indices, left to right.
    pub cols: Vec<usize>,
}

/// Receives the actions of the grid marked `data-grid="{grid_id}"`.
pub(crate) fn grid_channel(grid_id: u64) -> document::Eval {
    document::eval(&format!("(window.__nidoranGrids ??= {{}})[{grid_id}] = (m) => dioxus.send(m);"))
}

/// Cells of `new` that differ from `old` (same columns), as (row index in `new`, column).
/// Rows are matched by the key columns `key` when given and found, else by position; a
/// row with no match counts as changed in every column.
fn diff_rows(old: &[Vec<Option<String>>], new: &[Vec<Option<String>>], columns: &[Column], key: &[String]) -> HashSet<(usize, usize)> {
    let idx: Option<Vec<usize>> =
        (!key.is_empty()).then(|| key.iter().map(|k| columns.iter().position(|c| &c.name == k)).collect()).flatten();
    type Row = Vec<Option<String>>;
    let mut out = HashSet::new();
    let by_key: Option<HashMap<Row, &Row>> =
        idx.as_ref().map(|idx| old.iter().map(|r| (idx.iter().map(|&i| r.get(i).cloned().flatten()).collect(), r)).collect());
    for (n, row) in new.iter().enumerate() {
        let before = match (&idx, &by_key) {
            (Some(idx), Some(map)) => map.get(&idx.iter().map(|&i| row.get(i).cloned().flatten()).collect::<Vec<_>>()).copied(),
            _ => old.get(n),
        };
        for ci in 0..row.len() {
            if before.is_none_or(|b| b.get(ci) != row.get(ci)) {
                out.insert((n, ci));
            }
        }
    }
    out
}

/// A fingerprint of what a grid shows, for its tbody's `data-gen` (see `GRID_NAV`).
pub(crate) fn grid_generation(feed: impl FnOnce(&mut std::collections::hash_map::DefaultHasher)) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    feed(&mut h);
    h.finish()
}

/// Unregisters a grid's [`grid_channel`] when the grid goes away (result grids get a new id
/// per run, so they'd otherwise pile up).
pub(crate) fn use_grid_cleanup(grid_id: u64) {
    use_drop(move || {
        let _ = document::eval(&format!("if (window.__nidoranGrids) delete window.__nidoranGrids[{grid_id}];"));
    });
}

/// Key values (one per grouped column) of row `r` of the groups' output.
fn group_key(out: &QueryOutput, group: &[String], r: usize) -> Option<Vec<Option<String>>> {
    let row = out.rows.get(r)?;
    group.iter().map(|g| Some(row.get(out.columns.iter().position(|c| c == g)?)?.clone())).collect()
}

/// Filter input matching exactly `value`.
// shortcut: a value with a comma becomes several `=` values (the syntax splits on commas).
/// The whole rows of `table` with primary keys `keys` (columns and values, generated
/// columns left out, since they can't be inserted), for undoing their deletion.
async fn deleted_rows(
    pool: &crate::db::Pool,
    table: &TableRef,
    keys: &[Vec<crate::db::CellValue>],
) -> Result<Vec<(Vec<Column>, Vec<Option<String>>)>, String> {
    struct One(Vec<Column>, Option<Vec<Option<String>>>);
    impl crate::db::RowSink for One {
        fn columns(&mut self, c: &[Column]) -> Result<(), String> {
            self.0 = c.to_vec();
            Ok(())
        }
        fn row(&mut self, v: Vec<Option<String>>) -> Result<(), String> {
            self.1 = Some(v);
            Ok(())
        }
    }
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let generated: Vec<String> = pool
        .structure(table)
        .await
        .map_err(|e| format!("Couldn't read the table's columns before deleting: {e}"))?
        .columns
        .into_iter()
        .filter(|c| !c.computed.is_empty())
        .map(|c| c.name)
        .collect();
    let mut out = Vec::new();
    for key in keys {
        let filters: Vec<Filter> = key
            .iter()
            .map(|k| match &k.value {
                Some(v) => Filter { column: k.column.clone(), op: FilterOp::Eq, values: vec![v.clone()] },
                None => Filter { column: k.column.clone(), op: FilterOp::IsNull, values: Vec::new() },
            })
            .collect();
        let mut one = One(Vec::new(), None);
        pool.export_rows(table, &filters, None, None, &mut one)
            .await
            .map_err(|e| format!("Couldn't read a row before deleting it: {e}"))?;
        let values = one.1.ok_or("A deleted row wasn't there to read")?;
        let (cols, values) = one.0.into_iter().zip(values).filter(|(c, _)| !generated.contains(&c.name)).unzip();
        out.push((cols, values));
    }
    Ok(out)
}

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
    let state = use_context::<AppState>();
    let mut open = state.columns_panel_open;
    let query = use_signal(String::new);
    let mut new_column = use_signal(|| None::<String>);
    // Ctrl+F's picker (finder.rs) reads this panel's columns from `data-columns` and sends
    // the pick back through `AppState.column_request` with this id.
    let panel_id = use_hook(|| NEXT_GRID_ID.fetch_add(1, Ordering::Relaxed));
    use_effect(move || {
        let request = (state.column_request)();
        if let Some((_, name)) = request.filter(|(p, _)| *p == panel_id) {
            let mut slot = state.column_request;
            slot.set(None);
            on_focus.call(name);
        }
    });
    let columns_json = serde_json::to_string(
        &columns.iter().map(|c| (c.name.as_str(), c.data_type.as_str(), hidden.read().contains(&c.name))).collect::<Vec<_>>(),
    )
    .unwrap_or_default();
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
        aside {
            class: if open() { "col-panel" } else { "col-panel collapsed" },
            "data-panel": "{panel_id}",
            "data-columns": "{columns_json}",
            button {
                class: "icon-btn col-rail",
                title: "Show columns panel",
                // Clipped away when collapsed; kept for the Ctrl+F script, which clicks it.
                tabindex: "-1",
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
/// A column's filter box. Its own component so typing re-renders only this input, not the
/// grid (which, for wide tables, is thousands of cells).
#[component]
pub(crate) fn FilterInput(
    column: String,
    filter_text: Signal<HashMap<String, String>>,
    applied: Signal<HashMap<String, String>>,
    on_apply: EventHandler<()>,
) -> Element {
    let (typed, set) = (column.clone(), column.clone());
    rsx! {
        input {
            class: filter_class(&column, &filter_text.read(), &applied.read()),
            r#type: "text",
            placeholder: "Filter…",
            title: FILTER_HELP,
            spellcheck: false,
            autocomplete: "off",
            autocapitalize: "off",
            value: filter_text.read().get(&typed).cloned().unwrap_or_default(),
            oninput: move |e: FormEvent| {
                filter_text.write().insert(set.clone(), e.value());
            },
            onkeydown: move |e: KeyboardEvent| match e.key() {
                Key::Enter => on_apply.call(()),
                Key::Escape => {
                    filter_text.write().remove(&column);
                    on_apply.call(());
                }
                _ => {}
            },
        }
    }
}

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

/// Grid keyboard and selection behaviour (installed once for every grid). Only acts on a
/// focused cell, so keys inside an editor still move the caret.
///
/// Selection is a rectangle of cells from an anchor cell to the focused one:
/// - Mouse: Shift+click or drag over cells; click a row number for the row, a column header
///   for the column (Shift extends either); click the `#` header for everything.
/// - Keys: Shift+arrows / Home / End (with Ctrl: to the edge), Ctrl+A all, Shift+Space whole
///   rows, Ctrl+Space whole columns, Escape clears. Ctrl+arrows / Home / End jump to the edge.
///
/// Selected cells carry `data-sel`, rows taken whole `data-selected` (row actions and Ctrl+C
/// use the selected rows and columns); re-renders leave attributes alone (unlike `class`).
/// Several selected cells show their count, and the sum, average, min and max of the
/// numeric columns (header `data-num`), in a box over the grid's corner.
const GRID_NAV: &str = r#"
if (!window.__nidoranGridNav) {
  window.__nidoranGridNav = true;
  const rowsOf = (tbody) => Array.from(tbody.children);
  // [row, column] of a data cell in its tbody.
  const pos = (td) => [rowsOf(td.parentElement.parentElement).indexOf(td.parentElement), dataCells(td.parentElement).indexOf(td)];
  const cellAt = (tbody, r, c) => { const tr = rowsOf(tbody)[r]; return tr ? dataCells(tr)[c] : undefined; };
  const width = (tbody) => tbody.firstElementChild ? dataCells(tbody.firstElementChild).length : 0;
  const unpaint = (tbody) => {
    tbody.querySelectorAll('tr[data-selected]').forEach((r) => r.removeAttribute('data-selected'));
    tbody.querySelectorAll('td[data-sel]').forEach((c) => c.removeAttribute('data-sel'));
  };
  const clear = (tbody) => {
    unpaint(tbody);
    tbody.__range = null;
    tbody.__whole = null;
    stats(tbody);
  };
  const paint = (tbody, r0, c0, r1, c1) => {
    unpaint(tbody);
    if (r0 > r1) [r0, r1] = [r1, r0];
    if (c0 > c1) [c0, c1] = [c1, c0];
    const rows = rowsOf(tbody);
    const whole = c0 === 0 && c1 >= width(tbody) - 1;
    for (let r = r0; r <= r1 && r < rows.length; r++) {
      const cells = dataCells(rows[r]);
      for (let c = c0; c <= c1 && c < cells.length; c++) cells[c].setAttribute('data-sel', '');
      if (whole) rows[r].setAttribute('data-selected', '');
    }
    tbody.__range = { r0, c0, r1, c1 };
    stats(tbody);
  };
  // A grid's tbody gets a new data-gen when it shows other rows: drop the selection, which
  // is painted on the (reused) row elements and would now cover rows nobody picked.
  new MutationObserver((muts) => {
    for (const m of muts) {
      const tb = m.target;
      if (tb.__range || tb.__anchor) {
        tb.__anchor = null;
        tb.__whole = null;
        clear(tb);
      }
    }
  }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['data-gen'] });
  const anchored = (tbody) => tbody.__anchor && tbody.contains(tbody.__anchor);
  // Selects from the anchor to `td`, across whole rows or columns in those modes.
  const extend = (tbody, td) => {
    if (!anchored(tbody)) tbody.__anchor = td;
    let [r0, c0] = pos(tbody.__anchor), [r1, c1] = pos(td);
    if (tbody.__whole === 'rows') { c0 = 0; c1 = width(tbody) - 1; }
    if (tbody.__whole === 'cols') { r0 = 0; r1 = rowsOf(tbody).length - 1; }
    paint(tbody, r0, c0, r1, c1);
  };
  const selectAll = (tbody) => {
    const first = cellAt(tbody, 0, 0);
    if (!first) return;
    tbody.__whole = null;
    tbody.__anchor = first;
    paint(tbody, 0, 0, rowsOf(tbody).length - 1, width(tbody) - 1);
  };
  const inRange = (td) => {
    if (!td) return false;
    if (td.classList.contains('rownum')) return td.parentElement.hasAttribute('data-selected');
    const range = td.closest('tbody').__range;
    if (!range) return false;
    const [r, c] = pos(td);
    return r >= range.r0 && r <= range.r1 && c >= range.c0 && c <= range.c1;
  };
  // The selected rows (none without a selection), and the [first, last] selected columns.
  const selRows = (tbody) => tbody.__range ? rowsOf(tbody).slice(tbody.__range.r0, tbody.__range.r1 + 1) : [];
  const selCols = (tbody) => tbody.__range ? [tbody.__range.c0, tbody.__range.c1] : null;
  const selCells = (tbody) => Array.from(tbody.querySelectorAll('td[data-sel]'));
  const fmt = (n) => Number(n.toPrecision(12)).toLocaleString(undefined, { maximumFractionDigits: 10 });
  const stats = (tbody) => {
    const wrap = tbody.closest('.grid-wrap');
    const host = wrap && wrap.parentElement;
    if (!host) return;
    let box = host.querySelector(':scope > .sel-stats');
    const range = tbody.__range;
    if (!range || (range.r0 === range.r1 && range.c0 === range.c1)) {
      if (box) box.remove();
      if (tbody.__watch) { tbody.__watch.disconnect(); tbody.__watch = null; }
      return;
    }
    const head = tbody.closest('table').querySelector('thead tr');
    const numeric = head ? dataCells(head).map((th) => th.dataset.num === 'true') : [];
    const rows = selRows(tbody);
    let count = 0, nums = 0, sum = 0, min = Infinity, max = -Infinity;
    for (const tr of rows) {
      const cells = dataCells(tr);
      for (let c = range.c0; c <= range.c1 && c < cells.length; c++) {
        const v = cellValue(cells[c]);
        if (v === null) continue;
        count++;
        const n = numeric[c] && v.trim() !== '' ? Number(v) : NaN;
        if (!isFinite(n)) continue;
        nums++;
        sum += n;
        if (n < min) min = n;
        if (n > max) max = n;
      }
    }
    const lines = [['Rows', rows.length.toLocaleString()], ['Count', count.toLocaleString()]];
    if (nums) lines.push(['Sum', fmt(sum)], ['Avg', fmt(sum / nums)], ['Min', fmt(min)], ['Max', fmt(max)]);
    if (!box) {
      box = Object.assign(document.createElement('div'), { className: 'sel-stats' });
      if (getComputedStyle(host).position === 'static') host.style.position = 'relative';
      host.appendChild(box);
    }
    box.replaceChildren(...lines.map(([k, v]) => {
      const line = document.createElement('div');
      line.append(Object.assign(document.createElement('span'), { textContent: k }), Object.assign(document.createElement('b'), { textContent: v }));
      return line;
    }));
    // Keep the numbers current when rows reload or a cell is edited.
    if (!tbody.__watch) {
      let timer;
      tbody.__watch = new MutationObserver(() => {
        clearTimeout(timer);
        timer = setTimeout(() => stats(tbody), 100);
      });
      tbody.__watch.observe(tbody, { childList: true, subtree: true, characterData: true });
    }
  };
  // Column header: select the column (Shift extends over columns); `#` selects everything.
  const headerDown = (e, th) => {
    if (e.button !== 0 || e.target.closest('button, input, select, textarea, .col-menu, .menu')) return;
    const grid = th.closest('[data-grid]');
    const tbody = th.closest('table').querySelector('tbody');
    if (!grid || grid.dataset.kind === 'form' || !tbody || !tbody.firstElementChild) return;
    e.preventDefault();
    if (th.classList.contains('rownum')) {
      selectAll(tbody);
      return;
    }
    const top = cellAt(tbody, 0, dataCells(th.parentElement).indexOf(th));
    if (!top) return;
    if (!(e.shiftKey && anchored(tbody))) tbody.__anchor = top;
    tbody.__whole = 'cols';
    extend(tbody, top);
    top.focus({ preventScroll: true });
  };
  // The tbody a mouse selection is being dragged in.
  let dragging = null;
  document.addEventListener('mousedown', (e) => {
    if (!e.target.closest || e.target.closest('.sel-stats')) return;
    const th = e.target.closest('.grid thead th');
    const td = e.target.closest('.grid tbody td');
    if (!td && !th) {
      document.querySelectorAll('.grid tbody').forEach(clear);
      return;
    }
    if (th) {
      headerDown(e, th);
      return;
    }
    // Right-click keeps the selection it lands in, for the menu.
    if (e.button === 2 && inRange(td)) return;
    const tbody = td.closest('tbody');
    if (td.classList.contains('rownum')) {
      const first = dataCells(td.parentElement)[0];
      if (!first || e.target.closest('button, input')) return;
      e.preventDefault();
      if (!(e.shiftKey && anchored(tbody))) tbody.__anchor = first;
      tbody.__whole = 'rows';
      extend(tbody, first);
      first.focus({ preventScroll: true });
    } else if (e.shiftKey && anchored(tbody)) {
      e.preventDefault(); // no text selection
      extend(tbody, td);
      td.focus({ preventScroll: true });
    } else {
      clear(tbody);
      tbody.__anchor = td;
      if (e.button === 0) {
        dragging = tbody;
        tbody.__last = td;
      }
    }
  });
  // Dragging from one cell into another selects cells; within one cell it selects text.
  document.addEventListener('mousemove', (e) => {
    if (!dragging) return;
    if (!(e.buttons & 1)) {
      dragging = null;
      return;
    }
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    if (!td || td.classList.contains('rownum') || td.closest('tbody') !== dragging || td === dragging.__last) return;
    dragging.__last = td;
    window.getSelection().removeAllRanges();
    dragging.classList.add('selecting');
    extend(dragging, td);
  });
  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging.classList.remove('selecting');
    dragging = null;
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
  // Only columns `cols` ([first, last]) when given.
  const pick = (list, cols) => (cols ? list.slice(cols[0], cols[1] + 1) : list);
  // What the last copy put on the clipboard, and which of its fields were cut short in the
  // grid (`data-cut`), so a paste of that text can skip them.
  let lastCopy = null, lastCut = null;
  // Per field: 1 cut short, 2 NULL, 0 a whole value.
  const cutOf = (cells) => cells.map((c) => (c.getAttribute('data-cut') === 'true' ? 1 : c.classList.contains('null') ? 2 : 0));
  const delimited = (sep, rows, headers, cols) => {
    lastCut = rows.map((r) => cutOf(pick(dataCells(r), cols)));
    if (headers) lastCut.unshift(pick(headers, cols).map(() => 0));
    const q = quote(sep);
    const lines = rows.map((r) => pick(dataCells(r), cols).map((c) => q(cellValue(c))).join(sep));
    if (headers) lines.unshift(pick(headers, cols).map(q).join(sep));
    return lines.join('\n');
  };
  const headerNames = (tbody) => {
    const tr = tbody.closest('table').querySelector('thead tr');
    return tr ? dataCells(tr).map((th) => (th.querySelector('.col-name') || th).textContent) : [];
  };
  // Copies through a temporary textarea, then gives focus back so the grid keys keep working.
  const copyText = (text) => {
    lastCopy = { text: text.replace(/\r\n/g, '\n'), cut: lastCut };
    lastCut = null;
    const back = document.activeElement;
    const ta = Object.assign(document.createElement('textarea'), { value: text });
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    ta.remove();
    if (back && back.focus) back.focus({ preventScroll: true });
  };
  // Brief confirmation on what was copied.
  const flash = (els) => {
    els.forEach((el) => el.setAttribute('data-copied', ''));
    setTimeout(() => els.forEach((el) => el.removeAttribute('data-copied')), 400);
  };
  // Grid actions run in Rust: each grid registers a sender in __nidoranGrids under its
  // data-grid id. The target is the selected rows, else the cell's row.
  const send = (grid, a, td) => {
    const f = window.__nidoranGrids && window.__nidoranGrids[grid.dataset.grid];
    if (!f) return;
    const tbody = grid.querySelector('tbody');
    const sel = tbody ? selRows(tbody) : [];
    const own = td && td.parentElement;
    const trs = a === 'edit' || (td && !inRange(td)) ? [own] : sel.length ? sel : own ? [own] : [];
    const ids = (k) => [...new Set(trs.map((r) => r.dataset[k]).filter((v) => v !== undefined).map(Number))];
    f({ a, rows: ids('row'), news: ids('new'), ci: td ? colIndex(td) : null });
  };
  // Grids that follow the current row (the groups list): report the row whose cell gets
  // focus, by click or arrow keys.
  // Mousedown too, for cells that can't take focus (the row number).
  const trackRow = (e) => {
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    const grid = td && td.closest('[data-track-row]');
    const f = grid && window.__nidoranGrids && window.__nidoranGrids[grid.dataset.grid];
    const row = td && td.parentElement.dataset.row;
    if (f && row !== undefined) f({ a: 'row', rows: [Number(row)], news: [], ci: null });
  };
  document.addEventListener('focusin', trackRow);
  document.addEventListener('mousedown', trackRow);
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
    '+f5': 'refresh', 'C+r': 'refresh', 'CS+r': 'autorefresh', '+f4': 'form', 'C+l': 'panel', 'C+delete': 'delete',
    '+insert': 'new', 'CS+c': 'clone', 'C+0': 'null', 'C+h': 'hide', 'CS+f': 'filter', 'CS+e': 'clearfilter',
    '+f3': 'view',
  };
  const CELL_ONLY = ['null', 'hide', 'filter', 'view'];
  document.addEventListener('keydown', (e) => {
    if (e.altKey) return;
    const combo = (e.ctrlKey || e.metaKey ? 'C' : '') + (e.shiftKey ? 'S' : '') + '+' + e.key.toLowerCase();
    const a = SHORTCUTS[combo];
    if (!a) return;
    // Never let F5 / Ctrl+R reload the app's page.
    if (a === 'refresh' || a === 'autorefresh') e.preventDefault();
    const t = e.target;
    if (!t || !t.closest || t.closest('input, textarea, select, [contenteditable=""], [contenteditable=true]')) return;
    const td = t.closest('.grid tbody td');
    // Without a focused cell: the visible row grid, ahead of a grouped tab's list of groups.
    const visible = Array.from(document.querySelectorAll('.main [data-grid]')).filter((g) => g.offsetParent !== null);
    const grid = td ? td.closest('[data-grid]') : visible.find((g) => g.dataset.kind === 'table') || visible[0];
    if (!grid || (!td && CELL_ONLY.includes(a))) return;
    e.preventDefault();
    send(grid, a, td);
  });
  // Grids have thousands of cells, so cells carry no listeners or tooltips of their own:
  // double-click edits through `send`, and a cut-off value gets its tooltip on hover.
  document.addEventListener('dblclick', (e) => {
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    if (!td || td.classList.contains('json-cell') || td.classList.contains('editing') || e.target.closest('button, input')) return;
    const grid = td.closest('[data-grid]');
    if (grid) send(grid, 'edit', td);
  });
  document.addEventListener('mouseover', (e) => {
    const td = e.target.closest ? e.target.closest('.grid tbody td') : null;
    if (!td || td.classList.contains('json-cell') || td.classList.contains('rownum')) return;
    td.title = td.scrollWidth > td.clientWidth ? td.textContent : '';
  });
  // Lucide icons for the right-click menu (same set as the Rust side's dioxus-free-icons).
  const ICONS = {
    refresh: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>',
    timer: '<path d="M10 2h4"/><path d="M12 14v-4"/><path d="M4 13a8 8 0 0 1 8-7 8 8 0 1 1-5.3 14L4 17.6"/><path d="M9 17H4v5"/>',
    copy: '<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
    clipboard: '<rect width="8" height="4" x="8" y="2" rx="1" ry="1"/><path d="M16 4h2a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h2"/><path d="M12 11h4"/><path d="M12 16h4"/><path d="M8 11h.01"/><path d="M8 16h.01"/>',
    table: '<path d="M12 3v18"/><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/>',
    csv: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M8 13h2"/><path d="M14 13h2"/><path d="M8 17h2"/><path d="M14 17h2"/>',
    braces: '<path d="M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1"/><path d="M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"/>',
    form: '<path d="M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.375 2.625a2.121 2.121 0 1 1 3 3L12 15l-4 1 1-4Z"/>',
    link: '<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>',
    panel: '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>',
    save: '<path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7"/><path d="M7 3v4a1 1 0 0 0 1 1h7"/>',
    trash: '<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/>',
    plus: '<path d="M5 12h14"/><path d="M12 5v14"/>',
    clone: '<line x1="15" x2="15" y1="12" y2="18"/><line x1="12" x2="18" y1="15" y2="15"/><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
    ban: '<circle cx="12" cy="12" r="10"/><path d="m4.9 4.9 14.2 14.2"/>',
    eye: '<path d="M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7Z"/><circle cx="12" cy="12" r="3"/>',
    search: '<path d="M21 6H3"/><path d="M10 12H3"/><path d="M10 18H3"/><circle cx="17" cy="15" r="3"/><path d="m21 19-1.9-1.9"/>',
    eyeoff: '<path d="M9.88 9.88a3 3 0 1 0 4.24 4.24"/><path d="M10.73 5.08A10.43 10.43 0 0 1 12 5c7 0 10 7 10 7a13.16 13.16 0 0 1-1.67 2.68"/><path d="M6.61 6.61A13.526 13.526 0 0 0 2 12s3 7 10 7a9.74 9.74 0 0 0 5.39-1.61"/><line x1="2" x2="22" y1="2" y2="22"/>',
    filter: '<polygon points="22 3 2 3 10 12.46 10 19 14 21 14 12.46 22 3"/>',
    filterx: '<path d="M13.013 3H2l8 9.46V19l4 2v-8.54l.9-1.055"/><path d="m22 3-5 5"/><path d="m17 3 5 5"/>',
    undo: '<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5v0a5.5 5.5 0 0 1-5.5 5.5H11"/>',
    select: '<path d="M5 3a2 2 0 0 0-2 2"/><path d="M19 3a2 2 0 0 1 2 2"/><path d="m12 12 4 10 1.7-4.3L22 16Z"/><path d="M5 21a2 2 0 0 1-2-2"/><path d="M9 3h1"/><path d="M9 21h2"/><path d="M14 3h1"/><path d="M3 9v1"/><path d="M21 9v2"/><path d="M3 14v1"/>',
  };
  const icon = (name) => {
    const span = Object.assign(document.createElement('span'), { className: 'menu-icon' });
    span.innerHTML = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round">' + ICONS[name] + '</svg>';
    return span;
  };
  // The cards' swipe sheet (CARDS_JS, evaluated after this) uses the same icons.
  window.__nidoranMenuIcon = icon;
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
    if (!inRange(td)) {
      clear(tbody);
      tbody.__anchor = td.classList.contains('rownum') ? dataCells(tr)[0] : td;
    }
    const sel = selRows(tbody);
    const rows = sel.length ? sel : [tr];
    const cols = selCols(tbody);
    const marked = sel.length ? selCells(tbody) : rows;
    const kind = grid.dataset.kind; // table, form or result
    const table = kind !== 'result';
    const form = kind === 'form';
    const locked = grid.dataset.editable !== 'true';
    const copy = (text, els) => () => { copyText(text()); flash(els || marked); };
    const act = (a) => () => send(grid, a, td);
    const copyCell = ['Copy cell', null, copy(() => { lastCut = [cutOf([td])]; return cellValue(td) ?? ''; }, [td]), null, false, 'copy'];
    const items = [
      table && ['Refresh', 'F5 | Ctrl+R', act('refresh'), null, false, 'refresh'],
      kind === 'table' && ['Toggle auto refresh', 'Ctrl+Shift+R', act('autorefresh'), null, false, 'timer'],
      form ? copyCell : ['Copy without headers', 'Ctrl+C', copy(() => delimited('\t', rows, null, cols)), null, false, 'copy'],
      !form && ['Copy advanced', null, null, [
        copyCell,
        ['Copy with headers', null, copy(() => delimited('\t', rows, headerNames(tbody), cols)), null, false, 'table'],
        ['Copy as CSV', null, copy(() => delimited(',', rows, headerNames(tbody), cols)), null, false, 'csv'],
        ['Copy as JSON', null, copy(() => {
          const names = pick(headerNames(tbody), cols);
          const objs = rows.map((r) => Object.fromEntries(pick(dataCells(r), cols).map((c, i) => [names[i], cellValue(c)])));
          return JSON.stringify(objs.length === 1 ? objs[0] : objs, null, 2);
        }), null, false, 'braces'],
      ], false, 'clipboard'],
      table && [form ? 'Switch to grid' : 'Switch to form', 'F4', act('form'), null, false, form ? 'table' : 'form'],
      table && ['Referenced by…', null, act('refs'), null, false, 'link'],
      ['Toggle left panel', 'Ctrl+L', act('panel'), null, false, 'panel'],
      table && '-',
      table && ['Save', 'Ctrl+S', act('save'), null, grid.dataset.dirty !== 'true', 'save'],
      table && ['Delete row(s)', 'Ctrl+Delete', act('delete'), null, locked, 'trash'],
      table && ['New row', 'Insert', act('new'), null, false, 'plus'],
      table && ['Clone row(s)', 'Ctrl+Shift+C', act('clone'), null, locked, 'clone'],
      table && ['Set NULL', 'Ctrl+0', act('null'), null, locked, 'ban'],
      '-',
      ['View full value', 'F3', act('view'), null, false, 'eye'],
      ['Find column', 'Ctrl+F', () => findColumn(grid), null, false, 'search'],
      ['Hide column', 'Ctrl+H', act('hide'), null, false, 'eyeoff'],
      ['Filter selected value', 'Ctrl+Shift+F', act('filter'), null, false, 'filter'],
      ['Clear filter', 'Ctrl+Shift+E', act('clearfilter'), null, grid.dataset.filtered !== 'true', 'filterx'],
      '-',
      ['Select all', 'Ctrl+A', () => selectAll(tbody), null, false, 'select'],
    ].filter(Boolean);
    const build = (list, cls) => {
      const menu = Object.assign(document.createElement('div'), { className: cls, tabIndex: -1 });
      menu.setAttribute('role', 'menu');
      for (const item of list) {
        if (item === '-') {
          menu.appendChild(Object.assign(document.createElement('div'), { className: 'menu-sep' }));
          continue;
        }
        const [label, keys, run, sub, disabled, ic] = item;
        const b = Object.assign(document.createElement('button'), { className: 'menu-item', disabled: !!disabled });
        b.setAttribute('role', 'menuitem');
        if (ic) b.append(icon(ic));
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
    if (!(td instanceof HTMLTableCellElement) || !td.closest('.grid tbody') || td.classList.contains('rownum')) return;
    const tbody = td.closest('tbody');
    const ctrl = e.ctrlKey || e.metaKey;
    if (e.altKey) return;
    // Ctrl+C: the selected cells as tab-separated lines, else the focused cell. A text
    // selection inside the grid is left to the normal copy.
    if (ctrl && !e.shiftKey && e.key.toLowerCase() === 'c') {
      const sel = window.getSelection();
      if (sel && !sel.isCollapsed && sel.toString()) return;
      const rows = selRows(tbody);
      e.preventDefault();
      if (!rows.length) lastCut = [cutOf([td])];
      copyText(rows.length ? delimited('\t', rows, null, selCols(tbody)) : quote('\t')(cellValue(td)));
      flash(rows.length ? selCells(tbody) : [td]);
      return;
    }
    // Ctrl+V: the browser only pastes into text fields, so let it paste into a hidden
    // one, then hand the text to Rust (`paste`), aimed at this cell.
    if (ctrl && !e.shiftKey && e.key.toLowerCase() === 'v') {
      const grid = td.closest('[data-grid]');
      // Not in the form view (a row per column).
      if (!grid || td.parentElement.dataset.ci !== undefined) return;
      // Pasting into a selection of several cells (that holds this one) fills them all.
      const picked = inRange(td) ? selRows(tbody) : [];
      const cols = picked.length ? pick(dataCells(picked[0]), selCols(tbody)).map(colIndex) : [];
      const target = (r) => (r.dataset.new !== undefined ? [1, Number(r.dataset.new)] : r.dataset.row !== undefined ? [0, Number(r.dataset.row)] : null);
      const targets = picked.map(target);
      const sel = targets.length * cols.length > 1 && cols.every((c) => c !== null) && targets.every((t) => t)
        ? { rows: targets, cols }
        : null;
      const ta =Object.assign(document.createElement('textarea'), { className: 'paste-catcher' });
      ta.style.cssText = 'position:fixed;left:-9999px;top:0;opacity:0';
      document.body.appendChild(ta);
      ta.focus();
      setTimeout(() => {
        const text = ta.value;
        ta.remove();
        td.focus({ preventScroll: true });
        const f = window.__nidoranGrids && window.__nidoranGrids[grid.dataset.grid];
        if (!f || !text) return;
        const tr = td.parentElement;
        const id = (k) => (tr.dataset[k] !== undefined ? [Number(tr.dataset[k])] : []);
        const same = lastCopy && lastCopy.text === text.replace(/\r\n/g, '\n');
        f({ a: 'paste', rows: id('row'), news: id('new'), ci: colIndex(td), text, cut: same ? lastCopy.cut : null, sel });
      }, 0);
      return;
    }
    if (ctrl && !e.shiftKey && e.key.toLowerCase() === 'a') {
      e.preventDefault();
      selectAll(tbody);
      return;
    }
    // Shift+Space: whole rows, Ctrl+Space: whole columns, of the selection or this cell.
    if (e.key === ' ' && e.shiftKey !== ctrl) {
      e.preventDefault();
      if (!tbody.__range || !anchored(tbody)) tbody.__anchor = td;
      tbody.__whole = e.shiftKey ? 'rows' : 'cols';
      extend(tbody, td);
      return;
    }
    if (!ctrl && !e.shiftKey && e.key === 'Enter') {
      // Enter edits the cell (JSON cells handle their own).
      const grid = td.closest('[data-grid]');
      if (grid && !td.classList.contains('json-cell')) {
        e.preventDefault();
        send(grid, 'edit', td);
      }
      return;
    }
    if (!ctrl && !e.shiftKey && e.key === 'Escape') {
      clear(tbody);
      return;
    }
    const [r, c] = pos(td);
    const last = rowsOf(tbody).length - 1;
    const right = dataCells(td.parentElement).length - 1;
    const wrap = td.closest('.grid-wrap');
    const page = Math.max(1, Math.floor((wrap ? wrap.clientHeight : 400) / Math.max(td.offsetHeight, 1)) - 2);
    const to = {
      ArrowUp: [ctrl ? 0 : r - 1, c],
      ArrowDown: [ctrl ? last : r + 1, c],
      ArrowLeft: [r, ctrl ? 0 : c - 1],
      ArrowRight: [r, ctrl ? right : c + 1],
      Home: ctrl ? [0, 0] : [r, 0],
      End: ctrl ? [last, right] : [r, right],
      PageUp: [r - page, c],
      PageDown: [r + page, c],
    }[e.key];
    if (!to) return;
    e.preventDefault();
    const next = cellAt(tbody, Math.max(0, Math.min(last, to[0])), Math.max(0, Math.min(right, to[1])));
    if (!next) return;
    if (e.shiftKey) {
      if (!anchored(tbody)) tbody.__anchor = td;
      extend(tbody, next);
    } else {
      clear(tbody);
      tbody.__anchor = next;
    }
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

/// Under the tab bar while the open tab is on a production (confirm) or read-only
/// connection, so nobody edits the wrong server by accident.
#[component]
pub fn SafetyBanner() -> Element {
    let state = use_context::<AppState>();
    let active = *state.active_tab.read();
    let Some(tab) = state.tabs.read().iter().find(|t| Some(t.id) == active).cloned() else { return rsx! {} };
    let sessions = state.sessions.read();
    let safety = safety_of(&sessions, tab.conn);
    let name = connection_name(&sessions, tab.conn);
    let (class, label, note) = match safety {
        Safety::Confirm => ("safety-banner prod", "PRODUCTION", "every change asks first"),
        Safety::ReadOnly => ("safety-banner readonly", "READ-ONLY", "changes are refused"),
        Safety::Off => return rsx! {},
    };
    rsx! {
        div { class, role: "status",
            strong { "{label}" }
            span { "{name} / {tab.table.database}" }
            span { class: "muted", "· {note}" }
        }
    }
}

/// One tab per open table; middle-click or ✕ closes.
#[component]
pub fn TabBar() -> Element {
    let state = use_context::<AppState>();
    use_effect(|| {
        let _ = document::eval(TRIM_GRID_COPY);
        let _ = document::eval(GRID_NAV);
        let _ = document::eval(CARDS_JS);
    });
    let mut active_tab = state.active_tab;
    let sessions = state.sessions.read();
    let mut history_open = use_signal(|| false);
    let closed = state.data.read().closed_tabs.clone();

    rsx! {
        div { class: "tab-strip",
            div { class: "tab-bar", role: "tablist",
                for tab in state.tabs.read().iter().cloned() {
                    div {
                        key: "{tab.id}",
                        class: if active_tab() == Some(tab.id) { "tab active" } else { "tab" },
                        class: "safety-{safety_of(&sessions, tab.conn).key()}",
                        // A strip in the connection's colour, so tabs of one server read as a group.
                        class: if state.data.read().color_of(tab.conn).is_some() { "has-color" },
                        style: if let Some(c) = state.data.read().color_of(tab.conn) { format!("--conn: {c}") } else { String::new() },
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
                        } else if let Some(tool) = tab.tool {
                            span { class: "object-icon k-routine", {tool_icon(tool)} }
                        } else if tab.compare {
                            span { class: "object-icon k-routine",
                                Icon { icon: LdGitCompareArrows }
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
                            span {
                                class: "color-dot",
                                style: "background: {color}",
                            }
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
            if state.tabs.read().len() > 1 {
                button {
                    class: if (state.split)().is_some() { "icon-btn tab-split on" } else { "icon-btn tab-split" },
                    title: "Split view: show two tabs side by side (Ctrl+\\)",
                    onclick: move |_| state.toggle_split(),
                    Icon { icon: LdColumns2 }
                }
            }
            button {
                class: if history_open() { "icon-btn tab-history on" } else { "icon-btn tab-history" },
                title: "Recently closed tabs (Ctrl+Shift+T reopens the last)",
                disabled: closed.is_empty(),
                onclick: move |_| history_open.toggle(),
                Icon { icon: LdHistory }
            }
            if history_open() && !closed.is_empty() {
                div {
                    class: "menu-backdrop",
                    onclick: move |_| history_open.set(false),
                }
                div { class: "menu tab-history-menu", role: "menu",
                    div { class: "menu-title muted", "Recently closed" }
                    for (i, t) in closed.iter().enumerate() {
                        button {
                            key: "{i}",
                            class: "menu-item closed-tab",
                            role: "menuitem",
                            title: "{closed_conn_name(state, t.conn)} / {t.table.database} / {t.table.display}",
                            onclick: move |_| {
                                history_open.set(false);
                                state.reopen_closed(i);
                            },
                            match t.kind {
                                ClosedKind::Query => rsx! {
                                    span { class: "object-icon k-routine",
                                        Icon { icon: LdSquareTerminal }
                                    }
                                },
                                ClosedKind::Compare => rsx! {
                                    span { class: "object-icon k-routine",
                                        Icon { icon: LdGitCompareArrows }
                                    }
                                },
                                ClosedKind::Structure => rsx! {
                                    span { class: "object-icon k-table",
                                        Icon { icon: LdTableProperties }
                                    }
                                },
                                ClosedKind::Table => rsx! {
                                    span { class: "object-icon k-table",
                                        Icon { icon: LdTable }
                                    }
                                },
                                ClosedKind::Tool(tool) => rsx! {
                                    span { class: "object-icon k-routine", {tool_icon(tool)} }
                                },
                            }
                            span { class: "closed-name", "{t.table.display}" }
                            if i == 0 {
                                span { class: "menu-key", "Ctrl+Shift+T" }
                            } else {
                                span { class: "menu-key", "{t.table.database}" }
                            }
                        }
                    }
                    div { class: "menu-sep" }
                    button {
                        class: "menu-item",
                        onclick: move |_| {
                            history_open.set(false);
                            state.update(|d| d.closed_tabs.clear());
                        },
                        Icon { icon: LdTrash2 }
                        "Clear history"
                    }
                }
            }
        }
    }
}

/// A saved connection's name; closed tabs may be on connections that aren't open.
fn closed_conn_name(state: AppState, conn: u64) -> String {
    state.data.read().connections.iter().find(|c| c.id == conn).map(|c| c.display_name()).unwrap_or_default()
}

fn safety_of(sessions: &HashMap<u64, Session>, conn: u64) -> Safety {
    sessions.get(&conn).map(|s| s.config.safety).unwrap_or_default()
}

fn connection_name(sessions: &HashMap<u64, Session>, conn: u64) -> String {
    sessions.get(&conn).map(|s| s.config.display_name()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_refreshed_rows_by_key_or_position() {
        let col = |n: &str| Column { name: n.into(), data_type: "text".into() };
        let cols = [col("id"), col("name")];
        let r = |id: &str, name: &str| vec![Some(id.to_string()), Some(name.to_string())];
        let old = vec![r("1", "a"), r("2", "b")];
        // Row 2 moved to the top and changed; row 3 is new; row 1 is the same.
        let new = vec![r("2", "B"), r("1", "a"), r("3", "c")];
        let by_key = diff_rows(&old, &new, &cols, &["id".into()]);
        assert_eq!(by_key, HashSet::from([(0, 1), (2, 0), (2, 1)]));
        // Without a key, by position: rows 0 and 1 both differ, and 2 is new.
        assert_eq!(diff_rows(&old, &new, &cols, &[]).len(), 6);
    }

    #[test]
    fn reads_a_groups_key_values() {
        let out = QueryOutput {
            columns: vec!["city".into(), "kind".into(), "rows".into()],
            rows: vec![vec![Some("Pune".into()), None, Some("3".into())]],
            ..Default::default()
        };
        let group = ["kind".to_string(), "city".to_string()];
        assert_eq!(group_key(&out, &group, 0), Some(vec![None, Some("Pune".into())]));
        assert_eq!(group_key(&out, &[], 0), Some(vec![]), "aggregates only: one group, all rows");
        assert_eq!(group_key(&out, &group, 1), None);
        assert_eq!(group_key(&out, &["gone".to_string()], 0), None);
    }
}

/// Switches rows between the grid and cards (one card per row; phones start with cards).
#[component]
pub(crate) fn CardsToggle() -> Element {
    let mut cards = use_context::<AppState>().cards;
    rsx! {
        button {
            class: if cards() { "icon-btn on" } else { "icon-btn" },
            title: if cards() { "Show rows as a grid" } else { "Show rows as cards" },
            onclick: move |_| cards.toggle(),
            Icon { icon: LdLayoutList }
        }
    }
}

/// Card layout helpers: labels each card line with its column name (cells copy their
/// header's name into `data-label`), and touch swipes on table rows: right opens the row
/// in the form view, left shows its actions (form, clone, delete).
const CARDS_JS: &str = r#"
(() => {
  if (window.__nidoranCards) return;
  window.__nidoranCards = true;
  const label = (wrap) => {
    const table = wrap.querySelector('table.grid');
    if (!table || !table.tHead || !table.tBodies[0]) return;
    const names = Array.from(table.tHead.rows[0].cells).map((th) => th.querySelector('.col-name')?.textContent || '');
    for (const tr of table.tBodies[0].rows) {
      for (const td of tr.cells) {
        const n = names[td.cellIndex] || '';
        if (td.dataset.label !== n) td.dataset.label = n;
      }
    }
  };
  // Relabel only the card grids a change touched (rows loaded, columns shown or hidden, or
  // cards just switched on), once per frame. Changes elsewhere (the SQL editor, other grids,
  // desktop with cards off) cost one closest() lookup each.
  const pending = new Set();
  const flush = () => { const wraps = [...pending]; pending.clear(); wraps.forEach(label); };
  new MutationObserver((muts) => {
    const before = pending.size;
    for (const m of muts) {
      const el = m.target.nodeType === 1 ? m.target : m.target.parentElement;
      const wrap = el && el.closest('.grid-wrap.cards');
      // Only header text and row lists matter; a cell's own edits don't move its label.
      if (wrap && (m.type === 'attributes' || el.closest('thead') || el.tagName === 'TBODY' || el.tagName === 'TR' || el.classList.contains('grid-wrap'))) pending.add(wrap);
    }
    if (pending.size && !before) requestAnimationFrame(flush);
  }).observe(document.body, { childList: true, subtree: true, attributes: true, attributeFilter: ['class'] });
  document.querySelectorAll('.grid-wrap.cards').forEach(label);

  const closeSheet = () => document.querySelectorAll('.swipe-sheet, .swipe-backdrop').forEach((n) => n.remove());
  const sheet = (tr, send) => {
    closeSheet();
    const back = Object.assign(document.createElement('div'), { className: 'swipe-backdrop' });
    back.addEventListener('click', closeSheet);
    const box = Object.assign(document.createElement('div'), { className: 'swipe-sheet' });
    box.append(Object.assign(document.createElement('div'), { className: 'swipe-title', textContent: 'Row ' + (Number(tr.dataset.row) + 1) }));
    const locked = tr.closest('[data-editable]')?.dataset.editable !== 'true';
    const icon = window.__nidoranMenuIcon;
    const deleted = tr.classList.contains('deleted');
    for (const [text, a, ic, off] of [['Open in form', 'form', 'form'], ['Referenced by…', 'refs', 'link'], ['Clone row', 'clone', 'clone', locked], [deleted ? 'Keep row' : 'Delete row', 'delete', deleted ? 'undo' : 'trash', locked]]) {
      const b = Object.assign(document.createElement('button'), { className: 'btn' + (a === 'delete' ? ' btn-danger' : ''), disabled: !!off });
      if (icon) b.append(icon(ic));
      b.append(text);
      b.addEventListener('click', () => { closeSheet(); send(a); });
      box.append(b);
    }
    const cancel = Object.assign(document.createElement('button'), { className: 'btn', textContent: 'Cancel' });
    cancel.addEventListener('click', closeSheet);
    box.append(cancel);
    document.body.append(back, box);
  };
  let start = null;
  document.addEventListener('touchstart', (e) => {
    const tr = e.target.closest('.grid-wrap.cards [data-kind="table"] tbody tr[data-row]');
    start = tr && e.touches.length === 1 ? { tr, x: e.touches[0].clientX, y: e.touches[0].clientY, dx: 0 } : null;
  }, { passive: true });
  document.addEventListener('touchmove', (e) => {
    if (!start) return;
    const dx = e.touches[0].clientX - start.x;
    const dy = e.touches[0].clientY - start.y;
    if (Math.abs(dy) > Math.abs(dx) && Math.abs(start.dx) < 10) {
      start.tr.style.transform = '';
      start = null;
      return;
    }
    start.dx = dx;
    start.tr.style.transform = 'translateX(' + Math.max(-90, Math.min(90, dx)) + 'px)';
  }, { passive: true });
  document.addEventListener('touchend', () => {
    if (!start) return;
    const { tr, dx } = start;
    start = null;
    tr.style.transform = '';
    if (Math.abs(dx) < 70) return;
    const grid = tr.closest('[data-grid]')?.dataset.grid;
    const send = (a) => window.__nidoranGrids?.[grid]?.({ a, rows: [Number(tr.dataset.row)], news: [], ci: null });
    if (dx > 0) send('form');
    else sheet(tr, send);
  });
})();
"#;

/// Hides or shows the columns panel; sits in a grid's row-number corner.
#[component]
pub(crate) fn ColumnsToggle() -> Element {
    let mut open = use_context::<AppState>().columns_panel_open;
    rsx! {
        button {
            class: "icon-btn sidebar-toggle",
            title: if open() { "Hide columns panel" } else { "Show columns panel" },
            onclick: move |_| open.toggle(),
            if open() {
                Icon { icon: LdPanelLeftClose }
            } else {
                Icon { icon: LdPanelLeftOpen }
            }
        }
    }
}

/// The icon of a tool tab, for the tab bar, menus and the closed-tabs list.
pub(crate) fn tool_icon(tool: Tool) -> Element {
    use dioxus_free_icons::icons::ld_icons::{LdFileJson, LdKeyRound, LdLeaf, LdSquareTerminal};
    match tool {
        Tool::Activity => rsx! {
            Icon { icon: LdActivity }
        },
        Tool::Search => rsx! {
            Icon { icon: LdTextSearch }
        },
        Tool::DataCompare => rsx! {
            Icon { icon: LdDiff }
        },
        Tool::Health => rsx! {
            Icon { icon: LdHeartPulse }
        },
        Tool::RedisKey => rsx! {
            Icon { icon: LdKeyRound }
        },
        Tool::RedisConsole => rsx! {
            Icon { icon: LdSquareTerminal }
        },
        Tool::MongoCollection => rsx! {
            Icon { icon: LdFileJson }
        },
        Tool::MongoQuery => rsx! {
            Icon { icon: LdLeaf }
        },
        Tool::Notebook => rsx! {
            Icon { icon: LdNotebookPen }
        },
    }
}
