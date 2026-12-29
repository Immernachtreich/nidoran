//! Schema browser for the active connection: its databases (shown under the connection
//! in the sidebar tree) and the tables, views, routines, triggers and events of the
//! selected database (the lower sidebar panel).

use std::collections::HashSet;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCalendarClock, LdChevronRight, LdCircleAlert, LdDatabase, LdEye, LdLoaderCircle, LdPin, LdPinOff,
        LdCopy, LdDatabaseBackup, LdEllipsisVertical, LdFileInput, LdEraser, LdPencil, LdTrash2, LdRefreshCw, LdSquareFunction, LdSquareTerminal, LdGitCompareArrows, LdBookOpen, LdTable, LdTableProperties, LdZap,
    },
    Icon,
};

use crate::schemadoc::SchemaDocDialog;
use crate::{
    app::{AppState, Backend, Collapse, SearchBox},
    db::{DbObject, Engine, ObjectKind, TableRef},
    saved::SavedQueries,
    sql,
    store::{Pin, Tool},
    importwizard::ImportWizard,
    dump::DumpDialog,
    tableops::{TableAction, TableActionDialog},
};

/// Objects of one kind, e.g. all tables.
type Group = (ObjectKind, Vec<DbObject>);

/// Databases of the active connection, listed under it in the sidebar.
#[component]
pub fn DatabaseList(conn: u64) -> Element {
    let state = use_context::<AppState>();
    let AppState { selected_db: mut selected, mut focused, mut form_open, .. } = state;
    // (name, what the row shows, faint detail) per database.
    let databases = use_resource(move || async move {
        // peek: only mounted while connected, and adding other sessions shouldn't refetch.
        let backend = state.sessions.peek().get(&conn).map(|s| s.backend.clone());
        let plain = |names: Vec<String>| names.into_iter().map(|n| (n.clone(), n, String::new())).collect::<Vec<_>>();
        match backend {
            Some(Backend::Sql(pool)) => pool.databases().await.map(plain),
            Some(Backend::Mongo(m)) => m.databases().await.map(plain),
            // Redis numbers its databases; all are listed, empty ones faint.
            Some(Backend::Redis(r)) => r.databases().await.map(|dbs| {
                dbs.into_iter()
                    .map(|(i, keys)| (i.to_string(), format!("db{i}"), if keys == 0 { String::new() } else { format!("{keys}") }))
                    .collect()
            }),
            None => Ok(Vec::new()),
        }
    });
    let loaded = databases.read().clone();

    rsx! {
        div { class: "tree-children",
            match loaded {
                None => rsx! {
                    Loading { text: "Loading databases…" }
                },
                Some(Err(e)) => rsx! {
                    TreeError { text: e }
                },
                Some(Ok(names)) => rsx! {
                    for (name, label, detail) in names {
                        div {
                            key: "{name}",
                            class: if matches!(&*selected.read(), Some((c, n)) if *c == conn && *n == name) { "tree-item selected" } else { "tree-item" },
                            class: if detail.is_empty() && label != name { "empty-db" },
                            role: "button",
                            tabindex: 0,
                            onclick: {
                                let name = name.clone();
                                move |_| {
                                    selected.set(Some((conn, name.clone())));
                                    focused.set(Some(conn));
                                    form_open.set(false);
                                }
                            },
                            onkeydown: {
                                let name = name.clone();
                                move |e: KeyboardEvent| {
                                    if e.key() == Key::Enter {
                                        selected.set(Some((conn, name.clone())));
                                        focused.set(Some(conn));
                                        form_open.set(false);
                                    }
                                }
                            },
                            span { class: "db-icon",
                                Icon { icon: LdDatabase }
                            }
                            span { class: "conn-name", "{label}" }
                            if !detail.is_empty() {
                                span { class: "object-detail", title: "Keys", "{detail}" }
                            }
                        }
                    }
                },
            }
        }
    }
}

