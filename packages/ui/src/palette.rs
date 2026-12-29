//! Command palette (Ctrl+Shift+P or F1; the ⌘ button on phones): type to filter, arrows to
//! pick, Enter to run. Lists app commands, then the open tabs to switch to and the saved
//! connections to connect to.

use dioxus::prelude::*;
use dioxus_free_icons::{icons::ld_icons::LdSearch, Icon};

use crate::{app::AppState, db::Engine, store::Tool};

/// What a palette entry does.
#[derive(Clone, Copy, PartialEq)]
enum Action {
    NewConnection,
    NewQuery,
    ReopenTab,
    CloseTab,
    CloseAllTabs,
    Shortcuts,
    NextTab,
    PreviousTab,
    Save,
    SearchTables,
    NewNotebook,
    OpenNotebook(u64),
    Scratch,
    ToggleSplit,
    ToggleSidebar,
    ToggleColumns,
    Preferences,
    ImportConnections,
    ExportConfig,
    QueryLog,
    History,
    OpenTool(Tool),
    GoToTab(u64),
    Connect(u64),
}

#[derive(Clone, PartialEq)]
struct Command {
    label: String,
    /// Right-hand text: a shortcut, or where the entry points to.
    hint: String,
    /// Why it can't run right now; shown instead of the hint, and Enter does nothing.
    unavailable: Option<&'static str>,
    action: Action,
}

impl Command {
    fn new(label: &str, hint: &str, action: Action) -> Self {
        Self { label: label.into(), hint: hint.into(), unavailable: None, action }
    }

    fn unless(mut self, blocked: bool, why: &'static str) -> Self {
        if blocked {
            self.unavailable = Some(why);
        }
        self
    }

    /// Every word of the query appears somewhere in the label or hint.
    fn matches(&self, words: &[String]) -> bool {
        let text = format!("{} {}", self.label, self.hint).to_lowercase();
        words.iter().all(|w| text.contains(w.as_str()))
    }
}

