use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCircleAlert, LdCircleCheck, LdDatabase, LdFile, LdLink, LdLoaderCircle, LdPencil, LdPlug,
        LdPlus, LdSave, LdServer,
        LdSearch, LdSlidersHorizontal, LdTrash2, LdUnplug, LdX, LdZap,
    },
    Icon,
};

use crate::{
    db::{self, ConnConfig, Engine, Pool, TableRef},
    query::QueryView,
    sidebar::Sidebar,
    table::{TabBar, TableView},
    store::{self, Data},
};

const APP_CSS: Asset = asset!("/assets/styling/app.css");
const INTER_FONT: Asset = asset!("/assets/fonts/inter-latin-wght.woff2");

/// An open connection. Stays open until Disconnect or the app exits.
#[derive(Clone)]
pub(crate) struct Session {
    pub config: ConnConfig,
    pub pool: Pool,
    pub version: String,
}

/// App-wide state, shared through context.
#[derive(Clone, Copy)]
pub(crate) struct AppState {
    /// The connection shown in the form.
    pub draft: Signal<ConnConfig>,
    /// Id of the saved connection the form is editing, if any.
    pub editing: Signal<Option<u64>>,
    /// Whether the main area shows the connection form.
    pub form_open: Signal<bool>,
    pub data: Signal<Data>,
    /// Last failed write to disk, shown in the sidebar until a write succeeds.
    pub save_error: Signal<Option<String>>,
    /// Open connections, keyed by saved-connection id.
    pub sessions: Signal<HashMap<u64, Session>>,
    /// Connections being opened right now.
    pub connecting: Signal<HashSet<u64>>,
    /// Why the last attempt to open a connection failed, shown under it in the sidebar.
    pub connect_errors: Signal<HashMap<u64, String>>,
    /// Connection whose overview fills the main area when no table is open.
    pub focused: Signal<Option<u64>>,
    /// (connection id, database) picked in the sidebar tree.
    pub selected_db: Signal<Option<(u64, String)>>,
    /// Open table tabs, in tab-bar order. Tabs can mix connections and databases.
    pub tabs: Signal<Vec<Tab>>,
    /// Id of the tab shown in the main area.
    pub active_tab: Signal<Option<u64>>,
    /// Whether table tabs show the columns/filters panel (shared by all tabs).
    pub columns_panel_open: Signal<bool>,
}

/// Label colours for connections and projects, picked in the sidebar.
pub const COLORS: [(&str, &str); 8] = [
    ("Red", "#e5484d"),
    ("Orange", "#f0a35e"),
    ("Yellow", "#e3c567"),
    ("Green", "#6fbf73"),
    ("Teal", "#4fb3bf"),
    ("Blue", "#5b8bd0"),
    ("Purple", "#9d7fd1"),
    ("Pink", "#d97bb0"),
];

/// A table or view open in the main area.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Tab {
    pub id: u64,
    pub conn: u64,
    /// For a query tab, `database` is where it runs and `display` its title.
    pub table: TableRef,
    /// Some for a SQL query tab: the text it opened with.
    pub query: Option<String>,
}

impl AppState {
    /// Change saved data and write it to disk.
    pub fn update(mut self, change: impl FnOnce(&mut Data)) {
        change(&mut self.data.write());
        let result = store::save(&self.data.read());
        self.save_error.set(result.err());
    }

    /// Show a saved connection in the form for editing.
    pub fn open(mut self, c: ConnConfig) {
        self.editing.set(Some(c.id));
        self.draft.set(c);
        self.form_open.set(true);
    }

    /// Start a blank connection in the form, optionally inside a project.
    pub fn new_connection(mut self, project: Option<u64>) {
        self.editing.set(None);
        self.draft.set(ConnConfig { project, ..Default::default() });
        self.form_open.set(true);
    }

    /// Open a saved connection (no-op if already open) and preselect its database.
    pub async fn connect(mut self, config: ConnConfig) -> Result<(), String> {
        let id = config.id;
        if self.sessions.peek().contains_key(&id) || !self.connecting.write().insert(id) {
            return Ok(());
        }
        self.connect_errors.write().remove(&id);
        let result = db::connect(&config).await;
        self.connecting.write().remove(&id);
        match result {
            Ok((pool, version)) => {
                let db = config.default_database();
                self.sessions.write().insert(id, Session { config, pool, version });
                self.focused.set(Some(id));
                if let Some(db) = db {
                    self.selected_db.set(Some((id, db)));
                }
                Ok(())
            }
            Err(e) => {
                self.connect_errors.write().insert(id, e.clone());
                Err(e)
            }
        }
    }