/// Lower sidebar pane: objects of the selected database, grouped by kind.
/// `grow` is its share of the sidebar height next to the connections pane.
#[component]
pub fn ObjectsPanel(open: Signal<bool>, grow: f64) -> Element {
    let state = use_context::<AppState>();
    let (conn, db) = (state.selected_db)().unwrap_or_default();
    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    match engine {
        // Keyed by connection and database, so switching starts a fresh scan.
        Some(Engine::Redis) => rsx! {
            crate::redisview::RedisKeysPanel {
                key: "{conn}-{db}",
                open,
                grow,
                conn,
                db,
            }
        },
        Some(Engine::Mongo) => rsx! {
            crate::mongoview::MongoCollectionsPanel {
                key: "{conn}-{db}",
                open,
                grow,
                conn,
                db,
            }
        },
        _ => rsx! {
            SqlObjectsPanel { open, grow }
        },
    }
}

/// [`ObjectsPanel`] for SQL databases.
#[component]
fn SqlObjectsPanel(open: Signal<bool>, grow: f64) -> Element {
    let state = use_context::<AppState>();
    let query = use_signal(String::new);
    let mut collapsed = use_signal(HashSet::<ObjectKind>::new);
    let mut importing = use_signal(|| false);
    let mut dumping = use_signal(|| false);
    let mut documenting = use_signal(|| false);
    // The header's ⋯ menu, opened at the pointer.
    let mut head_menu = use_signal(|| None::<(f64, f64)>);
    let mut objects = use_resource(move || async move {
        let selected = (state.selected_db)();
        let pool = selected.as_ref().and_then(|(c, _)| state.sessions.peek().get(c).and_then(|s| s.sql()));
        match (pool, selected) {
            (Some(pool), Some((_, db))) => pool.objects(&db).await,
            _ => Ok(Vec::new()),
        }
    });

    // A new search shows its first matches: the list shrinks to them, but a pane scrolled
    // down before would stay scrolled past them.
    use_effect(move || {
        let _ = query.read();
        document::eval("document.querySelectorAll('.objects-body').forEach((el) => { el.scrollTop = 0; })");
    });
    let (conn, db) = (state.selected_db)().unwrap_or_default();
    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let q = query.read().trim().to_lowercase();
    let searching = !q.is_empty();
    let pinned_names: HashSet<String> = state
        .data
        .read()
        .pins
        .iter()
        .filter(|p| p.conn == conn && p.database == db)
        .map(|p| p.name.clone())
        .collect();
    let is_pinned = |o: &DbObject| is_browsable(o.kind) && pinned_names.contains(&o.name);
    let shown = |o: &DbObject| !searching || o.name.to_lowercase().contains(&q);
    // Pinned tables and views, listed above the groups instead of in them.
    let pinned: Vec<DbObject> = match &*objects.read() {
        Some(Ok(list)) => list.iter().filter(|o| is_pinned(o) && shown(o)).cloned().collect(),
        _ => Vec::new(),
    };
    // None while loading; groups with nothing to show are dropped.
    let groups: Option<Result<Vec<Group>, String>> =
        objects.read().as_ref().map(|result| {
            result.as_ref().map_err(Clone::clone).map(|list| {
                ObjectKind::ALL
                    .into_iter()
                    .map(|kind| {
                        let items: Vec<DbObject> = list
                            .iter()
                            .filter(|o| o.kind == kind && shown(o) && !is_pinned(o))
                            .cloned()
                            .collect();
                        (kind, items)
                    })
                    .filter(|(_, items)| !items.is_empty())
                    .collect()
            })
        });

    rsx! {
        div {
            class: if open() { "pane objects-pane" } else { "pane objects-pane collapsed" },
            style: "flex-grow: {grow}",
            div { class: "pane-head", onclick: move |_| open.toggle(),
                span { class: if open() { "chevron open" } else { "chevron" },
                    Icon { icon: LdChevronRight }
                }
                span { class: "section-label", "Tables, views, functions" }
                button {
                    class: "icon-btn",
                    title: "New SQL query",
                    onclick: move |e| {
                        e.stop_propagation();
                        if let Some((conn, db)) = state.selected_db.peek().clone() {
                            state.open_query(conn, db, String::new());
                        }
                    },
                    Icon { icon: LdSquareTerminal }
                }
                // The rest go in a menu so the header fits a narrow sidebar.
                button {
                    class: "icon-btn",
                    title: "More actions",
                    onclick: move |e| {
                        e.stop_propagation();
                        let p = e.client_coordinates();
                        head_menu.set(Some((p.x, p.y)));
                    },
                    Icon { icon: LdEllipsisVertical }
                }
            }
            if let Some((x, y)) = head_menu() {
                div {
                    class: "menu-backdrop",
                    onclick: move |_| head_menu.set(None),
                    oncontextmenu: move |e| {
                        e.prevent_default();
                        head_menu.set(None);
                    },
                }
                div {
                    class: "menu",
                    role: "menu",
                    style: "left: {x}px; top: {y}px",
                    tabindex: -1,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    onkeydown: move |e| {
                        if e.key() == Key::Escape {
                            head_menu.set(None);
                        }
                    },
                    button {
                        class: "menu-item",
                        role: "menuitem",
                        onclick: move |_| {
                            head_menu.set(None);
                            importing.set(true);
                        },
                        Icon { icon: LdFileInput }
                        "Import data…"
                    }
                    button {
                        class: "menu-item",
                        role: "menuitem",
                        onclick: move |_| {
                            head_menu.set(None);
                            dumping.set(true);
                        },
                        Icon { icon: LdDatabaseBackup }
                        "Dump / restore SQL…"
                    }
                    button {
                        class: "menu-item",
                        role: "menuitem",
                        onclick: move |_| {
                            head_menu.set(None);
                            documenting.set(true);
                        },
                        Icon { icon: LdBookOpen }
                        "Export schema docs…"
                    }
                    button {
                        class: "menu-item",
                        role: "menuitem",
                        onclick: move |_| {
                            head_menu.set(None);
                            if let Some((conn, db)) = state.selected_db.peek().clone() {
                                state.open_compare(conn, db);
                            }
                        },
                        Icon { icon: LdGitCompareArrows }
                        "Compare with another database"
                    }
                    for (tool, label) in [
                        (Tool::DataCompare, "Compare table data…"),
                        (Tool::Search, "Search all tables…"),
                        (Tool::Activity, "Server activity"),
                        (Tool::Health, "Database health"),
                    ]
                    {
                        button {
                            class: "menu-item",
                            role: "menuitem",
                            onclick: move |_| {
                                head_menu.set(None);
                                if let Some((conn, db)) = state.selected_db.peek().clone() {
                                    state.open_tool(conn, db, tool);
                                }
                            },
                            {crate::table::tool_icon(tool)}
                            "{label}"
                        }
                    }
                    div { class: "menu-sep" }
                    button {
                        class: "menu-item",
                        role: "menuitem",
                        onclick: move |_| {
                            head_menu.set(None);
                            objects.restart();
                        },
                        Icon { icon: LdRefreshCw }
                        "Refresh"
                    }
                }
            }
            // Body stays mounted so the pane can animate shut.
            div { class: "pane-clip",
                // Sticky: stays put while the list below scrolls.
                div { class: "pane-top",
                    div { class: "pane-sub",
                        Icon { icon: LdDatabase }
                        span { class: "conn-name", "{db}" }
                        span { class: "tag", title: "Connection", "{conn_name}" }
                    }
                    SearchBox {
                        value: query,
                        placeholder: "Search tables, views…  (Ctrl+P)",
                    }
                }
                div { class: "pane-body objects-body",
                    match groups {
                        None => rsx! {
                            Loading { text: "Loading objects…" }
                        },
                        Some(Err(e)) => rsx! {
                            TreeError { text: e }
                        },
                        Some(Ok(groups)) if groups.is_empty() && pinned.is_empty() => rsx! {
                            p { class: "empty",
                                if searching {
                                    "Nothing matches \"{query.read().trim()}\""
                                } else {
                                    "This database is empty"
                                }
                            }
                        },
                        Some(Ok(groups)) => rsx! {
                            if !pinned.is_empty() {
                                div { class: "group pinned-group",
                                    div { class: "group-head static",
                                        span { class: "pin-mark",
                                            Icon { icon: LdPin }
                                        }
                                        span { class: "group-name", "Pinned" }
                                        span { class: "count", "{pinned.len()}" }
                                    }
                                    div { class: "group-body",
                                        for o in pinned {
                                            ObjectItem {
                                                key: "{o.name}",
                                                object: o,
                                                conn,
                                                database: db.clone(),
                                                pinned: true,
                                                on_changed: move |_| objects.restart(),
                                            }
                                        }
                                    }
                                }
                            }
                            for (kind, items) in groups {
                                div { key: "{kind.label()}", class: "group",
                                    div {
                                        class: "group-head",
                                        onclick: move |_| {
                                            let mut set = collapsed.write();
                                            if !set.remove(&kind) {
                                                set.insert(kind);
                                            }
                                        },
                                        span { class: if searching || !collapsed.read().contains(&kind) { "chevron open" } else { "chevron" },
                                            Icon { icon: LdChevronRight }
                                        }
                                        span { class: "group-name", "{kind.label()}" }
                                        span { class: "count", "{items.len()}" }
                                    }
                                    Collapse { open: searching || !collapsed.read().contains(&kind),
                                        div { class: "group-body",
                                            for o in items {
                                                ObjectItem {
                                                    key: "{o.name}",
                                                    object: o,
                                                    conn,
                                                    database: db.clone(),
                                                    pinned: false,
                                                    on_changed: move |_| objects.restart(),
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                    }
                    // Last, after the objects; pushed to the bottom when the list is short.
                    div { class: "saved-bottom",
                        SavedQueries { conn, database: db.clone(), filter: q.clone() }
                    }
                }
            }
        }
        if let (true, Some((conn, db))) = (dumping(), (state.selected_db)()) {
            DumpDialog {
                conn,
                database: db,
                on_close: move |_| dumping.set(false),
                on_done: move |_| objects.restart(),
            }
        }
        if let (true, Some((conn, db))) = (documenting(), (state.selected_db)()) {
            SchemaDocDialog {
                conn,
                database: db,
                on_close: move |_| documenting.set(false),
            }
        }
        if let (true, Some((conn, db))) = (importing(), (state.selected_db)()) {
            ImportWizard {
                conn,
                database: db,
                append_to: None,
                on_close: move |_| importing.set(false),
                on_done: move |_| objects.restart(),
            }
        }
    }
}

/// One object row. Tables and views open their rows in the main area.
#[component]
fn ObjectItem(object: DbObject, conn: u64, database: String, pinned: bool, on_changed: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let table = object.table_ref(&database);
    let browsable = is_browsable(object.kind);
    let pin = Pin { conn, database: database.clone(), name: object.name.clone() };
    let active = *state.active_tab.read();
    let selected = browsable
        && state.tabs.read().iter().any(|t| Some(t.id) == active && t.conn == conn && t.table == table);
    // Routines, triggers and events open their definition in a query tab.
    let clickable = browsable || matches!(object.kind, ObjectKind::Procedure | ObjectKind::Function | ObjectKind::Trigger | ObjectKind::Event);
    let class = match (clickable, selected) {
        (true, true) => "tree-item object browsable selected",
        (true, false) => "tree-item object browsable",
        _ => "tree-item object",
    };
    let open = {
        let (table, object, database) = (table.clone(), object.clone(), database.clone());
        move || {
            if browsable {
                state.open_tab(conn, table.clone(), false);
                return;
            }
            let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
            let (object, database) = (object.clone(), database.clone());
            spawn(async move {
                let sql = match pool.definition(&database, &object).await {
                    Ok(sql) => sql,
                    Err(e) => format!("-- Could not load the definition of {}: {e}", object.name),
                };
                state.open_definition(conn, database, object.name.clone(), sql);
            });
        }
    };
    // Right-click or the ⋯ button opens the actions menu at the pointer.
    let mut menu = use_signal(|| None::<(f64, f64)>);
    // Drop/rename/truncate/backup waiting for confirmation.
    let mut action = use_signal(|| None::<TableAction>);
    let mut importing = use_signal(|| false);
    let is_view = object.kind == ObjectKind::View;
    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    // After a drop or rename: close the table's tabs, move its pin, reload the list.
    let finished = {
        let (old, display, database) = (object.table_ref(&database), object.name.clone(), database.clone());
        move |renamed: Option<String>| {
            action.set(None);
            let stale: Vec<u64> =
                state.tabs.peek().iter().filter(|t| t.conn == conn && t.table == old).map(|t| t.id).collect();
            // Only called after a drop or rename: the old table is gone either way.
            for id in stale {
                state.discard_tab(id);
            }
            // The sidebar name is schema-qualified outside `public`; keep that prefix.
            let prefix = display.strip_suffix(old.name.as_str()).unwrap_or_default().to_string();
            let to = renamed.map(|n| format!("{prefix}{n}"));
            state.update(|d| d.move_pin(conn, &database, &display, to.as_deref()));
            on_changed.call(());
        }
    };

    let mut open_menu = move |e: MouseEvent| {
        e.prevent_default();
        e.stop_propagation();
        let p = e.client_coordinates();
        menu.set(Some((p.x, p.y)));
    };

    rsx! {
        div {
            class,
            oncontextmenu: move |e| {
                if browsable {
                    open_menu(e);
                }
            },
            title: "{object.name}",
            role: if clickable { "button" } else { "listitem" },
            tabindex: if clickable { "0" } else { "-1" },
            onclick: {
                let open = open.clone();
                move |_| {
                    if clickable {
                        open();
                    }
                }
            },
            onkeydown: move |e: KeyboardEvent| {
                if clickable && e.key() == Key::Enter {
                    open();
                }
            },
            span { class: "object-icon {kind_class(object.kind)}", {kind_icon(object.kind)} }
            span { class: "object-name", "{object.name}" }
            if !object.detail.is_empty() {
                span { class: "object-detail", "{object.detail}" }
            }
            if browsable {
                button {
                    class: if pinned { "icon-btn pin-btn on" } else { "icon-btn pin-btn" },
                    title: if pinned { "Unpin" } else { "Pin to top" },
                    onclick: move |e| {
                        e.stop_propagation();
                        let pin = pin.clone();
                        state.update(|d| d.toggle_pin(pin));
                    },
                    if pinned {
                        Icon { icon: LdPinOff }
                    } else {
                        Icon { icon: LdPin }
                    }
                }
                button {
                    class: "icon-btn more-btn",
                    title: "More actions",
                    onclick: open_menu,
                    Icon { icon: LdEllipsisVertical }
                }
            }
        }
        // A sibling, not a child, so its clicks don't reach the row.
        if let Some((x, y)) = menu() {
            ObjectMenu {
                x,
                y,
                conn,
                table: object.table_ref(&database),
                is_table: object.kind == ObjectKind::Table,
                // SQLite can't rename a view.
                can_rename: !(is_view && engine == Some(Engine::Sqlite)),
                on_close: move |_| menu.set(None),
                on_action: move |a| {
                    menu.set(None);
                    action.set(Some(a));
                },
                on_import: move |_| {
                    menu.set(None);
                    importing.set(true);
                },
            }
        }
        if importing() {
            ImportWizard {
                conn,
                database: database.clone(),
                append_to: Some(object.table.clone()),
                on_close: move |_| importing.set(false),
                on_done: move |_| on_changed.call(()),
            }
        }
        if let Some(a) = action() {
            TableActionDialog {
                conn,
                table: object.table_ref(&database),
                view: is_view,
                materialized: object.detail == "materialized",
                action: a,
                on_close: move |_| action.set(None),
                on_done: {
                    let mut finished = finished.clone();
                    move |renamed: Option<String>| {
                        if a == TableAction::Drop || renamed.is_some() {
                            finished(renamed);
                        } else {
                            // Truncate and backup leave the table as is; backups add a new one.
                            action.set(None);
                            on_changed.call(());
                        }
                    }
                },
            }
        }
    }
}

/// Tables and views open in a tab, and can be pinned.
fn is_browsable(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Table | ObjectKind::View)
}

/// Actions for a table or view, shown at the pointer.
#[component]
fn ObjectMenu(
    x: f64,
    y: f64,
    conn: u64,
    table: TableRef,
    is_table: bool,
    can_rename: bool,
    on_close: EventHandler<()>,
    on_action: EventHandler<TableAction>,
    on_import: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let t = table.clone();
    let s = table.clone();
    let name = serde_json::to_string(&table.name).unwrap_or_default();
    rsx! {
        div {
            class: "menu-backdrop",
            onclick: move |_| on_close.call(()),
            oncontextmenu: move |e| {
                e.prevent_default();
                on_close.call(());
            },
        }
        div {
            class: "menu",
            role: "menu",
            style: "left: {x}px; top: {y}px",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            button {
                class: "menu-item",
                role: "menuitem",
                onclick: move |_| {
                    on_close.call(());
                    state.open_tab(conn, t.clone(), false);
                },
                Icon { icon: LdTable }
                "Open data"
            }
            if is_table {
                button {
                    class: "menu-item",
                    role: "menuitem",
                    onclick: move |_| {
                        on_close.call(());
                        state.open_tab(conn, s.clone(), true);
                    },
                    Icon { icon: LdTableProperties }
                    "Edit structure"
                }
            }
            button {
                class: "menu-item",
                role: "menuitem",
                onclick: move |_| {
                    on_close.call(());
                    let engine = state.sessions.peek().get(&conn).map(|s| s.config.engine);
                    if let Some(engine) = engine {
                        state
                            .open_query(
                                conn,
                                table.database.clone(),
                                sql::select_from(&table, engine),
                            );
                    }
                },
                Icon { icon: LdSquareTerminal }
                "New query"
            }
            div { class: "menu-sep" }
            button {
                class: "menu-item",
                role: "menuitem",
                onclick: move |_| {
                    on_close.call(());
                    let _ = document::eval(&format!("{}({name})", crate::table::COPY_TEXT));
                },
                Icon { icon: LdCopy }
                "Copy {kind_word(is_table)} name"
            }
            if can_rename {
                button {
                    class: "menu-item",
                    role: "menuitem",
                    onclick: move |_| on_action.call(TableAction::Rename),
                    Icon { icon: LdPencil }
                    "Rename {kind_word(is_table)}"
                }
            }
            if is_table {
                button {
                    class: "menu-item",
                    role: "menuitem",
                    onclick: move |_| on_import.call(()),
                    Icon { icon: LdFileInput }
                    "Import data…"
                }
                button {
                    class: "menu-item",
                    role: "menuitem",
                    onclick: move |_| on_action.call(TableAction::Backup),
                    Icon { icon: LdDatabaseBackup }
                    "Create table backup"
                }
                button {
                    class: "menu-item danger",
                    role: "menuitem",
                    onclick: move |_| on_action.call(TableAction::Truncate),
                    Icon { icon: LdEraser }
                    "Truncate table"
                }
            }
            button {
                class: "menu-item danger",
                role: "menuitem",
                onclick: move |_| on_action.call(TableAction::Drop),
                Icon { icon: LdTrash2 }
                "Drop {kind_word(is_table)}"
            }
        }
    }
}

fn kind_word(is_table: bool) -> &'static str {
    if is_table { "table" } else { "view" }
}

#[component]
fn Loading(text: String) -> Element {
    rsx! {
        div { class: "tree-note",
            Icon { icon: LdLoaderCircle, class: "spin" }
            "{text}"
        }
    }
}

#[component]
fn TreeError(text: String) -> Element {
    rsx! {
        div { class: "tree-note err",
            Icon { icon: LdCircleAlert }
            span { "{text}" }
        }
    }
}

fn kind_icon(kind: ObjectKind) -> Element {
    match kind {
        ObjectKind::Table => rsx! {
            Icon { icon: LdTable }
        },
        ObjectKind::View => rsx! {
            Icon { icon: LdEye }
        },
        ObjectKind::Procedure => rsx! {
            Icon { icon: LdSquareTerminal }
        },
        ObjectKind::Function => rsx! {
            Icon { icon: LdSquareFunction }
        },
        ObjectKind::Trigger => rsx! {
            Icon { icon: LdZap }
        },
        ObjectKind::Event => rsx! {
            Icon { icon: LdCalendarClock }
        },
    }
}

/// Colour class per kind, so the eye can tell kinds apart in a long list.
fn kind_class(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "k-table",
        ObjectKind::View => "k-view",
        ObjectKind::Procedure | ObjectKind::Function => "k-routine",
        ObjectKind::Trigger | ObjectKind::Event => "k-other",
    }
}
