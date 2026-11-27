//! Saved queries of the selected database, listed in the sidebar's objects pane.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCheck, LdChevronRight, LdFileCode, LdPencil, LdTrash2},
    Icon,
};

use crate::app::{AppState, Collapse};

/// `filter`: the objects pane's search text, lowercase and trimmed.
#[component]
pub fn SavedQueries(conn: u64, database: String, filter: String) -> Element {
    let state = use_context::<AppState>();
    let mut open = use_signal(|| true);
    // Query being renamed, and the name typed so far.
    let mut renaming = use_signal(|| None::<(u64, String)>);
    // Query whose delete button was pressed once; a second press deletes.
    let mut deleting = use_signal(|| None::<u64>);

    let queries: Vec<_> = state
        .data
        .read()
        .queries
        .iter()
        .filter(|q| q.conn == conn && q.database == database)
        .filter(|q| filter.is_empty() || q.name.to_lowercase().contains(&filter))
        .cloned()
        .collect();
    if queries.is_empty() {
        return rsx! {};
    }
    let active = *state.active_tab.read();
    let open_id = state.tabs.read().iter().find(|t| Some(t.id) == active).and_then(|t| t.saved);
    let mut commit = move || {
        if let Some((id, name)) = renaming() {
            renaming.set(None);
            state.update(|d| d.rename_query(id, &name));
            // An open tab of this query shows the new name too.
            let mut tabs = state.tabs;
            for t in tabs.write().iter_mut().filter(|t| t.saved == Some(id)) {
                if !name.trim().is_empty() {
                    t.table.display = name.trim().to_string();
                }
            }
        }
    };

    rsx! {
        div { class: "group",
            div { class: "group-head", onclick: move |_| open.toggle(),
                span { class: if open() || !filter.is_empty() { "chevron open" } else { "chevron" },
                    Icon { icon: LdChevronRight }
                }
                span { class: "group-name", "Saved queries" }
                span { class: "count", "{queries.len()}" }
            }
            Collapse { open: open() || !filter.is_empty(),
                div { class: "group-body",
                    for q in queries {
                        div {
                            key: "{q.id}",
                            class: if open_id == Some(q.id) { "tree-item object browsable selected" } else { "tree-item object browsable" },
                            role: "button",
                            tabindex: 0,
                            title: "{q.sql}",
                            onclick: {
                                let q = q.clone();
                                move |_| {
                                    if renaming.peek().is_none() {
                                        state.open_saved(q.clone());
                                    }
                                }
                            },
                            onkeydown: {
                                let q = q.clone();
                                move |e: KeyboardEvent| {
                                    if e.key() == Key::Enter && renaming.peek().is_none() {
                                        state.open_saved(q.clone());
                                    } else if e.key() == Key::F2 {
                                        renaming.set(Some((q.id, q.name.clone())));
                                    }
                                }
                            },
                            span { class: "object-icon k-routine",
                                Icon { icon: LdFileCode }
                            }
                            if renaming.read().as_ref().is_some_and(|(id, _)| *id == q.id) {
                                input {
                                    class: "rename",
                                    value: renaming.read().as_ref().map(|(_, n)| n.clone()).unwrap_or_default(),
                                    onmounted: move |e| async move {
                                        let _ = e.set_focus(true).await;
                                    },
                                    onclick: move |e| e.stop_propagation(),
                                    oninput: move |e| renaming.set(Some((q.id, e.value()))),
                                    onkeydown: move |e| {
                                        e.stop_propagation();
                                        match e.key() {
                                            Key::Enter => commit(),
                                            Key::Escape => renaming.set(None),
                                            _ => {}
                                        }
                                    },
                                    onblur: move |_| commit(),
                                }
                            } else {
                                span {
                                    class: "object-name",
                                    ondoubleclick: {
                                        let name = q.name.clone();
                                        move |e: MouseEvent| {
                                            e.stop_propagation();
                                            renaming.set(Some((q.id, name.clone())));
                                        }
                                    },
                                    "{q.name}"
                                }
                                button {
                                    class: "icon-btn more-btn",
                                    title: "Rename (F2)",
                                    onclick: {
                                        let name = q.name.clone();
                                        move |e: MouseEvent| {
                                            e.stop_propagation();
                                            renaming.set(Some((q.id, name.clone())));
                                        }
                                    },
                                    Icon { icon: LdPencil }
                                }
                                if deleting() == Some(q.id) {
                                    button {
                                        class: "icon-btn danger confirm-delete",
                                        title: "Click again to delete",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            deleting.set(None);
                                            state.update(|d| d.delete_query(q.id));
                                            // An open tab keeps its text but is no longer saved.
                                            let mut tabs = state.tabs;
                                            for t in tabs.write().iter_mut().filter(|t| t.saved == Some(q.id)) {
                                                t.saved = None;
                                            }
                                        },
                                        onmouseleave: move |_| deleting.set(None),
                                        Icon { icon: LdCheck }
                                    }
                                } else {
                                    button {
                                        class: "icon-btn danger more-btn",
                                        title: "Delete",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            deleting.set(Some(q.id));
                                        },
                                        Icon { icon: LdTrash2 }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
