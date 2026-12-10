//! Trail of every query the app runs for the user (editor runs, row saves, structure
//! changes), one JSON object per line in `query-log.jsonl` next to the config file.
//! Entries older than [`KEEP_DAYS`] are dropped when the app starts.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdClipboardCopy, LdX},
    Icon,
};
use serde::{Deserialize, Serialize};

use crate::app::{AppState, SearchBox};

const FILE: &str = "query-log.jsonl";
pub const KEEP_DAYS: u64 = 30;
/// At most this many entries are kept in memory (and loaded at start).
pub const KEEP_ENTRIES: usize = 5_000;
/// Logged SQL is cut at this many characters.
const SQL_LIMIT: usize = 20_000;

/// Make an entry fit for the log: very long SQL cut short, and the secrets of Redis
/// commands that carry them (AUTH, ACL SETUSER, CONFIG SET requirepass…) masked.
pub fn tidy(entry: &mut LogEntry) {
    if let Some((cut, _)) = entry.sql.char_indices().nth(SQL_LIMIT) {
        entry.sql.truncate(cut);
        entry.sql.push_str(" …");
    }
    if entry.engine == "Redis" || entry.source == "Console" {
        let words: Vec<&str> = entry.sql.split_whitespace().collect();
        let upper: Vec<String> = words.iter().map(|w| w.to_ascii_uppercase()).collect();
        let secret = match upper.first().map(String::as_str) {
            Some("AUTH" | "MIGRATE") => true,
            Some("ACL") => upper.get(1).is_some_and(|s| s == "SETUSER"),
            Some("CONFIG") => upper.iter().any(|w| matches!(w.as_str(), "REQUIREPASS" | "MASTERAUTH" | "MASTERUSER")),
            Some("HELLO") => upper.iter().any(|w| w == "AUTH"),
            _ => false,
        };
        if secret {
            entry.sql = format!("{} …(arguments hidden)", words.iter().take(2).copied().collect::<Vec<_>>().join(" "));
        }
    }
}
/// Entries drawn at once; the search narrows the rest.
const SHOWN: usize = 300;

/// One query sent to a server.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LogEntry {
    /// Unix seconds.
    pub at: u64,
    pub conn: u64,
    /// Connection name and engine at the time, so the entry still reads after a rename or delete.
    pub conn_name: String,
    pub engine: String,
    pub database: String,
    /// What ran it: "Editor", "Row edit" or "Structure".
    pub source: String,
    pub sql: String,
    pub millis: u64,
    /// Rows returned, for statements that return rows.
    pub rows: Option<usize>,
    pub affected: Option<u64>,
    pub error: Option<String>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn path() -> io::Result<PathBuf> {
    crate::store::dir()
        .map(|d| d.join(FILE))
        .ok_or_else(|| io::Error::other("no config directory found"))
}

/// The log, newest first, without entries older than [`KEEP_DAYS`].
pub fn load() -> Vec<LogEntry> {
    path().map(|p| load_from(&p, now())).unwrap_or_default()
}

/// Read the log and rewrite the file if anything was too old (or unreadable).
fn load_from(path: &Path, now: u64) -> Vec<LogEntry> {
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let cutoff = now.saturating_sub(KEEP_DAYS * 86_400);
    let lines = text.lines().filter(|l| !l.trim().is_empty()).count();
    let mut entries: Vec<LogEntry> = text
        .lines()
        .filter_map(|l| serde_json::from_str::<LogEntry>(l).ok())
        .filter(|e| e.at >= cutoff)
        .collect();
    if entries.len() != lines {
        if let Err(e) = rewrite(path, &entries) {
            eprintln!("Could not prune {}: {e}", path.display());
        }
    }
    entries.reverse();
    entries.truncate(KEEP_ENTRIES);
    entries
}

fn open_options() -> fs::OpenOptions {
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

fn line(entry: &LogEntry) -> io::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(entry)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Replace the file with `entries` (oldest first) atomically.
fn rewrite(path: &Path, entries: &[LogEntry]) -> io::Result<()> {
    let tmp = path.with_extension("jsonl.tmp");
    let mut file = open_options().write(true).create(true).truncate(true).open(&tmp)?;
    for e in entries {
        file.write_all(&line(e)?)?;
    }
    file.sync_all()?;
    fs::rename(&tmp, path)
}

fn append_to(path: &Path, entry: &LogEntry) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // One write per line, so concurrent appends don't interleave.
    open_options().append(true).create(true).open(path)?.write_all(&line(entry)?)
}

pub fn append(entry: &LogEntry) -> Result<(), String> {
    path()
        .and_then(|p| append_to(&p, entry))
        .map_err(|e| format!("Could not write the query log: {e}"))
}

/// "2026-11-27 14:03:09" (UTC) for a Unix time.
pub(crate) fn utc(at: u64) -> String {
    let (days, secs) = (at / 86_400, at % 86_400);
    // Civil-from-days, Howard Hinnant's algorithm.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y}-{m:02}-{d:02} {:02}:{:02}:{:02}", secs / 3600, secs % 3600 / 60, secs % 60)
}

