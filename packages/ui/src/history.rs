//! Query history: every editor run (`Data.history`), searchable by text, connection, time
//! and outcome. Starred runs are kept past the history limit. Two runs can be compared
//! line by line.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdArrowLeft, LdCopy, LdDiff, LdSquarePen, LdStar, LdX},
    Icon,
};

use crate::{
    app::{AppState, SearchBox},
    querylog::now,
    store::HistoryEntry,
};

/// How far back the list goes.
const PERIODS: [(u64, &str); 4] = [(0, "Any time"), (86_400, "Last 24 hours"), (7 * 86_400, "Last 7 days"), (30 * 86_400, "Last 30 days")];

/// One line of a diff.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    Same,
    Removed,
    Added,
}

/// Line diff of `a` → `b` (longest common subsequence). Very long texts fall back to
/// "all removed, all added" rather than taking quadratic time.
pub fn line_diff(a: &str, b: &str) -> Vec<(Change, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    if a.len() * b.len() > 4_000_000 {
        let mut out: Vec<(Change, String)> = a.iter().map(|l| (Change::Removed, l.to_string())).collect();
        out.extend(b.iter().map(|l| (Change::Added, l.to_string())));
        return out;
    }
    // lcs[i][j]: common lines of a[i..] and b[j..].
    let mut lcs = vec![vec![0u32; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            out.push((Change::Same, a[i].to_string()));
            i += 1;
            j += 1;
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            // Removed lines before the added ones that replace them.
            out.push((Change::Removed, a[i].to_string()));
            i += 1;
        } else {
            out.push((Change::Added, b[j].to_string()));
            j += 1;
        }
    }
    out
}