    /// Show a table in its tab, opening a new tab if it isn't open yet.
    pub fn open_tab(mut self, conn: u64, table: TableRef) {
        let existing = self.tabs.peek().iter().find(|t| t.conn == conn && t.table == table).map(|t| t.id);
        let id = existing.unwrap_or_else(|| {
            let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
            self.tabs.write().push(Tab { id, conn, table, query: None });
            id
        });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a new SQL query tab on `database`, starting with `sql`.
    pub fn open_query(mut self, conn: u64, database: String, sql: String) {
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let table = TableRef { display: format!("Query {id}"), database, schema: None, name: String::new() };
        self.tabs.write().push(Tab { id, conn, table, query: Some(sql) });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Close a tab; the active tab passes to its right-hand neighbour, else its left.
    pub fn close_tab(mut self, id: u64) {
        let Some(i) = self.tabs.peek().iter().position(|t| t.id == id) else { return };
        self.tabs.write().remove(i);
        if *self.active_tab.peek() == Some(id) {
            let tabs = self.tabs.peek();
            let next = tabs.get(i).or_else(|| tabs.last()).map(|t| t.id);
            drop(tabs);
            self.active_tab.set(next);
        }
    }

    /// Close a connection and forget whatever was open from it.
    pub fn disconnect(mut self, id: u64) {
        let Some(session) = self.sessions.write().remove(&id) else { return };
        if self.selected_db.peek().as_ref().is_some_and(|(c, _)| *c == id) {
            self.selected_db.set(None);
        }
        let closing: Vec<u64> = self.tabs.peek().iter().filter(|t| t.conn == id).map(|t| t.id).collect();
        for tab in closing {
            self.close_tab(tab);
        }
        if *self.focused.peek() == Some(id) {
            self.focused.set(None);
        }
        spawn(async move { session.pool.close().await });
    }
}

/// App-wide shortcuts, listened for on the whole document so they work whatever has focus.
/// Ctrl/Cmd+F: focus the table search (connection search if no database is picked),
///   expanding its pane first if collapsed.
/// Ctrl/Cmd+W: sent to Rust to close the active tab.
const SHORTCUTS: &str = r#"
document.addEventListener('keydown', (e) => {
  if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey) return;
  const key = e.key.toLowerCase();
  if (key === 'f') {
    e.preventDefault();
    const pane = document.querySelector('.objects-pane') || document.querySelector('.pane');
    if (!pane) return;
    if (pane.classList.contains('collapsed')) pane.querySelector('.pane-head').click();
    // Let the re-render land before focusing.
    setTimeout(() => {
      const input = pane.querySelector('input[type=search]');
      if (input) { input.focus(); input.select(); }
    }, 60);
  } else if (key === 'w') {
    e.preventDefault();
    dioxus.send('close-tab');
  }
});
"#;

const SIDEBAR_DEFAULT: f64 = 232.0;

fn clamp_sidebar(width: f64) -> f64 {
    width.clamp(180.0, 480.0)
}

#[derive(Clone, PartialEq)]
enum Status {
    Idle,
    Busy,
    Ok(String),
    Err(String),
}

#[component]
pub fn App() -> Element {
    let state = use_context_provider(|| {
        let data = store::load();
        AppState {
            draft: Signal::new(ConnConfig::default()),
            editing: Signal::new(None),
            // First run: nothing saved yet, so start on the form.
            form_open: Signal::new(data.connections.is_empty()),
            data: Signal::new(data),
            save_error: Signal::new(None),
            sessions: Signal::new(HashMap::new()),
            connecting: Signal::new(HashSet::new()),
            connect_errors: Signal::new(HashMap::new()),
            focused: Signal::new(None),
            selected_db: Signal::new(None),
            tabs: Signal::new(Vec::new()),
            active_tab: Signal::new(None),
            columns_panel_open: Signal::new(true),
        }
    });
    let show_table = !(state.form_open)() && state.active_tab.read().is_some();
    let focused = state.focused.read().filter(|id| state.sessions.read().contains_key(id));

    use_future(move || async move {
        let mut keys = document::eval(SHORTCUTS);
        while let Ok(command) = keys.recv::<String>().await {
            let tab = *state.active_tab.peek();
            if let ("close-tab", Some(id), false) = (command.as_str(), tab, *state.form_open.peek()) {
                state.close_tab(id);
            }
        }
    });

    // shortcut: width resets on restart; persist it once there is a settings file.
    let mut sidebar_width = use_signal(|| SIDEBAR_DEFAULT);
    let mut resizing = use_signal(|| false);

    rsx! {
        document::Title { "Nidoran" }
        document::Stylesheet { href: APP_CSS }
        // Declared here, not in app.css, because only rsx can resolve the bundled asset path.
        document::Style {
            "@font-face {{ font-family: 'Inter'; src: url('{INTER_FONT}') format('woff2'); font-weight: 100 900; font-display: swap; }}"
        }
        div {
            class: if resizing() { "shell resizing" } else { "shell" },
            style: "--sidebar-w: {sidebar_width}px",
            onmousemove: move |e| {
                if resizing() {
                    sidebar_width.set(clamp_sidebar(e.client_coordinates().x));
                }
            },
            onmouseup: move |_| resizing.set(false),
            onmouseleave: move |_| resizing.set(false),
            Sidebar {}
            div {
                class: "resizer",
                role: "separator",
                aria_orientation: "vertical",
                aria_label: "Resize sidebar",
                tabindex: 0,
                title: "Drag to resize, double-click to reset",
                onmousedown: move |e| {
                    e.prevent_default();
                    resizing.set(true);
                },
                ondoubleclick: move |_| sidebar_width.set(SIDEBAR_DEFAULT),
                onkeydown: move |e| {
                    let step = match e.key() {
                        Key::ArrowLeft => -16.0,
                        Key::ArrowRight => 16.0,
                        _ => return,
                    };
                    sidebar_width.set(clamp_sidebar(sidebar_width() + step));
                },
            }
            main { class: if show_table { "main flush" } else { "main" },
                if (state.form_open)() {
                    ConnectionForm {}
                } else if show_table {
                    TabBar {}
                    for tab in state.tabs.read().iter().cloned() {
                        if let Some(initial) = tab.query {
                            QueryView {
                                key: "{tab.id}",
                                id: tab.id,
                                conn: tab.conn,
                                database: tab.table.database,
                                initial,
                                visible: (state.active_tab)() == Some(tab.id),
                            }
                        } else {
                            TableView {
                                key: "{tab.id}",
                                conn: tab.conn,
                                table: tab.table,
                                visible: (state.active_tab)() == Some(tab.id),
                            }
                        }
                    }
                } else if let Some(id) = focused {
                    SessionView { id }
                } else {
                    Welcome {}
                }
            }
        }
    }
}

#[component]
fn ConnectionForm() -> Element {
    let state = use_context::<AppState>();
    let AppState { mut draft, mut editing, mut form_open, data, .. } = state;
    let mut status = use_signal(|| Status::Idle);
    let busy = status() == Status::Busy;
    let engine = draft.read().engine;
    let use_url = draft.read().use_url;
    let project = draft.read().project;
    let projects = data.read().projects.clone();
    let url_hint = match Engine::from_url(&draft.read().url) {
        Some(e) => format!("Detected {}", e.label()),
        None => "Supports postgres://, mysql:// and sqlite: URLs".to_string(),
    };

    let test = move |_| async move {
        status.set(Status::Busy);
        status.set(match db::connect(&draft()).await {
            Ok((pool, version)) => {
                pool.close().await;
                Status::Ok(format!("Connection OK · {version}"))
            }
            Err(e) => Status::Err(e),
        });
    };

    let save = move |_| {
        let mut id = 0;
        state.update(|d| id = d.upsert(draft()));
        draft.write().id = id;
        editing.set(Some(id));
        status.set(match state.save_error.cloned() {
            None => Status::Ok("Saved".into()),
            Some(e) => Status::Err(e),
        });
    };

    let delete = move |_| {
        let Some(id) = editing() else { return };
        state.disconnect(id);
        state.update(|d| d.remove_connection(id));
        state.new_connection(None);
        status.set(match state.save_error.cloned() {
            None => Status::Idle,
            Some(e) => Status::Err(e),
        });
    };

    // Connecting saves first: open connections are keyed by saved id, and it keeps the
    // sidebar entry in step with what is connected. Changed params replace an open session.
    let connect = move |_| async move {
        let mut id = 0;
        state.update(|d| id = d.upsert(draft()));
        draft.write().id = id;
        editing.set(Some(id));
        if let Some(e) = state.save_error.cloned() {
            status.set(Status::Err(e));
            return;
        }
        state.disconnect(id);
        status.set(Status::Busy);
        match state.connect(draft()).await {
            Ok(()) => {
                status.set(Status::Idle);
                form_open.set(false);
            }
            Err(e) => status.set(Status::Err(e)),
        }
    };

    rsx! {
        div { class: "page",
            header { class: "page-head",
                h1 {
                    if editing().is_some() {
                        "Edit connection"
                    } else {
                        "New connection"
                    }
                }
                p { class: "muted", "Connect to a PostgreSQL, MySQL or SQLite database." }
            }
            div { class: "card",
                div { class: "segmented",
                    button {
                        class: if use_url { "seg" } else { "seg active" },
                        onclick: move |_| draft.write().use_url = false,
                        Icon { icon: LdSlidersHorizontal }
                        "Parameters"
                    }
                    button {
                        class: if use_url { "seg active" } else { "seg" },
                        onclick: move |_| draft.write().use_url = true,
                        Icon { icon: LdLink }
                        "Connection URL"
                    }
                }
                Field {
                    label: "Name",
                    placeholder: "Optional",
                    value: draft.read().name.clone(),
                    oninput: move |v| draft.write().name = v,
                }
                if !projects.is_empty() {
                    label { class: "field",
                        span { class: "field-label", "Project" }
                        select { onchange: move |e| draft.write().project = e.value().parse().ok(),
                            option { value: "", selected: project.is_none(), "No project" }
                            for p in projects {
                                option {
                                    value: "{p.id}",
                                    selected: project == Some(p.id),
                                    "{p.name}"
                                }
                            }
                        }
                    }
                }
                if use_url {
                    Field {
                        label: "Connection URL",
                        placeholder: "postgres://user:password@host:5432/database",
                        value: draft.read().url.clone(),
                        oninput: move |v| draft.with_mut(|d| d.set_url(v)),
                    }
                    p { class: "hint", "{url_hint}" }
                } else {
                    div { class: "field",
                        span { class: "field-label", "Database type" }
                        div { class: "segmented",
                            for e in Engine::ALL {
                                button {
                                    class: if e == engine { "seg active" } else { "seg" },
                                    onclick: move |_| draft.with_mut(|d| d.set_engine(e)),
                                    {engine_icon(e)}
                                    "{e.label()}"
                                }
                            }
                        }
                    }
                    if engine == Engine::Sqlite {
                        Field {
                            label: "Database file",
                            placeholder: "/path/to/database.db",
                            value: draft.read().database.clone(),
                            oninput: move |v| draft.write().database = v,
                        }
                    } else {
                        div { class: "row",
                            Field {
                                label: "Host",
                                class: "grow",
                                value: draft.read().host.clone(),
                                oninput: move |v| draft.write().host = v,
                            }
                            Field {
                                label: "Port",
                                class: "port",
                                value: draft.read().port.clone(),
                                oninput: move |v| draft.write().port = v,
                            }
                        }
                        div { class: "row",
                            Field {
                                label: "User",
                                class: "grow",
                                value: draft.read().user.clone(),
                                oninput: move |v| draft.write().user = v,
                            }
                            Field {
                                label: "Password",
                                class: "grow",
                                kind: "password",
                                value: draft.read().password.clone(),
                                oninput: move |v| draft.write().password = v,
                            }
                        }
                        Field {
                            label: "Database",
                            placeholder: "Optional",
                            value: draft.read().database.clone(),
                            oninput: move |v| draft.write().database = v,
                        }
                    }
                }
                {
                    match status() {
                        Status::Ok(msg) => rsx! {
                            div { class: "alert ok",
                                Icon { icon: LdCircleCheck }
                                span { "{msg}" }
                            }
                        },
                        Status::Err(msg) => rsx! {
                            div { class: "alert err",
                                Icon { icon: LdCircleAlert }
                                span { "{msg}" }
                            }
                        },
                        _ => rsx! {},
                    }
                }
                div { class: "actions",
                    if editing().is_some() {
                        button {
                            class: "btn btn-danger",
                            disabled: busy,
                            onclick: delete,
                            Icon { icon: LdTrash2 }
                            "Delete"
                        }
                        span { class: "spacer" }
                    }
                    button { class: "btn", disabled: busy, onclick: test,
                        Icon { icon: LdZap }
                        "Test"
                    }
                    button { class: "btn", disabled: busy, onclick: save,
                        Icon { icon: LdSave }
                        "Save"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: busy,
                        onclick: connect,
                        if busy {
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            "Connecting…"
                        } else {
                            Icon { icon: LdPlug }
                            "Connect"
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Field(
    label: String,
    value: String,
    oninput: EventHandler<String>,
    #[props(default)] placeholder: String,
    #[props(default = "text".to_string())] kind: String,
    #[props(default)] class: String,
) -> Element {
    rsx! {
        label { class: "field {class}",
            span { class: "field-label", "{label}" }
            input {
                r#type: "{kind}",
                value,
                placeholder,
                spellcheck: false,
                autocomplete: "off",
                autocapitalize: "off",
                oninput: move |e| oninput.call(e.value()),
            }
        }
    }
}

/// Animated show/hide. Children stay mounted, so closing can animate too.
#[component]
pub(crate) fn Collapse(open: bool, children: Element) -> Element {
    rsx! {
        div { class: if open { "collapse open" } else { "collapse" },
            div { class: "collapse-inner", {children} }
        }
    }
}

/// Search input with an icon and a clear button. Escape clears.
#[component]
pub(crate) fn SearchBox(value: Signal<String>, placeholder: String) -> Element {
    rsx! {
        label { class: "search",
            Icon { icon: LdSearch }
            input {
                r#type: "search",
                placeholder,
                value: "{value}",
                spellcheck: false,
                autocomplete: "off",
                autocapitalize: "off",
                oninput: move |e| value.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Escape {
                        value.set(String::new());
                    }
                },
            }
            if !value.read().is_empty() {
                button {
                    class: "icon-btn",
                    title: "Clear search",
                    onclick: move |_| value.set(String::new()),
                    Icon { icon: LdX }
                }
            }
        }
    }
}

/// Overview of an open connection.
#[component]
fn SessionView(id: u64) -> Element {
    let state = use_context::<AppState>();
    let Some(s) = state.sessions.read().get(&id).cloned() else {
        return rsx! {};
    };
    let database = s.config.database().unwrap_or("(default)").to_string();

    rsx! {
        div { class: "page",
            header { class: "page-head",
                span { class: "pill",
                    span { class: "dot on" }
                    "Connected"
                }
                h1 { "{s.config.display_name()}" }
                p { class: "muted num", "{s.version}" }
            }
            div { class: "card",
                dl { class: "meta",
                    dt { "Type" }
                    dd { "{s.config.engine.label()}" }
                    dt {
                        if s.config.engine == Engine::Sqlite {
                            "File"
                        } else {
                            "Address"
                        }
                    }
                    dd { class: "num", "{s.config.address()}" }
                    if s.config.engine != Engine::Sqlite && !s.config.use_url {
                        dt { "User" }
                        dd { class: "num", "{s.config.user}" }
                        dt { "Database" }
                        dd { class: "num", "{database}" }
                    }
                }
                p { class: "muted", "Pick a database in the sidebar, then a table to view its rows." }
                div { class: "actions",
                    button {
                        class: "btn",
                        onclick: {
                            let config = s.config.clone();
                            move |_| state.open(config.clone())
                        },
                        Icon { icon: LdPencil }
                        "Edit connection"
                    }
                    button { class: "btn", onclick: move |_| state.disconnect(id),
                        Icon { icon: LdUnplug }
                        "Disconnect"
                    }
                }
            }
        }
    }
}

/// Main area when nothing is open.
#[component]
fn Welcome() -> Element {
    let state = use_context::<AppState>();
    rsx! {
        div { class: "page welcome",
            span { class: "brand-mark big",
                Icon { icon: LdDatabase }
            }
            h1 { "No connection selected" }
            p { class: "muted",
                "Click a saved connection in the sidebar to open it, or add a new one."
            }
            button {
                class: "btn btn-primary",
                onclick: move |_| state.new_connection(None),
                Icon { icon: LdPlus }
                "New connection"
            }
        }
    }
}

pub(crate) fn engine_icon(engine: Engine) -> Element {
    match engine {
        Engine::Sqlite => rsx! {
            Icon { icon: LdFile }
        },
        Engine::Postgres | Engine::MySql => rsx! {
            Icon { icon: LdServer }
        },
    }
}
