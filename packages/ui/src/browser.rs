//! Schema browser for the active connection: its databases (shown under the connection
//! in the sidebar tree) and the tables, views, routines, triggers and events of the
//! selected database (the lower sidebar panel).

use std::collections::HashSet;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCalendarClock, LdChevronRight, LdCircleAlert, LdDatabase, LdEye, LdLoaderCircle,
        LdRefreshCw, LdSquareFunction, LdSquareTerminal, LdTable, LdZap,
    },
    Icon,
};

use crate::{
    app::{AppState, Collapse, SearchBox},
    db::{DbObject, ObjectKind},
};

/// Objects of one kind, e.g. all tables.
type Group = (ObjectKind, Vec<DbObject>);

/// Databases of the active connection, listed under it in the sidebar.
#[component]
pub fn DatabaseList(conn: u64) -> Element {
    let state = use_context::<AppState>();
    let AppState { selected_db: mut selected, mut focused, mut form_open, .. } = state;
    let databases = use_resource(move || async move {
        // peek: only mounted while connected, and adding other sessions shouldn't refetch.
        let pool = state.sessions.peek().get(&conn).map(|s| s.pool.clone());
        match pool {
            Some(pool) => pool.databases().await,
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
                    for name in names {
                        div {
                            key: "{name}",
                            class: if matches!(&*selected.read(), Some((c, n)) if *c == conn && *n == name) { "tree-item selected" } else { "tree-item" },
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
                            span { class: "conn-name", "{name}" }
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
    let query = use_signal(String::new);
    let mut collapsed = use_signal(HashSet::<ObjectKind>::new);
    let mut objects = use_resource(move || async move {
        let selected = (state.selected_db)();
        let pool = selected.as_ref().and_then(|(c, _)| state.sessions.peek().get(c).map(|s| s.pool.clone()));
        match (pool, selected) {
            (Some(pool), Some((_, db))) => pool.objects(&db).await,
            _ => Ok(Vec::new()),
        }
    });

    let (conn, db) = (state.selected_db)().unwrap_or_default();
    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let q = query.read().trim().to_lowercase();
    let searching = !q.is_empty();
    // None while loading; groups with nothing to show are dropped.
    let groups: Option<Result<Vec<Group>, String>> =
        objects.read().as_ref().map(|result| {
            result.as_ref().map_err(Clone::clone).map(|list| {
                ObjectKind::ALL
                    .into_iter()
                    .map(|kind| {
                        let items: Vec<DbObject> = list
                            .iter()
                            .filter(|o| o.kind == kind && (!searching || o.name.to_lowercase().contains(&q)))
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
                button {
                    class: "icon-btn",
                    title: "Refresh",
                    onclick: move |e| {
                        e.stop_propagation();
                        objects.restart();
                    },
                    Icon { icon: LdRefreshCw }
                }
            }
            // Body stays mounted so the pane can animate shut.
            div { class: "pane-clip",
                div { class: "pane-body",
                    div { class: "pane-sub",
                        Icon { icon: LdDatabase }
                        span { class: "conn-name", "{db}" }
                        span { class: "tag", title: "Connection", "{conn_name}" }
                    }
                    SearchBox {
                        value: query,
                        placeholder: "Search tables, views…  (Ctrl+F)",
                    }
                    match groups {
                        None => rsx! {
                            Loading { text: "Loading objects…" }
                        },
                        Some(Err(e)) => rsx! {
                            TreeError { text: e }
                        },
                        Some(Ok(groups)) if groups.is_empty() => rsx! {
                            p { class: "empty",
                                if searching {
                                    "Nothing matches \"{query.read().trim()}\""
                                } else {
                                    "This database is empty"
                                }
                            }
                        },
                        Some(Ok(groups)) => rsx! {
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
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                    }
                }
            }
        }
    }
}

/// One object row. Tables and views open their rows in the main area.
#[component]
fn ObjectItem(object: DbObject, conn: u64, database: String) -> Element {
    let state = use_context::<AppState>();
    let table = object.table_ref(&database);
    let browsable = matches!(object.kind, ObjectKind::Table | ObjectKind::View);
    let active = *state.active_tab.read();
    let selected = browsable
        && state.tabs.read().iter().any(|t| Some(t.id) == active && t.conn == conn && t.table == table);
    let class = match (browsable, selected) {
        (true, true) => "tree-item object browsable selected",
        (true, false) => "tree-item object browsable",
        _ => "tree-item object",
    };

    rsx! {
        div {
            class,
            title: "{object.name}",
            role: if browsable { "button" } else { "listitem" },
            tabindex: if browsable { "0" } else { "-1" },
            onclick: {
                let table = table.clone();
                move |_| {
                    if browsable {
                        state.open_tab(conn, table.clone());
                    }
                }
            },
            onkeydown: move |e: KeyboardEvent| {
                if browsable && e.key() == Key::Enter {
                    state.open_tab(conn, table.clone());
                }
            },
            span { class: "object-icon {kind_class(object.kind)}", {kind_icon(object.kind)} }
            span { class: "object-name", "{object.name}" }
            if !object.detail.is_empty() {
                span { class: "object-detail", "{object.detail}" }
            }
        }
    }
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
