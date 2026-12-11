//! Quick pickers in the style of the command palette: Ctrl+P jumps to a table (or view,
//! routine, collection, key) of the current database, Ctrl+F to a column of the grid on
//! screen. Type to filter, Up/Down to move, Enter to open, Escape to close.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdLoaderCircle, LdSearch},
    Icon,
};

use crate::{
    app::AppState,
    db::{DbObject, Engine, ObjectKind},
    store::Tool,
};

/// One row of a picker.
#[derive(Clone, PartialEq)]
pub struct PickItem {
    pub label: String,
    /// Muted text on the right: the kind, a type, a detail.
    pub hint: String,
    /// Shown dimmed and not pickable, with this reason as the hint.
    pub unavailable: Option<String>,
}

impl PickItem {
    /// Every word of the query appears in the label or hint.
    fn matches(&self, words: &[String]) -> bool {
        let text = format!("{} {}", self.label, self.hint).to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    }
}

/// The picker itself. `on_pick` gets the index into `items`; `on_query` (optional) hears
/// every change of the typed text, for lists searched on the server.
#[component]
pub fn Picker(
    title: String,
    placeholder: String,
    items: Vec<PickItem>,
    /// Extra class on the dialog (the shortcut script tells the pickers apart by it).
    #[props(default)] class: String,
    #[props(default)] loading: bool,
    #[props(default)] error: Option<String>,
    #[props(default)] on_query: Option<EventHandler<String>>,
    on_pick: EventHandler<usize>,
    on_close: EventHandler<()>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut picked = use_signal(|| 0usize);
    let words: Vec<String> = query.read().to_lowercase().split_whitespace().map(String::from).collect();
    // Indices into `items` of the matching rows, in order.
    let shown: Vec<usize> = (0..items.len()).filter(|&i| items[i].matches(&words)).collect();
    let current = picked().min(shown.len().saturating_sub(1));

    let choose = {
        let items = items.clone();
        move |i: usize| {
            if items.get(i).is_some_and(|it| it.unavailable.is_none()) {
                on_close.call(());
                on_pick.call(i);
            }
        }
    };
    let count = shown.len();
    let mut step = move |by: isize| {
        if count == 0 {
            return;
        }
        let next = (current as isize + by).rem_euclid(count as isize) as usize;
        picked.set(next);
        let _ = document::eval(&format!("document.getElementById('finder-item-{next}')?.scrollIntoView({{block: 'nearest'}})"));
    };
    let enter = shown.get(current).copied();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div { class: "palette finder {class}", role: "dialog", aria_label: "{title}",
            label { class: "palette-input",
                Icon { icon: LdSearch }
                input {
                    r#type: "text",
                    placeholder: "{placeholder}",
                    value: "{query}",
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    role: "combobox",
                    aria_controls: "finder-list",
                    aria_activedescendant: "finder-item-{current}",
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| {
                        query.set(e.value());
                        picked.set(0);
                        if let Some(h) = on_query {
                            h.call(e.value());
                        }
                    },
                    onkeydown: {
                        let choose = choose.clone();
                        move |e: KeyboardEvent| match e.key() {
                            Key::ArrowDown => {
                                e.prevent_default();
                                step(1);
                            }
                            Key::ArrowUp => {
                                e.prevent_default();
                                step(-1);
                            }
                            Key::PageDown => {
                                e.prevent_default();
                                step(10);
                            }
                            Key::PageUp => {
                                e.prevent_default();
                                step(-10);
                            }
                            Key::Enter => {
                                e.prevent_default();
                                if let Some(i) = enter {
                                    choose(i);
                                }
                            }
                            Key::Escape => {
                                e.prevent_default();
                                on_close.call(());
                            }
                            _ => {}
                        }
                    },
                }
                if loading {
                    Icon { class: "spin", icon: LdLoaderCircle }
                }
            }
            div { class: "palette-title", "{title}" }
            div { class: "palette-list", id: "finder-list", role: "listbox",
                if let Some(e) = error {
                    p { class: "empty", "{e}" }
                } else if shown.is_empty() && !loading {
                    p { class: "empty", "Nothing matches" }
                }
                for (n, i) in shown.into_iter().enumerate() {
                    {
                        let item = &items[i];
                        let choose = choose.clone();
                        rsx! {
                            div {
                                key: "{i}",
                                id: "finder-item-{n}",
                                role: "option",
                                aria_selected: n == current,
                                aria_disabled: item.unavailable.is_some(),
                                class: if n == current { "palette-item on" } else { "palette-item" },
                                class: if item.unavailable.is_some() { "disabled" },
                                onmousemove: move |_| {
                                    if picked() != n {
                                        picked.set(n);
                                    }
                                },
                                // Keep focus in the input.
                                onmousedown: move |e| e.prevent_default(),
                                onclick: move |_| choose(i),
                                span { class: "palette-label", "{item.label}" }
                                span { class: "palette-hint", {item.unavailable.clone().unwrap_or_else(|| item.hint.clone())} }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// What a Ctrl+P entry opens.
#[derive(Clone, PartialEq)]
enum Target {
    /// A table or view (tab), or a routine/trigger/event (its definition in a query tab).
    Sql(DbObject),
    Collection(String),
    Key(String),
}

impl Target {
    fn name(&self) -> &str {
        match self {
            Target::Sql(o) => &o.name,
            Target::Collection(n) | Target::Key(n) => n,
        }
    }
}

fn singular(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "table",
        ObjectKind::View => "view",
        ObjectKind::Procedure => "procedure",
        ObjectKind::Function => "function",
        ObjectKind::Trigger => "trigger",
        ObjectKind::Event => "event",
    }
}

/// Redis glob with the typed text taken literally: `*text*`.
fn redis_pattern(text: &str) -> String {
    let mut out = String::from("*");
    for c in text.trim().chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('*');
    out
}

/// Ctrl+P: the objects of the current database (the active tab's, else the sidebar's).
#[component]
pub fn TableFinder() -> Element {
    let state = use_context::<AppState>();
    let mut open = state.table_finder;
    // Fixed when it opens, so opening a tab from it doesn't change what it lists.
    let target = use_hook(|| state.current_db());
    let engine = target.as_ref().and_then(|(c, _)| state.sessions.peek().get(c).map(|s| s.config.engine));
    // Redis is searched on the server (SCAN MATCH), as the keyspace can be huge.
    let mut typed = use_signal(String::new);
    let found = use_resource({
        let target = target.clone();
        move || {
            let target = target.clone();
            let text = if engine == Some(Engine::Redis) { typed() } else { String::new() };
            async move {
                let Some((conn, db)) = target else { return Err("Pick a database first".to_string()) };
                let session = state.sessions.peek().get(&conn).cloned();
                let Some(session) = session else { return Err("Not connected".to_string()) };
                if let Some(pool) = session.sql() {
                    let mut list = pool.objects(&db).await?;
                    list.sort_by_key(|o| ObjectKind::ALL.iter().position(|k| *k == o.kind));
                    return Ok(list.into_iter().map(Target::Sql).collect::<Vec<_>>());
                }
                if let Some(m) = session.mongo() {
                    return Ok(m.collections(&db).await?.into_iter().map(|c| Target::Collection(c.name)).collect());
                }
                if let Some(r) = session.redis() {
                    // Debounce: a newer keystroke restarts this future, dropping the old one.
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                    let number: i64 = db.parse().unwrap_or(0);
                    let pattern = redis_pattern(&text);
                    let (mut cursor, mut keys) = (String::from("0"), Vec::new());
                    for _ in 0..20 {
                        let (next, batch) = r.scan(number, &pattern, &cursor).await?;
                        keys.extend(batch.into_iter().filter(|k| !k.binary).map(|k| Target::Key(k.name)));
                        cursor = next;
                        if cursor == "0" || keys.len() >= 500 {
                            break;
                        }
                    }
                    return Ok(keys);
                }
                Ok(Vec::new())
            }
        }
    });

    let mut targets: Vec<Target> = match &*found.read() {
        Some(Ok(list)) => list.clone(),
        _ => Vec::new(),
    };
    // Pinned objects first, then the recently opened ones (newest first), then the rest.
    let rank: Vec<(usize, &'static str)> = {
        let data = state.data.read();
        let here = |c: u64, d: &str| target.as_ref().is_some_and(|(tc, td)| *tc == c && td == d);
        let pins: Vec<&str> = data.pins.iter().filter(|p| here(p.conn, &p.database)).map(|p| p.name.as_str()).collect();
        let recent: Vec<&str> =
            data.recent.iter().filter(|r| here(r.conn, &r.table.database)).map(|r| r.table.display.as_str()).collect();
        targets
            .iter()
            .map(|t| {
                let name = t.name();
                if let Some(i) = pins.iter().position(|p| *p == name) {
                    (i, "pinned")
                } else if let Some(i) = recent.iter().position(|r| *r == name) {
                    (pins.len() + i, "recent")
                } else {
                    (usize::MAX, "")
                }
            })
            .collect()
    };
    let mut order: Vec<usize> = (0..targets.len()).collect();
    order.sort_by_key(|&i| rank[i].0);
    let marks: Vec<&str> = order.iter().map(|&i| rank[i].1).collect();
    targets = order.into_iter().map(|i| targets[i].clone()).collect();
    let items: Vec<PickItem> = targets
        .iter()
        .zip(marks)
        .map(|(t, mark)| {
            let hint = match t {
                Target::Sql(o) if o.detail.is_empty() => singular(o.kind).to_string(),
                Target::Sql(o) => format!("{} · {}", singular(o.kind), o.detail),
                Target::Collection(_) => "collection".into(),
                Target::Key(_) => "key".into(),
            };
            let hint = if mark.is_empty() { hint } else { format!("{mark} · {hint}") };
            PickItem { label: t.name().to_string(), hint, unavailable: None }
        })
        .collect();
    let error = match &*found.read() {
        Some(Err(e)) => Some(e.clone()),
        _ => None,
    };
    let loading = found.read().is_none() || (engine == Some(Engine::Redis) && found.pending());
    let title = match &target {
        Some((_, db)) if engine == Some(Engine::Redis) => format!("Keys in db{db}"),
        Some((_, db)) => format!("Go to object in {db}"),
        None => "Go to object".to_string(),
    };

    rsx! {
        Picker {
            title,
            class: "finder-tables",
            placeholder: if engine == Some(Engine::Redis) { "Search keys…" } else { "Search tables, views, routines…" },
            items,
            loading,
            error,
            on_query: move |text: String| typed.set(text),
            on_pick: move |i: usize| {
                let Some((conn, db)) = target.clone() else { return };
                match targets.get(i).cloned() {
                    Some(Target::Sql(o)) if matches!(o.kind, ObjectKind::Table | ObjectKind::View) => {
                        state.open_tab(conn, o.table_ref(&db), false);
                    }
                    Some(Target::Sql(o)) => {
                        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
                        // The picker is gone by the time this finishes.
                        dioxus::dioxus_core::spawn_forever(async move {
                            let sql = match pool.definition(&db, &o).await {
                                Ok(sql) => sql,
                                Err(e) => format!("-- Could not load the definition of {}: {e}", o.name),
                            };
                            state.open_definition(conn, db, o.name.clone(), sql);
                        });
                    }
                    Some(Target::Collection(name)) => state.open_object(conn, db, name, Tool::MongoCollection),
                    Some(Target::Key(name)) => state.open_object(conn, db, name, Tool::RedisKey),
                    None => {}
                }
            },
            on_close: move |_| open.set(false),
        }
    }
}

/// Ctrl+F: the columns of the grid on screen, as its columns panel listed them.
#[derive(Clone, PartialEq, Debug, serde::Deserialize)]
pub struct ColumnFinder {
    /// The columns panel to send the pick back to (`ColumnsPanel`'s `data-panel`).
    pub panel: u64,
    /// Name, type, hidden.
    pub columns: Vec<(String, String, bool)>,
}

#[component]
pub fn ColumnFinderDialog(finder: ColumnFinder) -> Element {
    let state = use_context::<AppState>();
    let mut open = state.column_finder;
    let items: Vec<PickItem> = finder
        .columns
        .iter()
        .map(|(name, ty, hidden)| PickItem {
            label: name.clone(),
            hint: if *hidden { format!("{ty} · hidden") } else { ty.clone() },
            unavailable: None,
        })
        .collect();
    let count = items.len();
    rsx! {
        Picker {
            title: "Go to column · {count}",
            class: "finder-columns",
            placeholder: "Search columns…",
            items,
            on_pick: move |i: usize| {
                if let Some((name, _, _)) = finder.columns.get(i) {
                    let mut request = state.column_request;
                    request.set(Some((finder.panel, name.clone())));
                }
            },
            on_close: move |_| open.set(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_patterns_take_the_text_literally() {
        assert_eq!(redis_pattern(""), "**");
        assert_eq!(redis_pattern(" user:1 "), "*user:1*");
        assert_eq!(redis_pattern("a*b?[c]"), "*a\\*b\\?\\[c\\]*");
    }

    #[test]
    fn reads_what_the_shortcut_script_sends() {
        // The JSON after "find-column:" (app.rs SHORTCUTS).
        let f: ColumnFinder = serde_json::from_str(r#"{"panel":2,"columns":[["id","integer",false],["name","text",true]]}"#).unwrap();
        assert_eq!(f.panel, 2);
        assert_eq!(f.columns[1], ("name".into(), "text".into(), true));
        assert!(serde_json::from_str::<ColumnFinder>("").is_err(), "an empty payload closes the picker instead");
    }

    #[test]
    fn every_word_must_match() {
        let item = PickItem { label: "order_items".into(), hint: "table · 20 rows".into(), unavailable: None };
        assert!(item.matches(&["order".into(), "table".into()]));
        assert!(!item.matches(&["order".into(), "view".into()]));
    }
}
