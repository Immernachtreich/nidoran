//! "Where you left off" on the welcome page: objects opened lately ([`Data::recent`]),
//! the last queries run ([`Data::history`]) and the connections used most recently.
//! Each opens again in one click, connecting first if needed.
//!
//! [`Data::recent`]: crate::store::Data::recent
//! [`Data::history`]: crate::store::Data::history

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdDatabase, LdSquareTerminal, LdTable},
    Icon,
};

use crate::{
    app::AppState,
    store::{Data, HistoryEntry, Recent},
};

/// Entries per column.
const SHOWN: usize = 6;

/// Connections by when they were last used (opened an object or ran a query), newest first.
fn recent_connections(data: &Data) -> Vec<(u64, u64)> {
    let mut last: Vec<(u64, u64)> = Vec::new();
    let uses = data.recent.iter().map(|r| (r.conn, r.at)).chain(data.history.iter().map(|h| (h.conn, h.at)));
    for (conn, at) in uses {
        if !data.connections.iter().any(|c| c.id == conn) {
            continue;
        }
        match last.iter_mut().find(|(c, _)| *c == conn) {
            Some(e) => e.1 = e.1.max(at),
            None => last.push((conn, at)),
        }
    }
    last.sort_by_key(|e| std::cmp::Reverse(e.1));
    last
}

impl AppState {
    /// Open a recent object again, connecting first if needed.
    pub fn open_recent(self, r: Recent) {
        let open = move |r: Recent| match r.tool {
            Some(tool) => self.open_object(r.conn, r.table.database, r.table.name, tool),
            None => self.open_tab(r.conn, r.table, false),
        };
        if self.sessions.peek().contains_key(&r.conn) {
            open(r);
            return;
        }
        let Some(config) = self.data.peek().connections.iter().find(|c| c.id == r.conn).cloned() else { return };
        dioxus::dioxus_core::spawn_forever(async move {
            if self.connect(config).await.is_ok() {
                open(r);
            }
        });
    }

    /// Show a connection's databases, connecting if it isn't open.
    pub fn open_connection(self, conn: u64) {
        let mut focused = self.focused;
        if self.sessions.peek().contains_key(&conn) {
            focused.set(Some(conn));
            return;
        }
        let Some(config) = self.data.peek().connections.iter().find(|c| c.id == conn).cloned() else { return };
        dioxus::dioxus_core::spawn_forever(async move {
            // A failure shows under the connection in the sidebar.
            let _ = self.connect(config).await;
        });
    }
}

#[component]
pub fn RecentWork() -> Element {
    let state = use_context::<AppState>();
    let data = state.data.read();
    let name_of = |conn: u64| data.connections.iter().find(|c| c.id == conn).map(|c| c.name.clone());
    let objects: Vec<(Recent, String)> =
        data.recent.iter().filter_map(|r| Some((r.clone(), name_of(r.conn)?))).take(SHOWN).collect();
    let queries: Vec<(HistoryEntry, String)> = data
        .history
        .iter()
        .filter(|h| h.error.is_none())
        .filter_map(|h| Some((h.clone(), name_of(h.conn)?)))
        .take(SHOWN)
        .collect();
    let conns: Vec<(u64, String, u64)> =
        recent_connections(&data).into_iter().filter_map(|(c, at)| Some((c, name_of(c)?, at))).take(SHOWN).collect();
    drop(data);
    if objects.is_empty() && queries.is_empty() && conns.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "recent-work",
            h2 { class: "section-label", "Where you left off" }
            div { class: "recent-cols",
                if !objects.is_empty() {
                    div { class: "recent-col",
                        h3 { "Tables" }
                        for (i, (r, conn_name)) in objects.into_iter().enumerate() {
                            button {
                                key: "{i}",
                                class: "recent-item",
                                title: "Open {r.table.display}",
                                onclick: {
                                    let r = r.clone();
                                    move |_| state.open_recent(r.clone())
                                },
                                Icon { icon: LdTable }
                                span { class: "recent-main", "{r.table.display}" }
                                span { class: "recent-sub", "{conn_name} · {r.table.database} · {crate::history::when(r.at)}" }
                            }
                        }
                    }
                }
                if !queries.is_empty() {
                    div { class: "recent-col",
                        h3 { "Queries" }
                        for (i, (h, conn_name)) in queries.into_iter().enumerate() {
                            {
                                let first = h.sql.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
                                rsx! {
                                    button {
                                        key: "{i}",
                                        class: "recent-item",
                                        title: "{h.sql}",
                                        onclick: {
                                            let h = h.clone();
                                            move |_| state.open_query_on(h.conn, h.database.clone(), h.sql.clone())
                                        },
                                        Icon { icon: LdSquareTerminal }
                                        span { class: "recent-main mono", "{first}" }
                                        span { class: "recent-sub", "{conn_name} · {h.database} · {crate::history::when(h.at)}" }
                                    }
                                }
                            }
                        }
                    }
                }
                if !conns.is_empty() {
                    div { class: "recent-col",
                        h3 { "Connections" }
                        for (conn , name , at) in conns {
                            button {
                                key: "{conn}",
                                class: "recent-item",
                                onclick: move |_| state.open_connection(conn),
                                Icon { icon: LdDatabase }
                                span { class: "recent-main", "{name}" }
                                span { class: "recent-sub", "{crate::history::when(at)}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{ConnConfig, TableRef};

    #[test]
    fn orders_connections_by_last_use() {
        let mut data = Data::default();
        for id in [1, 2, 3] {
            data.connections.push(ConnConfig { id, ..Default::default() });
        }
        let t = TableRef { database: "d".into(), schema: None, name: "t".into(), display: "t".into() };
        data.recent.push(Recent { conn: 1, table: t.clone(), tool: None, at: 100 });
        data.recent.push(Recent { conn: 9, table: t, tool: None, at: 900 }); // deleted connection
        data.history.push(HistoryEntry { conn: 2, database: "d".into(), sql: "x".into(), at: 200, millis: 0, error: None, starred: false });
        data.history.push(HistoryEntry { conn: 1, database: "d".into(), sql: "x".into(), at: 50, millis: 0, error: None, starred: false });
        assert_eq!(recent_connections(&data), vec![(2, 200), (1, 100)]);
    }
}
