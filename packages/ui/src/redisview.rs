//! Redis views: the key browser in the objects pane, a key's tab (every type, with TTL,
//! rename and delete) and the console. The client is `rediskv.rs`.

use std::{collections::HashSet, time::Instant};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdChevronRight, LdCircleAlert, LdClock, LdFolder, LdKeyRound, LdLoaderCircle, LdPencil, LdPlus, LdRefreshCw,
        LdSave, LdSquareTerminal, LdTrash2, LdX,
    },
    Icon,
};

use crate::{
    app::AppState,
    db::QueryOutput,
    nosql::{self, ConfirmDialog},
    rediskv::{self, KeyInfo, Page, Redis},
    results::ResultGrid,
    store::Tool,
};

fn client(state: AppState, conn: u64) -> Option<Redis> {
    state.sessions.peek().get(&conn).and_then(|s| s.redis())
}

fn db_number(db: &str) -> i64 {
    db.parse().unwrap_or(0)
}

/// Types a new key can have, with labels.
const KINDS: [(&str, &str); 6] =
    [("string", "String"), ("hash", "Hash"), ("list", "List"), ("set", "Set"), ("zset", "Sorted set"), ("stream", "Stream")];

#[component]
fn TypeBadge(kind: String) -> Element {
    let short = match kind.as_str() {
        "string" => "STR".to_string(),
        "hash" => "HASH".into(),
        "list" => "LIST".into(),
        "set" => "SET".into(),
        "zset" => "ZSET".into(),
        "stream" => "STRM".into(),
        other => other.chars().take(4).collect::<String>().to_uppercase(),
    };
    rsx! {
        span { class: "type-badge t-{kind}", title: "{kind}", "{short}" }
    }
}