/// All entries for the current state, in display order.
fn commands(state: AppState) -> Vec<Command> {
    let sessions = state.sessions.read();
    let tabs = state.tabs.read();
    let active = *state.active_tab.read();
    let form_open = *state.form_open.read();
    let query_db = state.selected_db.read().clone().filter(|(conn, _)| sessions.contains_key(conn));
    let tab_open = active.is_some() && !form_open;
    // Engine of the selected database's connection.
    let engine = query_db.as_ref().and_then(|(conn, _)| sessions.get(conn)).map(|s| s.config.engine);
    let not_sql = engine.is_some_and(|e| !e.is_sql());
    let db_hint = query_db.as_ref().map_or("", |(_, db)| db.as_str());
    // The tab Ctrl+Shift+T would reopen.
    let reopen_hint = state.data.read().closed_tabs.first().map_or(String::new(), |t| format!("Ctrl+Shift+T · {}", t.table.display));

    // Where Ctrl+T would open a query.
    let new_query_hint = state.current_db().map_or(String::new(), |(_, db)| format!("Ctrl+T · {db}"));

    let mut list = vec![
        Command::new("New connection", "", Action::NewConnection),
        Command::new("New query", &new_query_hint, Action::NewQuery).unless(new_query_hint.is_empty(), "Pick a database first"),
        Command::new("Redis console", db_hint, Action::OpenTool(Tool::RedisConsole))
            .unless(engine != Some(Engine::Redis), "Pick a Redis database first"),
        Command::new("MongoDB query", db_hint, Action::OpenTool(Tool::MongoQuery))
            .unless(engine != Some(Engine::Mongo), "Pick a MongoDB database first"),
        Command::new("Reopen closed tab", &reopen_hint, Action::ReopenTab).unless(reopen_hint.is_empty(), "No closed tabs"),
        Command::new("Close tab", "Ctrl+W", Action::CloseTab).unless(!tab_open, "No tab open"),
        Command::new("Close all tabs", "Ctrl+Shift+W", Action::CloseAllTabs).unless(tabs.is_empty(), "No tab open"),
        Command::new("Next tab", "Ctrl+Tab", Action::NextTab).unless(tabs.len() < 2, "Fewer than two tabs"),
        Command::new("Previous tab", "Ctrl+Shift+Tab", Action::PreviousTab).unless(tabs.len() < 2, "Fewer than two tabs"),
        Command::new("Save", "Ctrl+S", Action::Save).unless(!tab_open, "No tab open"),
        Command::new("Go to table…", "Ctrl+P", Action::SearchTables).unless(state.current_db().is_none(), "Pick a database first"),
        Command::new("Toggle split view", "Ctrl+\\", Action::ToggleSplit).unless(tabs.len() < 2, "Fewer than two tabs"),
        Command::new("Toggle sidebar", "Ctrl+B", Action::ToggleSidebar),
        Command::new("Toggle columns panel", "Ctrl+L", Action::ToggleColumns),
        Command::new("Preferences", "", Action::Preferences),
        Command::new("Keyboard shortcuts", "Ctrl+Shift+/", Action::Shortcuts),
        Command::new("Import connections", "Nidoran or DbGate", Action::ImportConnections),
        Command::new("Export config", "", Action::ExportConfig),
        Command::new("Query log", "", Action::QueryLog),
        Command::new("Open scratch database", "local SQLite for joins", Action::Scratch),
        Command::new("New notebook", db_hint, Action::NewNotebook)
            .unless(query_db.is_none(), "Pick a database first")
            .unless(not_sql, "Not for Redis or MongoDB"),
        Command::new("Search query history", "Runs from the SQL editor", Action::History),
    ];
    for tool in [Tool::Activity, Tool::Search, Tool::DataCompare, Tool::Health] {
        list.push(
            Command::new(tool.title(), db_hint, Action::OpenTool(tool))
                .unless(query_db.is_none(), "Pick a database first")
                .unless(not_sql, "Not for Redis or MongoDB"),
        );
    }
    for tab in tabs.iter().filter(|t| Some(t.id) != active || form_open) {
        let conn = sessions.get(&tab.conn).map(|s| s.config.display_name()).unwrap_or_default();
        list.push(Command::new(
            &format!("Go to tab: {}", tab.table.display),
            &format!("{conn} / {}", tab.table.database),
            Action::GoToTab(tab.id),
        ));
    }
    for nb in &state.data.read().notebooks {
        let conn = state.data.read().connections.iter().find(|c| c.id == nb.conn).map(|c| c.display_name()).unwrap_or_default();
        list.push(Command::new(&format!("Notebook: {}", nb.title), &format!("{conn} / {}", nb.database), Action::OpenNotebook(nb.id)));
    }
    for c in state.data.read().connections.iter().filter(|c| !sessions.contains_key(&c.id)) {
        list.push(Command::new(&format!("Connect: {}", c.display_name()), c.engine.label(), Action::Connect(c.id)));
    }
    list
}

fn run(state: AppState, action: Action) {
    let AppState { mut form_open, mut active_tab, mut sidebar_hidden, mut columns_panel_open, .. } = state;
    let open = |mut flag: Signal<bool>| flag.set(true);
    match action {
        Action::NewConnection => state.new_connection(None),
        Action::NewQuery => state.new_query(),
        Action::CloseAllTabs => state.close_all_tabs(),
        Action::Shortcuts => state.show_shortcuts(),
        Action::ReopenTab => state.reopen_closed(0),
        Action::CloseTab => {
            if let Some(id) = *state.active_tab.peek() {
                state.close_tab(id);
            }
        }
        Action::NextTab => state.cycle_tab(1),
        Action::PreviousTab => state.cycle_tab(-1),
        Action::Save => {
            let mut request = state.save_request;
            *request.write() += 1;
        }
        // The picker opens as the palette closes (see `choose`).
        Action::SearchTables => open(state.table_finder),
        Action::ToggleSplit => state.toggle_split(),
        Action::ToggleSidebar => sidebar_hidden.toggle(),
        Action::ToggleColumns => columns_panel_open.toggle(),
        Action::Preferences => open(state.prefs_open),
        Action::ImportConnections => open(state.import_open),
        Action::ExportConfig => open(state.export_open),
        Action::QueryLog => open(state.log_open),
        Action::NewNotebook => {
            if let Some((conn, db)) = state.selected_db.peek().clone() {
                state.new_notebook(conn, db);
            }
        }
        Action::OpenNotebook(id) => state.open_notebook(id),
        Action::Scratch => state.open_scratch("-- Tables copied with \"To scratch\" (from grids and results)\nSELECT name FROM sqlite_master WHERE type = 'table';\n".into()),
        Action::History => open(state.history_open),
        Action::OpenTool(tool) => {
            if let Some((conn, db)) = state.selected_db.peek().clone() {
                state.open_tool(conn, db, tool);
            }
        }
        Action::GoToTab(id) => {
            active_tab.set(Some(id));
            form_open.set(false);
        }
        Action::Connect(id) => {
            let config = state.data.peek().connections.iter().find(|c| c.id == id).cloned();
            if let Some(config) = config {
                // Errors show under the connection in the sidebar.
                dioxus::dioxus_core::spawn_forever(async move {
                    let _ = state.connect(config).await;
                });
            }
        }
    }
}

