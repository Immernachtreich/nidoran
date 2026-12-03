//! Server activity tab: the sessions on a Postgres or MySQL server and what each runs,
//! refreshed every few seconds, with buttons to cancel a session's query or end it.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdActivity, LdBan, LdCircleAlert, LdLoaderCircle, LdOctagonX, LdRefreshCw, LdTimer},
    Icon,
};

use crate::{app::AppState, db::QueryOutput, results::ResultGrid};

/// Seconds between refreshes while auto refresh is on.
const EVERY: u64 = 3;

#[component]
pub fn ActivityView(id: u64, conn: u64, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let data = use_signal(|| None::<Result<(QueryOutput, Vec<bool>), String>>);
    let loading = use_signal(|| false);
    let mut hide_idle = use_signal(|| true);
    let mut auto = use_signal(|| true);
    // Session id of the picked row, and the action waiting for a second click (true: end the session).
    let mut selected = use_signal(|| None::<String>);
    let mut armed = use_signal(|| None::<bool>);
    let message = use_signal(|| None::<Result<String, String>>);

    let load = move || {
        let (mut loading, mut data) = (loading, data);
        if *loading.peek() {
            return;
        }
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else { return };
        loading.set(true);
        spawn(async move {
            let result = pool.activity().await;
            loading.set(false);
            data.set(Some(result));
        });
    };
    use_hook(load);
    // Auto refresh, only while this tab is showing.
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(EVERY)).await;
            if *auto.peek() && *state.active_tab.peek() == Some(id) && !*state.form_open.peek() {
                load();
            }
        }
    });

    let kill = move |connection: bool| {
        let (mut armed, mut message) = (armed, message);
        let Some(session) = selected.peek().clone() else { return };
        if *armed.peek() != Some(connection) {
            armed.set(Some(connection));
            return;
        }
        armed.set(None);
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else { return };
        let Ok(pid) = session.parse::<u64>() else { return };
        spawn(async move {
            let done = pool.kill(pid, connection).await;
            message.set(Some(match done {
                Ok(()) if connection => Ok(format!("Ended session {pid}")),
                Ok(()) => Ok(format!("Cancelled the query of session {pid}")),
                Err(e) => Err(e),
            }));
            load();
        });
    };

    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    // Rows shown (idle ones hidden), and where the picked session is among them.
    let shown: Option<QueryOutput> = match &*data.read() {
        Some(Ok((out, idle))) => {
            let rows = out
                .rows
                .iter()
                .zip(idle)
                .filter(|(_, idle)| !hide_idle() || !**idle)
                .map(|(r, _)| r.clone())
                .collect();
            Some(QueryOutput { rows, ..out.clone() })
        }
        _ => None,
    };
    let current = shown.as_ref().and_then(|o| {
        let picked = selected.read().clone()?;
        o.rows.iter().position(|r| r.first().cloned().flatten().as_deref() == Some(picked.as_str()))
    });
    let picked = current.and(selected());
    let summary = match (&shown, &*data.read()) {
        (Some(o), Some(Ok((all, _)))) => format!("{} of {} sessions", o.rows.len(), all.rows.len()),
        _ => String::new(),
    };

    rsx! {
        div { class: "table-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdActivity }
                }
                div { class: "table-title",
                    h2 { "Server activity" }
                    span { class: "muted", "{conn_name}" }
                }
                span { class: "spacer" }
                if loading() {
                    Icon { icon: LdLoaderCircle, class: "spin muted" }
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: hide_idle(),
                        onchange: move |e| hide_idle.set(e.checked()),
                    }
                    "Hide idle"
                }
                button {
                    class: if auto() { "btn on" } else { "btn" },
                    title: "Refresh every {EVERY} s while this tab is open",
                    onclick: move |_| auto.toggle(),
                    Icon { icon: LdTimer }
                    "Auto"
                }
                button {
                    class: "btn",
                    title: "Refresh",
                    onclick: move |_| load(),
                    Icon { icon: LdRefreshCw }
                    "Refresh"
                }
                button {
                    class: "btn btn-danger",
                    disabled: picked.is_none(),
                    title: "Stop the query the selected session is running",
                    onclick: move |_| kill(false),
                    Icon { icon: LdBan }
                    if armed() == Some(false) {
                        "Click again to cancel"
                    } else {
                        "Cancel query"
                    }
                }
                button {
                    class: "btn btn-danger",
                    disabled: picked.is_none(),
                    title: "Disconnect the selected session (rolls back its open transaction)",
                    onclick: move |_| kill(true),
                    Icon { icon: LdOctagonX }
                    if armed() == Some(true) {
                        "Click again to end"
                    } else {
                        "End session"
                    }
                }
            }
            match message() {
                Some(Ok(m)) => rsx! {
                    div { class: "alert ok table-note", "{m}" }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err table-note",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                None => rsx! {},
            }
            match (shown, data()) {
                (_, Some(Err(e))) => rsx! {
                    div { class: "alert err table-note",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                (Some(out), _) => rsx! {
                    ResultGrid {
                        out,
                        summary,
                        conn,
                        database: String::new(),
                        on_row: move |r: usize| {
                            let id = match &*data.peek() {
                                Some(Ok((all, idle))) => {
                                    all.rows
                                        .iter()
                                        .zip(idle)
                                        .filter(|(_, idle)| !*hide_idle.peek() || !**idle)
                                        .nth(r)
                                        .and_then(|(row, _)| row.first().cloned().flatten())
                                }
                                _ => None,
                            };
                            if id != *selected.peek() {
                                armed.set(None);
                            }
                            selected.set(id);
                        },
                        current,
                    }
                },
                _ => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading…"
                    }
                },
            }
        }
    }
}