/// The objects pane for a Redis database: keys found by SCAN, grouped by `:`.
#[component]
pub fn RedisKeysPanel(open: Signal<bool>, grow: f64, conn: u64, db: String) -> Element {
    let state = use_context::<AppState>();
    let mut pattern = use_signal(|| "*".to_string());
    let mut keys = use_signal(Vec::<KeyInfo>::new);
    // Where the scan goes on from; None once it has covered every key.
    let mut cursor = use_signal(|| Some("0".to_string()));
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let expanded = use_signal(HashSet::<String>::new);
    let mut creating = use_signal(|| false);
    let number = db_number(&db);

    // SCAN rounds until a page's worth of keys turned up or the scan is done (a pattern
    // that matches little can take many rounds).
    let load = move |reset: bool| {
        spawn(async move {
            let Some(r) = client(state, conn) else { return };
            if *loading.peek() {
                return;
            }
            loading.set(true);
            error.set(None);
            if reset {
                keys.write().clear();
                cursor.set(Some("0".into()));
            }
            let pat = pattern.peek().clone();
            let mut seen: HashSet<String> = keys.peek().iter().map(|k| k.name.clone()).collect();
            let mut found = 0;
            for _ in 0..50 {
                let Some(from) = cursor.peek().clone() else { break };
                match r.scan(number, &pat, &from).await {
                    Ok((next, batch)) => {
                        // SCAN may return a key twice.
                        let fresh: Vec<KeyInfo> = batch.into_iter().filter(|k| seen.insert(k.name.clone())).collect();
                        found += fresh.len();
                        keys.write().extend(fresh);
                        cursor.set((next != "0").then_some(next));
                    }
                    Err(e) => {
                        error.set(Some(e));
                        break;
                    }
                }
                if found >= rediskv::PAGE {
                    break;
                }
            }
            loading.set(false);
        });
    };
    use_hook(move || {
        load(true);
    });

    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let count = keys.read().len();
    let more = cursor.read().is_some();
    let writable = !nosql::read_only(state, conn);

    rsx! {
        div {
            class: if open() { "pane objects-pane" } else { "pane objects-pane collapsed" },
            style: "flex-grow: {grow}",
            div { class: "pane-head", onclick: move |_| open.toggle(),
                span { class: if open() { "chevron open" } else { "chevron" },
                    Icon { icon: LdChevronRight }
                }
                span { class: "section-label", "Keys" }
                if writable {
                    button {
                        class: "icon-btn",
                        title: "New key",
                        onclick: move |e| {
                            e.stop_propagation();
                            creating.set(true);
                        },
                        Icon { icon: LdPlus }
                    }
                }
                button {
                    class: "icon-btn",
                    title: "Redis console",
                    onclick: {
                        let db = db.clone();
                        move |e: MouseEvent| {
                            e.stop_propagation();
                            state.open_tool(conn, db.clone(), Tool::RedisConsole);
                        }
                    },
                    Icon { icon: LdSquareTerminal }
                }
                button {
                    class: "icon-btn",
                    title: "Scan again",
                    onclick: move |e| {
                        e.stop_propagation();
                        load(true);
                    },
                    Icon { icon: LdRefreshCw }
                }
            }
            div { class: "pane-clip",
                // Sticky: stays put while the list below scrolls.
                div { class: "pane-top",
                    div { class: "pane-sub",
                        Icon { icon: LdKeyRound }
                        span { class: "conn-name", "db{db}" }
                        span { class: "tag", title: "Connection", "{conn_name}" }
                    }
                    label {
                        class: "search",
                        title: "SCAN pattern: * matches anything, ? one character, [ab] a or b",
                        Icon { icon: LdKeyRound }
                        input {
                            r#type: "search",
                            placeholder: "Pattern, e.g. user:*  (Enter)",
                            value: "{pattern}",
                            spellcheck: false,
                            autocomplete: "off",
                            autocapitalize: "off",
                            oninput: move |e| pattern.set(e.value()),
                            onkeydown: move |e| {
                                if e.key() == Key::Enter {
                                    if pattern.peek().trim().is_empty() {
                                        pattern.set("*".into());
                                    }
                                    load(true);
                                }
                            },
                        }
                    }
                }
                div { class: "pane-body",
                    if let Some(e) = error() {
                        div { class: "tree-note err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    }
                    if count == 0 && !loading() && error().is_none() {
                        p { class: "empty", "No keys match \"{pattern}\"" }
                    }
                    div { class: "key-tree",
                        KeyLevel {
                            conn,
                            db: db.clone(),
                            keys,
                            prefix: String::new(),
                            expanded,
                            depth: 0,
                        }
                    }
                    div { class: "key-foot muted",
                        if loading() {
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            "Scanning…"
                        } else {
                            span { class: "num",
                                "{count} key"
                                if count != 1 {
                                    "s"
                                }
                                if !more {
                                    " · all"
                                }
                            }
                            if more {
                                button {
                                    class: "btn",
                                    onclick: move |_| load(false),
                                    "Load more"
                                }
                            }
                        }
                    }
                }
            }
        }
        if creating() {
            NewKeyDialog {
                conn,
                db: db.clone(),
                on_close: move |made: Option<String>| {
                    creating.set(false);
                    if made.is_some() {
                        load(true);
                    }
                },
            }
        }
    }
}

/// The keys and `:` folders directly under `prefix`; open folders list theirs below them.
#[component]
fn KeyLevel(conn: u64, db: String, keys: Signal<Vec<KeyInfo>>, prefix: String, expanded: Signal<HashSet<String>>, depth: usize) -> Element {
    let state = use_context::<AppState>();
    let (folders, leaves) = {
        let all = keys.read();
        let (folders, leaves) = rediskv::level(&all, &prefix, ':');
        (folders, leaves.into_iter().cloned().collect::<Vec<KeyInfo>>())
    };
    let indent = format!("padding-left: {}px", 6 + depth * 14);
    rsx! {
        for (name, count) in folders {
            {
                let path = format!("{prefix}{name}:");
                let is_open = expanded.read().contains(&path);
                rsx! {
                    div {
                        key: "{path}",
                        class: "tree-item key-folder",
                        style: "{indent}",
                        role: "button",
                        tabindex: 0,
                        title: "{path}*",
                        onclick: {
                            let path = path.clone();
                            move |_| {
                                let mut expanded = expanded;
                                let was_open = expanded.write().remove(&path);
                                if !was_open {
                                    expanded.write().insert(path.clone());
                                }
                            }
                        },
                        span { class: if is_open { "chevron open" } else { "chevron" },
                            Icon { icon: LdChevronRight }
                        }
                        Icon { icon: LdFolder }
                        span { class: "object-name", "{name}" }
                        span { class: "object-detail num", "{count}" }
                    }
                    if is_open {
                        KeyLevel {
                            conn,
                            db: db.clone(),
                            keys,
                            prefix: path.clone(),
                            expanded,
                            depth: depth + 1,
                        }
                    }
                }
            }
        }
        for k in leaves {
            {
                let short = k.name.strip_prefix(prefix.as_str()).unwrap_or(&k.name).to_string();
                let ttl = rediskv::ttl_label(k.ttl_ms);
                let binary = k.binary;
                let open = {
                    let (db, name) = (db.clone(), k.name.clone());
                    // A name that isn't UTF-8 can't be sent back as typed text: every command
                    // would address a different key.
                    move || {
                        if !binary {
                            state.open_object(conn, db.clone(), name.clone(), Tool::RedisKey)
                        }
                    }
                };
                rsx! {
                    div {
                        key: "{k.name}",
                        class: if binary { "tree-item object key-item binary-key" } else { "tree-item object browsable key-item" },
                        style: "{indent}",
                        role: "button",
                        tabindex: if binary { "-1" } else { "0" },
                        title: if binary { format!("{} · the name isn't valid UTF-8, so it can't be opened here", k.name) } else { k.name.clone() },
                        onclick: {
                            let open = open.clone();
                            move |_| open()
                        },
                        onkeydown: move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                open();
                            }
                        },
                        TypeBadge { kind: k.kind.clone() }
                        span { class: "object-name", "{short}" }
                        if let Some(ttl) = ttl {
                            span { class: "object-detail key-ttl", title: "Expires in {ttl}",
                                Icon { icon: LdClock }
                                "{ttl}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Labels of a type's two entry fields (None: the field isn't used).
fn entry_labels(kind: &str) -> (Option<&'static str>, Option<&'static str>) {
    match kind {
        "string" => (None, Some("Value")),
        "hash" => (Some("Field"), Some("Value")),
        "list" => (None, Some("Value")),
        "set" => (Some("Member"), None),
        "zset" => (Some("Member"), Some("Score")),
        "stream" => (None, Some("Fields (field=value …)")),
        _ => (None, None),
    }
}

#[component]
fn NewKeyDialog(conn: u64, db: String, on_close: EventHandler<Option<String>>) -> Element {
    let state = use_context::<AppState>();
    let mut name = use_signal(String::new);
    let mut kind = use_signal(|| "string".to_string());
    let mut a = use_signal(String::new);
    let mut b = use_signal(String::new);
    let mut ttl = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut confirming = use_signal(|| false);
    let number = db_number(&db);

    let do_create = {
        let db = db.clone();
        move || {
            let db = db.clone();
            spawn(async move {
                let Some(r) = client(state, conn) else { return };
                let (key, k, a, b) = (name.peek().trim().to_string(), kind.peek().clone(), a.peek().clone(), b.peek().clone());
                if key.is_empty() {
                    error.set(Some("Give the key a name".into()));
                    return;
                }
                let ttl_secs = match ttl.peek().trim() {
                    "" => None,
                    t => match t.parse::<u64>() {
                        Ok(s) if s > 0 => Some(s),
                        _ => {
                            error.set(Some("TTL must be a whole number of seconds".into()));
                            return;
                        }
                    },
                };
                busy.set(true);
                let started = Instant::now();
                let mut result = r.create(number, &key, &k, &a, &b).await;
                if let (Ok(()), Some(s)) = (&result, ttl_secs) {
                    result = r.set_ttl(number, &key, Some(s)).await;
                }
                nosql::log(state, conn, &db, "Redis", format!("create {k} {key}"), started, None, result.clone().err());
                busy.set(false);
                match result {
                    Ok(()) => {
                        state.open_object(conn, db.clone(), key.clone(), Tool::RedisKey);
                        on_close.call(Some(key));
                    }
                    Err(e) => error.set(Some(e)),
                }
            });
        }
    };
    // "Confirm" connections ask first, as before any other change.
    let create = {
        let do_create = do_create.clone();
        move || {
            let (mut error, mut confirming) = (error, confirming);
            if name.peek().trim().is_empty() {
                error.set(Some("Give the key a name".into()));
            } else if nosql::needs_confirm(state, conn) {
                confirming.set(true);
            } else {
                do_create();
            }
        }
    };
    let (la, lb) = entry_labels(&kind.read());

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(None) }
        div {
            class: "modal nosql-form",
            role: "dialog",
            aria_label: "New key",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(None);
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "New key in db{db}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| on_close.call(None),
                    Icon { icon: LdX }
                }
            }
            label { class: "nosql-field",
                span { "Name" }
                input {
                    value: "{name}",
                    placeholder: "e.g. user:42:profile",
                    spellcheck: false,
                    autocomplete: "off",
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| name.set(e.value()),
                }
            }
            div { class: "seg-row",
                for (k, label) in KINDS {
                    button {
                        key: "{k}",
                        class: if *kind.read() == k { "seg active" } else { "seg" },
                        onclick: move |_| kind.set(k.to_string()),
                        "{label}"
                    }
                }
            }
            if let Some(la) = la {
                label { class: "nosql-field",
                    span { "{la}" }
                    input {
                        value: "{a}",
                        spellcheck: false,
                        oninput: move |e| a.set(e.value()),
                    }
                }
            }
            if let Some(lb) = lb {
                label { class: "nosql-field",
                    span { "{lb}" }
                    textarea {
                        rows: if *kind.read() == "string" { "6" } else { "2" },
                        value: "{b}",
                        spellcheck: false,
                        oninput: move |e| b.set(e.value()),
                    }
                }
            }
            label { class: "nosql-field",
                span { "Expire after (seconds, optional)" }
                input {
                    value: "{ttl}",
                    inputmode: "numeric",
                    oninput: move |e| ttl.set(e.value()),
                }
            }
            if let Some(e) = error() {
                div { class: "alert err",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            div { class: "actions",
                button { class: "btn", onclick: move |_| on_close.call(None), "Cancel" }
                button {
                    class: "btn btn-primary",
                    disabled: busy(),
                    onclick: move |_| {
                        create();
                    },
                    Icon { icon: LdPlus }
                    "Create"
                }
            }
        }
        if confirming() {
            ConfirmDialog {
                title: "Create this key?",
                detail: format!("create {} {}", kind.read(), name.read().trim()),
                action: "Create".to_string(),
                danger: false,
                on_confirm: {
                    let do_create = do_create.clone();
                    move |_| {
                        confirming.set(false);
                        do_create();
                    }
                },
                on_cancel: move |_| confirming.set(false),
            }
        }
    }
}

/// A change to a key, run after confirming where the connection asks for that.
#[derive(Clone, PartialEq, Debug)]
enum Op {
    SetString(String),
    /// Entry being changed (field/member/index; None: new), then the two fields.
    /// For lists the first field is the value loaded for that index (see `Redis::put`).
    Put(Option<String>, String, String),
    /// The entry, and for lists the value loaded for that index.
    Remove(String, String),
    Ttl(Option<u64>),
    Rename(String),
    Delete,
}

/// The command an [`Op`] amounts to, for the log and the confirm dialog.
fn describe(key: &str, kind: &str, op: &Op) -> String {
    let cut = |s: &str| if s.chars().count() > 200 { format!("{}…", s.chars().take(200).collect::<String>()) } else { s.to_string() };
    match op {
        Op::SetString(v) => format!("SET {key} {} KEEPTTL", cut(v)),
        Op::Put(old, a, b) => match kind {
            "hash" => format!("HSET {key} {a} {}", cut(b)),
            "list" => match old {
                Some(i) => format!("LSET {key} {i} {}", cut(b)),
                None => format!("RPUSH {key} {}", cut(b)),
            },
            "set" => format!("SADD {key} {a}"),
            "zset" => format!("ZADD {key} {b} {a}"),
            _ => format!("XADD {key} * {b}"),
        },
        Op::Remove(e, _) => match kind {
            "hash" => format!("HDEL {key} {e}"),
            "set" => format!("SREM {key} {e}"),
            "zset" => format!("ZREM {key} {e}"),
            "stream" => format!("XDEL {key} {e}"),
            _ => format!("remove index {e} from list {key}"),
        },
        Op::Ttl(Some(s)) => format!("EXPIRE {key} {s}"),
        Op::Ttl(None) => format!("PERSIST {key}"),
        Op::Rename(to) => format!("RENAMENX {key} {to}"),
        Op::Delete => format!("DEL {key}"),
    }
}

async fn apply(r: &Redis, db: i64, key: &str, kind: &str, op: &Op) -> Result<(), String> {
    match op {
        Op::SetString(v) => r.set_string(db, key, v).await,
        Op::Put(old, a, b) => r.put(db, key, kind, old.as_deref(), a, b).await,
        Op::Remove(e, expected) => r.remove(db, key, kind, e, expected).await,
        Op::Ttl(s) => r.set_ttl(db, key, *s).await,
        Op::Rename(to) => r.rename(db, key, to).await,
        Op::Delete => r.delete(db, &[key.to_string()]).await.map(drop),
    }
}

/// A page of entries as grid rows.
fn page_output(p: &Page) -> QueryOutput {
    QueryOutput {
        types: vec![String::new(); p.columns.len()],
        columns: p.columns.clone(),
        rows: p.rows.iter().map(|r| r.iter().map(|c| Some(c.clone())).collect()).collect(),
        ..Default::default()
    }
}

/// The entry being added or edited below the grid.
#[derive(Clone, PartialEq, Debug, Default)]
struct Entry {
    old: Option<String>,
    a: String,
    b: String,
}

/// A key's tab: its value (a text editor for strings, a grid for the rest), TTL, rename
/// and delete.
#[component]
pub fn RedisKeyView(id: u64, conn: u64, db: String, name: String, visible: bool) -> Element {
    let mut state = use_context::<AppState>();
    let number = db_number(&db);
    let key = use_signal(|| name.clone());
    let mut info = use_signal(|| None::<Result<KeyInfo, String>>);
    let mut page = use_signal(Page::default);
    // Bumped when the rows change, to remount the grid.
    let mut generation = use_signal(|| 0u32);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    // The string being edited; None while unchanged.
    let mut draft = use_signal(|| None::<String>);
    let mut picked = use_signal(|| None::<usize>);
    let mut entry = use_signal(|| None::<Entry>);
    let mut pending = use_signal(|| None::<Op>);
    let mut renaming = use_signal(|| None::<String>);
    let mut ttl_edit = use_signal(|| None::<String>);

    let reload = move || {
        spawn(async move {
            let Some(r) = client(state, conn) else { return };
            let name = key.peek().clone();
            busy.set(true);
            let result = match r.key_info(number, &name).await {
                Ok(k) if k.kind == "none" => Err("This key doesn't exist (any more).".to_string()),
                Ok(k) => r.page(number, &name, &k.kind, None).await.map(|p| (k, p)),
                Err(e) => Err(e),
            };
            match result {
                Ok((k, p)) => {
                    page.set(p);
                    info.set(Some(Ok(k)));
                }
                Err(e) => info.set(Some(Err(e))),
            }
            draft.set(None);
            state.set_dirty(id, false);
            picked.set(None);
            entry.set(None);
            generation += 1;
            busy.set(false);
        });
    };
    use_hook(move || {
        reload();
    });

    let load_more = move || {
        spawn(async move {
            let (Some(r), Some(Ok(k))) = (client(state, conn), info.peek().clone()) else { return };
            let Some(from) = page.peek().next.clone() else { return };
            busy.set(true);
            match r.page(number, &k.name, &k.kind, Some(&from)).await {
                Ok(more) => {
                    let mut p = page.write();
                    p.rows.extend(more.rows);
                    p.next = more.next;
                    p.total = more.total;
                }
                Err(e) => error.set(Some(e)),
            }
            generation += 1;
            busy.set(false);
        });
    };

    let run = {
        let db = db.clone();
        move |op: Op| {
            let db = db.clone();
            spawn(async move {
                let (Some(r), Some(Ok(k))) = (client(state, conn), info.peek().clone()) else { return };
                busy.set(true);
                error.set(None);
                let started = Instant::now();
                let result = apply(&r, number, &k.name, &k.kind, &op).await;
                nosql::log(state, conn, &db, "Redis", describe(&k.name, &k.kind, &op), started, None, result.clone().err());
                busy.set(false);
                match (result, op) {
                    (Err(e), _) => error.set(Some(e)),
                    (Ok(()), Op::Delete) => state.discard_tab(id),
                    (Ok(()), Op::Rename(to)) => {
                        // The tab follows the key.
                        if let Some(t) = state.tabs.write().iter_mut().find(|t| t.id == id) {
                            t.table.name = to.clone();
                            t.table.display = to.clone();
                        }
                        let mut key = key;
                        key.set(to);
                        renaming.set(None);
                        reload();
                    }
                    (Ok(()), _) => {
                        ttl_edit.set(None);
                        reload();
                    }
                }
            });
        }
    };
    // Changes go through here: "Confirm" connections ask first; deleting always asks.
    let request = {
        let run = run.clone();
        move |op: Op| {
            let mut pending = pending;
            if op == Op::Delete || nosql::needs_confirm(state, conn) {
                pending.set(Some(op));
            } else {
                run(op);
            }
        }
    };

    // Ctrl+S saves the string being edited.
    let mut seen = use_signal(|| *state.save_request.peek());
    {
        let request = request.clone();
        use_effect(move || {
            let n = (state.save_request)();
            if n != *seen.peek() {
                seen.set(n);
                if *state.active_tab.peek() == Some(id) {
                    if let Some(v) = draft.peek().clone() {
                        request(Op::SetString(v));
                    }
                }
            }
        });
    }

    let writable = !nosql::read_only(state, conn);
    let current = info.read().clone();
    let p = page.read().clone();
    // The grid's rows, converted once per page load.
    let page_out = use_memo(move || page_output(&page.read()));
    let kind = match &current {
        Some(Ok(k)) => k.kind.clone(),
        _ => String::new(),
    };

    rsx! {
        div { class: "table-view redis-key-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-table",
                    Icon { icon: LdKeyRound }
                }
                div { class: "table-title",
                    if let Some(to) = renaming() {
                        input {
                            class: "rename-input",
                            value: "{to}",
                            spellcheck: false,
                            onmounted: move |e| async move {
                                let _ = e.set_focus(true).await;
                            },
                            oninput: move |e| renaming.set(Some(e.value())),
                            onkeydown: {
                                let request = request.clone();
                                move |e: KeyboardEvent| match e.key() {
                                    Key::Enter => {
                                        let to = renaming.peek().clone().unwrap_or_default();
                                        if !to.trim().is_empty() && to != *key.peek() {
                                            request(Op::Rename(to));
                                        }
                                    }
                                    Key::Escape => renaming.set(None),
                                    _ => {}
                                }
                            },
                        }
                    } else {
                        h2 { title: "{key}", "{key}" }
                    }
                    if !kind.is_empty() {
                        TypeBadge { kind: kind.clone() }
                    }
                    span { class: "muted num",
                        match kind.as_str() {
                            "" => String::new(),
                            "string" => format!("{} bytes", p.total),
                            _ => format!("{} entries", p.total),
                        }
                        " · db{db}"
                    }
                }
                span { class: "spacer" }
                if busy() {
                    Icon { icon: LdLoaderCircle, class: "spin muted" }
                }
                if let Some(Ok(k)) = &current {
                    if let Some(secs) = ttl_edit() {
                        span { class: "ttl-edit",
                            input {
                                value: "{secs}",
                                inputmode: "numeric",
                                placeholder: "seconds",
                                onmounted: move |e| async move {
                                    let _ = e.set_focus(true).await;
                                },
                                oninput: move |e| ttl_edit.set(Some(e.value())),
                                onkeydown: {
                                    let request = request.clone();
                                    move |e: KeyboardEvent| match e.key() {
                                        Key::Enter => {
                                            match ttl_edit
                                                .peek()
                                                .as_deref()
                                                .map(str::trim)
                                                .unwrap_or("")
                                                .parse::<u64>()
                                            {
                                                Ok(s) if s > 0 => request(Op::Ttl(Some(s))),
                                                _ => error.set(Some("TTL must be a whole number of seconds".into())),
                                            }
                                        }
                                        Key::Escape => ttl_edit.set(None),
                                        _ => {}
                                    }
                                },
                            }
                            button {
                                class: "btn",
                                title: "Remove the expiry",
                                onclick: {
                                    let request = request.clone();
                                    move |_| request(Op::Ttl(None))
                                },
                                "No expiry"
                            }
                            button {
                                class: "icon-btn",
                                title: "Cancel",
                                onclick: move |_| ttl_edit.set(None),
                                Icon { icon: LdX }
                            }
                        }
                    } else {
                        button {
                            class: "btn",
                            disabled: !writable,
                            title: "Change the expiry",
                            onclick: {
                                let secs = if k.ttl_ms > 0 {
                                    (k.ttl_ms / 1000).to_string()
                                } else {
                                    String::new()
                                };
                                move |_| ttl_edit.set(Some(secs.clone()))
                            },
                            Icon { icon: LdClock }
                            match rediskv::ttl_label(k.ttl_ms) {
                                Some(t) => format!("TTL {t}"),
                                None => "No expiry".to_string(),
                            }
                        }
                    }
                    if writable {
                        button {
                            class: "icon-btn",
                            title: "Rename",
                            onclick: move |_| renaming.set(Some(key.peek().clone())),
                            Icon { icon: LdPencil }
                        }
                        button {
                            class: "icon-btn danger",
                            title: "Delete key",
                            onclick: {
                                let request = request.clone();
                                move |_| request(Op::Delete)
                            },
                            Icon { icon: LdTrash2 }
                        }
                    }
                }
                button {
                    class: "icon-btn",
                    title: "Reload",
                    onclick: move |_| reload(),
                    Icon { icon: LdRefreshCw }
                }
            }
            if let Some(e) = error() {
                div { class: "alert err key-error",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                    span { class: "spacer" }
                    button { class: "icon-btn", onclick: move |_| error.set(None),
                        Icon { icon: LdX }
                    }
                }
            }
            match current {
                None => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Reading the key…"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdCircleAlert }
                        "{e}"
                    }
                },
                Some(Ok(k)) if k.kind == "string" => {
                    let original = p
                        .rows
                        .first()
                        .and_then(|r| r.first())
                        .cloned()
                        .unwrap_or_default();
                    let partial = p.partial;
                    let shown = draft().unwrap_or_else(|| original.clone());
                    rsx! {
                        div { class: "string-editor",
                            if partial {
                                div { class: "alert",
                                    Icon { icon: LdCircleAlert }
                                    span {
                                        if p.total > 1_048_576 {
                                            "Showing the first megabyte of {p.total} bytes; edit larger values in the console."
                                        } else {
                                            "This value isn't plain text (binary bytes are shown as �), so it can't be edited here; use the console."
                                        }
                                    }
                                }
                            }
                            textarea {
                                class: "string-value",
                                value: "{shown}",
                                readonly: partial || !writable,
                                spellcheck: false,
                                oninput: move |e| {
                                    draft.set(Some(e.value()));
                                    state.set_dirty(id, true);
                                },
                            }
                            div { class: "actions",
                                if crate::json::looks_like_json(&shown) {
                                    button {
                                        class: "btn",
                                        title: "Pretty-print the JSON",
                                        onclick: {
                                            let shown = shown.clone();
                                            move |_| {
                                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&shown) {
                                                    draft.set(serde_json::to_string_pretty(&v).ok());
                                                    state.set_dirty(id, true);
                                                }
                                            }
                                        },
                                        "Format JSON"
                                    }
                                }
                                span { class: "spacer" }
                                if draft().is_some() {
                                    button { class: "btn", onclick: move |_| reload(), "Discard" }
                                }
                                if writable && !partial {
                                    button {
                                        class: "btn btn-primary",
                                        disabled: draft().is_none() || busy(),
                                        title: "Save (Ctrl+S)",
                                        onclick: {
                                            let request = request.clone();
                                            move |_| {
                                                if let Some(v) = draft.peek().clone() {
                                                    request(Op::SetString(v));
                                                }
                                            }
                                        },
                                        Icon { icon: LdSave }
                                        "Save"
                                    }
                                }
                            }
                        }
                    }
                }
                Some(Ok(k)) => {
                    let out = page_out();
                    let shown = p.rows.len();
                    let (la, lb) = entry_labels(&k.kind);
                    let kind = k.kind.clone();
                    let editable_kind = writable && kind != "stream";
                    rsx! {
                        div { class: "key-toolbar",
                            span { class: "muted num", "{shown} of {p.total} shown" }
                            if p.next.is_some() {
                                button { class: "btn", disabled: busy(), onclick: move |_| load_more(), "Load more" }
                            }
                            span { class: "spacer" }
                            if writable {
                                button {
                                    class: "btn",
                                    onclick: move |_| {
                                        picked.set(None);
                                        entry.set(Some(Entry::default()));
                                    },
                                    Icon { icon: LdPlus }
                                    "Add entry"
                                }
                            }
                        }
                        div { class: "key-grid",
                            ResultGrid {
                                key: "{generation}",
                                out,
                                summary: String::new(),
                                conn,
                                database: db.clone(),
                                on_row: move |r: usize| {
                                    picked.set(Some(r));
                                    let row = page.peek().rows.get(r).cloned().unwrap_or_default();
                                    let kind = info
                                        .peek()
                                        .as_ref()
                                        .and_then(|i| i.as_ref().ok())
                                        .map(|k| k.kind.clone())
                                        .unwrap_or_default();
                                    let first = row.first().cloned().unwrap_or_default();
                                    let second = row.get(1).cloned().unwrap_or_default();
                                    entry
                                        .set(
                                            Some(
                                                match kind.as_str() {
                                                    // A list's loaded value goes in `a` (not shown) so
                                                    // the write can check the slot still holds it.
                                                    "list" => {
                                                        Entry {
                                                            old: Some(first),
                                                            a: second.clone(),
                                                            b: second,
                                                        }
                                                    }
                                                    "stream" => {
                                                        Entry {
                                                            old: Some(first),
                                                            a: String::new(),
                                                            b: second,
                                                        }
                                                    }
                                                    _ => {
                                                        Entry {
                                                            old: Some(first.clone()),
                                                            a: first,
                                                            b: second,
                                                        }
                                                    }
                                                },
                                            ),
                                        );
                                },
                                current: picked(),
                            }
                        }
                        if let Some(e) = entry() {
                            div { class: "entry-editor",
                                span { class: "section-label",
                                    if e.old.is_some() {
                                        "Entry"
                                    } else {
                                        "New entry"
                                    }
                                }
                                if let (Some(old), "list") = (&e.old, kind.as_str()) {
                                    span { class: "muted num", "index {old}" }
                                }
                                if kind == "stream" {
                                    if let Some(old) = &e.old {
                                        span { class: "muted num", "id {old}" }
                                    }
                                }
                                if let Some(la) = la {
                                    label { class: "nosql-field",
                                        span { "{la}" }
                                        input {
                                            value: "{e.a}",
                                            readonly: !editable_kind,
                                            spellcheck: false,
                                            oninput: move |ev| {
                                                if let Some(x) = entry.write().as_mut() {
                                                    x.a = ev.value();
                                                }
                                            },
                                        }
                                    }
                                }
                                if let Some(lb) = lb {
                                    label { class: "nosql-field grow",
                                        span { "{lb}" }
                                        textarea {
                                            rows: "3",
                                            value: "{e.b}",
                                            readonly: !writable || (kind == "stream" && e.old.is_some()),
                                            spellcheck: false,
                                            oninput: move |ev| {
                                                if let Some(x) = entry.write().as_mut() {
                                                    x.b = ev.value();
                                                }
                                            },
                                        }
                                    }
                                }
                                div { class: "actions",
                                    if writable && e.old.is_some() {
                                        button {
                                            class: "btn btn-danger",
                                            onclick: {
                                                let request = request.clone();
                                                let old = e.old.clone().unwrap_or_default();
                                                let loaded = e.a.clone();
                                                move |_| request(Op::Remove(old.clone(), loaded.clone()))
                                            },
                                            Icon { icon: LdTrash2 }
                                            "Remove"
                                        }
                                    }
                                    span { class: "spacer" }
                                    button {
                                        class: "btn",
                                        onclick: move |_| {
                                            entry.set(None);
                                            picked.set(None);
                                        },
                                        "Close"
                                    }
                                    if writable && !(kind == "stream" && e.old.is_some()) {
                                        button {
                                            class: "btn btn-primary",
                                            disabled: busy(),
                                            onclick: {
                                                let request = request.clone();
                                                move |_| {
                                                    if let Some(x) = entry.peek().clone() {
                                                        request(Op::Put(x.old, x.a, x.b));
                                                    }
                                                }
                                            },
                                            Icon { icon: LdSave }
                                            if e.old.is_some() {
                                                "Save"
                                            } else {
                                                "Add"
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
        if let Some(op) = pending() {
            {
                let kind = info
                    .peek()
                    .as_ref()
                    .and_then(|i| i.as_ref().ok())
                    .map(|k| k.kind.clone())
                    .unwrap_or_default();
                let detail = describe(&key.peek(), &kind, &op);
                let danger = op == Op::Delete;
                let run = run.clone();
                rsx! {
                    ConfirmDialog {
                        title: if danger { "Delete this key?".to_string() } else { "Run this change?".to_string() },
                        detail,
                        action: if danger { "Delete".to_string() } else { "Run".to_string() },
                        danger,
                        on_confirm: move |_| {
                            pending.set(None);
                            run(op.clone());
                        },
                        on_cancel: move |_| pending.set(None),
                    }
                }
            }
        }
    }
}

/// Redis commands on one database, printed the way redis-cli prints replies.
#[component]
pub fn RedisConsole(conn: u64, db: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let number = db_number(&db);
    // (command, reply or error), oldest first.
    let mut lines = use_signal(Vec::<(String, Result<String, String>)>::new);
    let mut input = use_signal(String::new);
    let history = use_signal(Vec::<String>::new);
    // Position while stepping through the history with ↑/↓.
    let mut position = use_signal(|| None::<usize>);
    let mut pending = use_signal(|| None::<Vec<String>>);
    let mut busy = use_signal(|| false);

    let exec = {
        let db = db.clone();
        move |args: Vec<String>| {
            let db = db.clone();
            spawn(async move {
                let Some(r) = client(state, conn) else { return };
                let line = args.join(" ");
                busy.set(true);
                let started = Instant::now();
                let result = r.cmd(number, &args).await.map(|v| rediskv::render(&v));
                nosql::log(state, conn, &db, "Redis console", line.clone(), started, None, result.clone().err());
                busy.set(false);
                lines.write().push((line, result));
            });
        }
    };
    let submit = {
        let exec = exec.clone();
        move || {
            let (mut input, mut history, mut position, mut lines, mut pending) = (input, history, position, lines, pending);
            let text = input.peek().trim().to_string();
            if text.is_empty() {
                return;
            }
            history.write().retain(|h| h != &text);
            history.write().push(text.clone());
            position.set(None);
            input.set(String::new());
            match rediskv::split_args(&text) {
                Err(e) => lines.write().push((text, Err(e))),
                Ok(args) if args.is_empty() => {}
                Ok(args) => {
                    let upper = args[0].to_ascii_uppercase();
                    if upper == "CLEAR" {
                        lines.write().clear();
                    } else if nosql::needs_confirm(state, conn) && rediskv::is_write(&upper, args.get(1).map(String::as_str)) {
                        pending.set(Some(args));
                    } else {
                        exec(args);
                    }
                }
            }
        }
    };
    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();

    rsx! {
        div { class: "table-view redis-console", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdSquareTerminal }
                }
                div { class: "table-title",
                    h2 { "Redis console" }
                    span { class: "muted", "{conn_name} / db{db}" }
                }
                span { class: "spacer" }
                if busy() {
                    Icon { icon: LdLoaderCircle, class: "spin muted" }
                }
                button { class: "btn", onclick: move |_| lines.write().clear(), "Clear" }
            }
            // Newest at the bottom: column-reverse keeps it scrolled there.
            div { class: "console-out",
                div { class: "console-lines",
                    if lines.read().is_empty() {
                        p { class: "muted console-hint",
                            "Type a command and press Enter, e.g. "
                            code { "INFO memory" }
                            ", "
                            code { "HGETALL user:1" }
                            " or "
                            code { "SCAN 0 MATCH user:* COUNT 100" }
                            ". ↑ and ↓ step through earlier commands; "
                            code { "clear" }
                            " empties this view. Commands run on db{db} (pick another database in the sidebar)."
                        }
                    }
                    for (i, (cmd, reply)) in lines.read().iter().cloned().enumerate() {
                        div { key: "{i}", class: "console-entry",
                            div { class: "console-cmd", "{cmd}" }
                            match reply {
                                Ok(text) => rsx! {
                                    pre { class: "console-reply", "{text}" }
                                },
                                Err(e) => rsx! {
                                    pre { class: "console-reply err", "(error) {e}" }
                                },
                            }
                        }
                    }
                }
            }
            div { class: "console-input",
                span { class: "console-prompt", {format!("db{db}>")} }
                input {
                    value: "{input}",
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    placeholder: "Command",
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| input.set(e.value()),
                    onkeydown: {
                        let submit = submit.clone();
                        move |e: KeyboardEvent| match e.key() {
                            Key::Enter => submit(),
                            Key::ArrowUp | Key::ArrowDown => {
                                e.prevent_default();
                                let h = history.peek().clone();
                                if h.is_empty() {
                                    return;
                                }
                                let next = match (e.key(), *position.peek()) {
                                    (Key::ArrowUp, None) => Some(h.len() - 1),
                                    (Key::ArrowUp, Some(p)) => Some(p.saturating_sub(1)),
                                    (_, Some(p)) if p + 1 < h.len() => Some(p + 1),
                                    _ => None,
                                };
                                position.set(next);
                                input.set(next.map(|p| h[p].clone()).unwrap_or_default());
                            }
                            _ => {}
                        }
                    },
                }
            }
        }
        if let Some(args) = pending() {
            ConfirmDialog {
                title: "Run this command?".to_string(),
                detail: args.join(" "),
                action: "Run".to_string(),
                danger: false,
                on_confirm: {
                    let exec = exec.clone();
                    move |_| {
                        pending.set(None);
                        exec(args.clone());
                    }
                },
                on_cancel: move |_| pending.set(None),
            }
        }
    }
}