#[component]
pub fn CommandPalette() -> Element {
    let state = use_context::<AppState>();
    let mut open = state.palette_open;
    let mut query = use_signal(String::new);
    let mut picked = use_signal(|| 0usize);
    let words: Vec<String> = query.read().to_lowercase().split_whitespace().map(String::from).collect();
    let shown: Vec<Command> = commands(state).into_iter().filter(|c| c.matches(&words)).collect();
    let current = picked().min(shown.len().saturating_sub(1));

    let mut choose = move |command: Command| {
        if command.unavailable.is_none() {
            open.set(false);
            run(state, command.action);
        }
    };
    let list = shown.clone();
    let mut step = move |by: isize| {
        if list.is_empty() {
            return;
        }
        let next = (current as isize + by).rem_euclid(list.len() as isize) as usize;
        picked.set(next);
        let _ = document::eval(&format!(
            "document.getElementById('palette-item-{next}')?.scrollIntoView({{block: 'nearest'}})"
        ));
    };
    let enter = shown.get(current).cloned();

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| open.set(false) }
        div { class: "palette", role: "dialog", aria_label: "Command palette",
            label { class: "palette-input",
                Icon { icon: LdSearch }
                input {
                    r#type: "text",
                    placeholder: "Type a command…",
                    value: "{query}",
                    spellcheck: false,
                    autocomplete: "off",
                    role: "combobox",
                    aria_controls: "palette-list",
                    aria_activedescendant: "palette-item-{current}",
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| {
                        query.set(e.value());
                        picked.set(0);
                    },
                    onkeydown: move |e| match e.key() {
                        Key::ArrowDown => {
                            e.prevent_default();
                            step(1);
                        }
                        Key::ArrowUp => {
                            e.prevent_default();
                            step(-1);
                        }
                        Key::Enter => {
                            e.prevent_default();
                            if let Some(c) = enter.clone() {
                                choose(c);
                            }
                        }
                        Key::Escape => open.set(false),
                        _ => {}
                    },
                }
            }
            div { class: "palette-list", id: "palette-list", role: "listbox",
                if shown.is_empty() {
                    p { class: "empty", "No matching commands" }
                }
                for (i, command) in shown.into_iter().enumerate() {
                    div {
                        key: "{i}-{command.label}",
                        id: "palette-item-{i}",
                        role: "option",
                        aria_selected: i == current,
                        aria_disabled: command.unavailable.is_some(),
                        class: if i == current { "palette-item on" } else { "palette-item" },
                        class: if command.unavailable.is_some() { "disabled" },
                        onmousemove: move |_| {
                            if picked() != i {
                                picked.set(i);
                            }
                        },
                        // Keep focus in the input.
                        onmousedown: move |e| e.prevent_default(),
                        onclick: {
                            let command = command.clone();
                            move |_| choose(command.clone())
                        },
                        span { class: "palette-label", "{command.label}" }
                        span { class: "palette-hint",
                            {command.unavailable.unwrap_or(command.hint.as_str())}
                        }
                    }
                }
            }
        }
    }
}