/// Whether `h` matches every word of `query` (in its SQL or database, any case).
fn matches(h: &HistoryEntry, query: &str) -> bool {
    let hay = format!("{} {}", h.sql, h.database).to_lowercase();
    query.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

pub(crate) fn when(at: u64) -> String {
    let secs = now().saturating_sub(at);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

/// Same run: history entries have no id, but time, connection and text tell them apart.
fn same(a: &HistoryEntry, b: &HistoryEntry) -> bool {
    a.at == b.at && a.conn == b.conn && a.sql == b.sql
}

/// The history dialog. `conn` preselects that connection's runs; `on_pick` gets the run
/// chosen with "Open".
#[component]
pub fn HistoryDialog(conn: Option<u64>, on_pick: EventHandler<HistoryEntry>, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let query = use_signal(String::new);
    let mut conn_filter = use_signal(|| conn);
    let mut period = use_signal(|| 0u64);
    let mut starred_only = use_signal(|| false);
    let mut failed_only = use_signal(|| false);
    // Runs ticked for comparing (at most two), and whether the diff is showing.
    let mut picked = use_signal(Vec::<HistoryEntry>::new);
    let mut comparing = use_signal(|| false);

    let data = state.data.read();
    let conn_name = |id: u64| data.connections.iter().find(|c| c.id == id).map(|c| c.display_name()).unwrap_or_else(|| "Deleted connection".into());
    // Connections that have runs, for the filter.
    let mut conns: Vec<(u64, String)> = Vec::new();
    for h in &data.history {
        if !conns.iter().any(|(id, _)| *id == h.conn) {
            conns.push((h.conn, conn_name(h.conn)));
        }
    }
    let since = match period() {
        0 => 0,
        p => now().saturating_sub(p),
    };
    let q = query.read().clone();
    let list: Vec<(HistoryEntry, String)> = data
        .history
        .iter()
        .filter(|h| conn_filter().is_none_or(|c| h.conn == c))
        .filter(|h| h.at >= since && (!starred_only() || h.starred) && (!failed_only() || h.error.is_some()))
        .filter(|h| matches(h, &q))
        .map(|h| (h.clone(), conn_name(h.conn)))
        .collect();
    let total = data.history.len();
    drop(data);

    let star = move |h: HistoryEntry| {
        state.update(|d| {
            if let Some(e) = d.history.iter_mut().find(|e| same(e, &h)) {
                e.starred = !e.starred;
            }
        });
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal history-dialog",
            role: "dialog",
            aria_label: "Query history",
            tabindex: -1,
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    if comparing() {
                        comparing.set(false);
                    } else {
                        on_close.call(());
                    }
                }
            },
            div { class: "guide-head",
                if comparing() {
                    button {
                        class: "icon-btn",
                        title: "Back to the list",
                        onclick: move |_| comparing.set(false),
                        Icon { icon: LdArrowLeft }
                    }
                    span { class: "modal-title", "Compare runs" }
                } else {
                    span { class: "modal-title", "Query history" }
                    span { class: "muted num", "{list.len()} of {total}" }
                }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close (Esc)",
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            if comparing() && picked.read().len() == 2 {
                {
                    let p = picked.read();
                    // Older run first, so the diff reads as what changed since.
                    let (a, b) = if p[0].at <= p[1].at { (&p[0], &p[1]) } else { (&p[1], &p[0]) };
                    let diff = line_diff(a.sql.trim(), b.sql.trim());
                    let changed = diff.iter().filter(|(c, _)| *c != Change::Same).count();
                    rsx! {
                        div { class: "history-diff-head muted num",
                            span { class: "diff-removed-label", "− {when(a.at)} · {a.database}" }
                            span { class: "diff-added-label", "+ {when(b.at)} · {b.database}" }
                            span { class: "spacer" }
                            if changed == 0 {
                                span { "Same text" }
                            } else {
                                span { "{changed} lines differ" }
                            }
                        }
                        pre { class: "history-diff",
                            for (i, (change, line)) in diff.into_iter().enumerate() {
                                div {
                                    key: "{i}",
                                    class: match change {
                                        Change::Same => "diff-line",
                                        Change::Removed => "diff-line removed",
                                        Change::Added => "diff-line added",
                                    },
                                    span { class: "diff-sign",
                                        match change {
                                            Change::Same => " ",
                                            Change::Removed => "−",
                                            Change::Added => "+",
                                        }
                                    }
                                    "{line}"
                                }
                            }
                        }
                    }
                }
            } else {
                div { class: "history-filters",
                    SearchBox { value: query, placeholder: "Search SQL and databases" }
                    select {
                        class: "select",
                        title: "Connection",
                        onchange: move |e| conn_filter.set(e.value().parse().ok()),
                        option { value: "", selected: conn_filter().is_none(), "All connections" }
                        for (id, name) in conns {
                            option {
                                key: "{id}",
                                value: "{id}",
                                selected: conn_filter() == Some(id),
                                "{name}"
                            }
                        }
                    }
                    select {
                        class: "select",
                        title: "When",
                        onchange: move |e| period.set(e.value().parse().unwrap_or(0)),
                        for (secs, label) in PERIODS {
                            option {
                                key: "{secs}",
                                value: "{secs}",
                                selected: period() == secs,
                                "{label}"
                            }
                        }
                    }
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: starred_only(),
                            onchange: move |e| starred_only.set(e.checked()),
                        }
                        "Starred"
                    }
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: failed_only(),
                            onchange: move |e| failed_only.set(e.checked()),
                        }
                        "Failed"
                    }
                    span { class: "spacer" }
                    button {
                        class: "btn",
                        disabled: picked.read().len() != 2,
                        title: "Tick two runs to compare their SQL",
                        onclick: move |_| comparing.set(true),
                        Icon { icon: LdDiff }
                        "Compare ({picked.read().len()}/2)"
                    }
                }
                div { class: "history-list",
                    if list.is_empty() {
                        p { class: "empty",
                            if total == 0 {
                                "Nothing run yet"
                            } else {
                                "No runs match"
                            }
                        }
                    }
                    for (i, (h, name)) in list.into_iter().enumerate() {
                        {
                            let ticked = picked.read().iter().any(|p| same(p, &h));
                            let (h1, h2, h3, h4) = (h.clone(), h.clone(), h.clone(), h.clone());
                            rsx! {
                                div {
                                    key: "{i}",
                                    class: if h.error.is_some() { "history-row failed" } else { "history-row" },
                                    input {
                                        r#type: "checkbox",
                                        title: "Tick two runs to compare them",
                                        checked: ticked,
                                        onchange: move |e| {
                                            let mut p = picked.write();
                                            p.retain(|x| !same(x, &h1));
                                            if e.checked() {
                                                p.push(h1.clone());
                                                if p.len() > 2 {
                                                    p.remove(0);
                                                }
                                            }
                                        },
                                    }
                                    button {
                                        class: if h.starred { "icon-btn star on" } else { "icon-btn star" },
                                        title: if h.starred { "Unstar" } else { "Star: kept however long the history gets" },
                                        onclick: move |_| star(h2.clone()),
                                        Icon { icon: LdStar }
                                    }
                                    div { class: "history-body",
                                        div { class: "history-meta muted num",
                                            span { title: "{crate::querylog::utc(h.at)} UTC", "{when(h.at)}" }
                                            span { "{name}" }
                                            span { "{h.database}" }
                                            span { "{h.millis} ms" }
                                            if let Some(e) = &h.error {
                                                span { class: "history-err", title: "{e}", "failed" }
                                            }
                                        }
                                        code { title: "{h.sql}", "{h.sql.trim()}" }
                                    }
                                    div { class: "history-actions",
                                        button {
                                            class: "icon-btn",
                                            title: "Copy the SQL",
                                            onclick: move |_| {
                                                let arg = serde_json::to_string(&h3.sql).unwrap_or_default();
                                                let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                                            },
                                            Icon { icon: LdCopy }
                                        }
                                        button {
                                            class: "btn",
                                            title: "Open in the editor",
                                            onclick: move |_| on_pick.call(h4.clone()),
                                            Icon { icon: LdSquarePen }
                                            "Open"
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffs_lines() {
        let d = line_diff("select a\nfrom t\nwhere x = 1", "select a, b\nfrom t\nwhere x = 1\norder by a");
        let marks: Vec<(Change, &str)> = d.iter().map(|(c, l)| (*c, l.as_str())).collect();
        assert_eq!(
            marks,
            [
                (Change::Removed, "select a"),
                (Change::Added, "select a, b"),
                (Change::Same, "from t"),
                (Change::Same, "where x = 1"),
                (Change::Added, "order by a"),
            ]
        );
        assert!(line_diff("same", "same").iter().all(|(c, _)| *c == Change::Same));
    }

    #[test]
    fn searches_every_word() {
        let h = HistoryEntry { conn: 1, database: "shop".into(), sql: "SELECT * FROM Orders".into(), at: 0, millis: 0, error: None, starred: false };
        assert!(matches(&h, "orders select"));
        assert!(matches(&h, "shop"));
        assert!(!matches(&h, "orders users"));
    }
}
