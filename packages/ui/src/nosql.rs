//! What the Redis and MongoDB views share: the safety checks, the query log, and a
//! confirm dialog.

use std::time::Instant;

use dioxus::prelude::*;
use dioxus_free_icons::{icons::ld_icons::LdTriangleAlert, Icon};

use crate::{app::AppState, db::Safety, querylog::LogEntry};

/// Whether `conn` is marked "Confirm changes" (Edit connection → Safety).
pub fn needs_confirm(state: AppState, conn: u64) -> bool {
    state.sessions.peek().get(&conn).is_some_and(|s| s.config.safety == Safety::Confirm)
}

/// Whether `conn` is read-only: views hide what would change data.
pub fn read_only(state: AppState, conn: u64) -> bool {
    state.sessions.read().get(&conn).is_some_and(|s| s.config.safety == Safety::ReadOnly)
}

/// Record a command or operation in the query log.
#[allow(clippy::too_many_arguments)]
pub fn log(state: AppState, conn: u64, database: &str, source: &str, text: String, started: Instant, rows: Option<usize>, error: Option<String>) {
    state.log_query(
        conn,
        LogEntry {
            database: database.to_string(),
            source: source.to_string(),
            sql: text,
            millis: started.elapsed().as_millis() as u64,
            rows,
            error,
            ..Default::default()
        },
    );
}

/// "Do this?" with the change spelled out in `detail`.
#[component]
pub fn ConfirmDialog(title: String, detail: String, action: String, danger: bool, on_confirm: EventHandler<()>, on_cancel: EventHandler<()>) -> Element {
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_cancel.call(()) }
        div {
            class: "modal confirm",
            role: "alertdialog",
            aria_label: "{title}",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_cancel.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "{title}" }
            }
            if danger {
                div { class: "alert err",
                    Icon { icon: LdTriangleAlert }
                    span { "This can't be undone." }
                }
            }
            pre { class: "nosql-detail", "{detail}" }
            div { class: "actions",
                button { class: "btn", onclick: move |_| on_cancel.call(()), "Cancel" }
                button {
                    class: if danger { "btn btn-danger" } else { "btn btn-primary" },
                    onclick: move |_| on_confirm.call(()),
                    "{action}"
                }
            }
        }
    }
}