fn duration(millis: u64) -> String {
    if millis < 1000 { format!("{millis} ms") } else { format!("{:.2} s", millis as f64 / 1000.0) }
}

/// Dialog listing the log, newest first. `open` closes it.
#[component]
pub fn QueryLogDialog(open: Signal<bool>) -> Element {
    let state = use_context::<AppState>();
    let query = use_signal(String::new);
    let mut failed_only = use_signal(|| false);
    let mut expanded = use_signal(|| None::<usize>);
    let mut open = open;

    let log = state.query_log.read();
    let q = query.read().trim().to_lowercase();
    let matches: Vec<(usize, LogEntry)> = log
        .iter()
        .enumerate()
        .filter(|(_, e)| !failed_only() || e.error.is_some())
        .filter(|(_, e)| {
            q.is_empty()
                || e.sql.to_lowercase().contains(&q)
                || e.conn_name.to_lowercase().contains(&q)
                || e.database.to_lowercase().contains(&q)
        })
        .map(|(i, e)| (i, e.clone()))
        .collect();
    let total = log.len();
    drop(log);
    let count = matches.len();
    let path = path().map(|p| p.display().to_string()).unwrap_or_default();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| open.set(false) }
        div {
            class: "modal log-modal",
            role: "dialog",
            aria_label: "Query log",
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
                span { class: "modal-title", "Query log" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| open.set(false),
                    Icon { icon: LdX }
                }
            }
            p { class: "muted modal-hint",
                "{total} queries from the last {KEEP_DAYS} days, newest first. Times are UTC. Saved in {path}"
            }
            div { class: "log-tools",
                SearchBox {
                    value: query,
                    placeholder: "Search SQL, connection or database",
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: failed_only(),
                        onchange: move |e| failed_only.set(e.checked()),
                    }
                    "Failed only"
                }
            }
            div { class: "log-list",
                if matches.is_empty() {
                    p { class: "empty", "No queries." }
                }
                for (i, e) in matches.into_iter().take(SHOWN) {
                    div {
                        key: "{i}",
                        class: if e.error.is_some() { "log-entry failed" } else { "log-entry" },
                        div {
                            class: "log-meta num",
                            onclick: move |_| expanded.set(if expanded() == Some(i) { None } else { Some(i) }),
                            span { class: "log-time", "{utc(e.at)}" }
                            span { class: "log-tag", "{e.source}" }
                            span { "{e.conn_name}" }
                            span { class: "muted", "{e.engine} · {e.database}" }
                            span { class: "spacer" }
                            if let Some(n) = e.rows {
                                span { class: "muted", "{n} rows" }
                            }
                            if let Some(n) = e.affected.filter(|n| *n > 0) {
                                span { class: "muted", "{n} affected" }
                            }
                            span { class: "muted", "{duration(e.millis)}" }
                            if e.error.is_some() {
                                span { class: "history-err", "failed" }
                            }
                        }
                        pre {
                            class: if expanded() == Some(i) { "log-sql open" } else { "log-sql" },
                            onclick: move |_| expanded.set(Some(i)),
                            "{e.sql}"
                        }
                        if expanded() == Some(i) {
                            if let Some(err) = &e.error {
                                div { class: "history-err pre-wrap", "{err}" }
                            }
                            div { class: "actions",
                                button {
                                    class: "btn",
                                    onclick: {
                                        let sql = e.sql.clone();
                                        move |_| {
                                            let arg = serde_json::to_string(&sql).unwrap_or_default();
                                            let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                                        }
                                    },
                                    Icon { icon: LdClipboardCopy }
                                    "Copy SQL"
                                }
                            }
                        }
                    }
                }
                if count > SHOWN {
                    p { class: "muted modal-hint", "Showing {SHOWN} of {count}. Search to narrow." }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00:00");
        assert_eq!(utc(1_795_791_789), "2026-11-27 15:03:09");
    }

    #[test]
    fn prunes_old_entries() {
        let path = std::env::temp_dir().join(format!("nidoran-log-{}.jsonl", std::process::id()));
        let _ = fs::remove_file(&path);
        let day = 86_400;
        let now = 100 * day;
        for (at, sql) in [(now - 31 * day, "old"), (now - 29 * day, "kept"), (now, "new")] {
            append_to(&path, &LogEntry { at, sql: sql.into(), ..Default::default() }).unwrap();
        }
        fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(b"not json\n").unwrap();

        let sqls = |v: Vec<LogEntry>| v.into_iter().map(|e| e.sql).collect::<Vec<_>>();
        assert_eq!(sqls(load_from(&path, now)), ["new", "kept"], "newest first, old and bad lines gone");
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 2, "file rewritten");
        assert_eq!(sqls(load_from(&path, now)), ["new", "kept"]);
        let _ = fs::remove_file(&path);
    }
}
