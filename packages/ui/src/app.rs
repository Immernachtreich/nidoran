use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCircleAlert, LdCircleCheck, LdEye, LdEyeOff, LdLink, LdLoaderCircle, LdPencil, LdPlug,
        LdMenu, LdPlus, LdSave, LdCommand,
        LdSearch, LdSlidersHorizontal, LdTrash2, LdUnplug, LdX, LdZap,
    },
    Icon,
};

use crate::schemacompare::CompareView;
use crate::{activity::ActivityView, datacompare::DataCompareView, dbsearch::SearchView, health::HealthView, store::Tool};
use crate::history::HistoryDialog;
use crate::{configimport::ImportConfigDialog, export::ExportDialog, palette::CommandPalette, prefs::PrefsDialog, querylog::QueryLogDialog};
use crate::{
    db::{self, ConnConfig, Engine, Pool, Safety, SshAuth, TableRef},
    json::{JsonDoc, JsonModal, JsonTab},
    query::QueryView,
    querylog::{self, LogEntry},
    sidebar::Sidebar,
    structure::StructureView,
    table::{TabBar, TableView},
    store::{self, ClosedKind, ClosedTab, Data, SavedQuery},
};

const APP_CSS: Asset = asset!("/assets/styling/app.css");
/// The Nidoran logo (same art as the app icon, `icons/icon.svg`).
pub(crate) const LOGO: Asset = asset!("/assets/logo.svg");
const LOGO_MONO: Asset = asset!("/assets/logo-mono.svg");

/// The logo for the current theme: black and white for the matte ones.
pub(crate) fn logo(prefs: &crate::prefs::Prefs) -> Asset {
    if prefs.mono_logo() { LOGO_MONO } else { LOGO }
}
const INTER_FONT: Asset = asset!("/assets/fonts/inter-latin-wght.woff2");
const MONO_FONT: Asset = asset!("/assets/fonts/jetbrains-mono-latin-wght.woff2");
const CRT_FONT: Asset = asset!("/assets/fonts/vt323-latin.woff2");
/// The CRT terminal look, on top of app.css, for the phosphor themes (`Prefs::phosphor`).
/// Inlined in a `<style>` so switching themes adds and removes it.
const PHOSPHOR_CSS: &str = include_str!("../assets/styling/phosphor.css");
/// The studio-hardware look, on top of app.css, for the instrument theme.
const INSTRUMENT_CSS: &str = include_str!("../assets/styling/instrument.css");
/// What instrument.css draws dark (textures, key edges, shadows), redone for light themes.
const INSTRUMENT_LIGHT_CSS: &str = include_str!("../assets/styling/instrument-light.css");
/// Welcome screen banner in the phosphor themes.
const BANNER: &str = include_str!("../assets/banner.txt");

/// An open connection. Stays open until Disconnect or the app exits.
#[derive(Clone)]
pub(crate) struct Session {
    pub config: ConnConfig,
    pub backend: Backend,
    pub version: String,
    /// The SSH tunnel the pool connects through; forwarding stops when the last clone goes.
    #[allow(dead_code)]
    pub tunnel: Option<std::sync::Arc<crate::ssh::Tunnel>>,
}

/// What a session talks to: a SQL pool, or a Redis or MongoDB client.
#[derive(Clone)]
pub(crate) enum Backend {
    Sql(Pool),
    Redis(Box<crate::rediskv::Redis>),
    Mongo(crate::mongo::Mongo),
}

impl Backend {
    /// Connect with the engine's own client. Returns the server version and the SSH tunnel,
    /// which must outlive the backend.
    pub async fn open(config: &ConnConfig) -> Result<(Self, String, Option<crate::ssh::Tunnel>), String> {
        match config.engine {
            Engine::Redis => crate::rediskv::connect(config).await.map(|(r, v, t)| (Self::Redis(Box::new(r)), v, t)),
            Engine::Mongo => crate::mongo::connect(config).await.map(|(m, v, t)| (Self::Mongo(m), v, t)),
            Engine::Postgres | Engine::MySql | Engine::Sqlite => db::connect(config).await.map(|(p, v, t)| (Self::Sql(p), v, t)),
        }
    }

    /// Close the pool or client (before dropping its tunnel). Redis connections close on drop.
    pub async fn close(self) {
        match self {
            Self::Sql(p) => p.close().await,
            Self::Mongo(m) => m.shutdown().await,
            Self::Redis(_) => {}
        }
    }
}

impl Session {
    /// The SQL pool; None for Redis and MongoDB, which every SQL view treats as
    /// "not connected".
    pub fn sql(&self) -> Option<Pool> {
        match &self.backend {
            Backend::Sql(p) => Some(p.clone()),
            _ => None,
        }
    }

    pub fn redis(&self) -> Option<crate::rediskv::Redis> {
        match &self.backend {
            Backend::Redis(r) => Some((**r).clone()),
            _ => None,
        }
    }

    pub fn mongo(&self) -> Option<crate::mongo::Mongo> {
        match &self.backend {
            Backend::Mongo(m) => Some(m.clone()),
            _ => None,
        }
    }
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
    /// Whether the connections sidebar is hidden (wide screens; Ctrl+B or the grid corner button).
    pub sidebar_hidden: Signal<bool>,
    /// Whether table tabs show the columns/filters panel (shared by all tabs).
    pub columns_panel_open: Signal<bool>,
    /// Rows shown as cards (one per row, a line per column) instead of a grid; on by
    /// default on phones.
    pub cards: Signal<bool>,
    /// Bumped by Ctrl+S; the active structure tab opens its save preview.
    pub save_request: Signal<u64>,
    /// Bumped by Ctrl+Z / Ctrl+Shift+Z (or Ctrl+Y) outside text fields; the active table tab
    /// undoes or redoes its last unsaved change.
    pub undo_request: Signal<u64>,
    pub redo_request: Signal<u64>,
    /// JSON value shown in the modal, if any.
    pub json_modal: Signal<Option<JsonDoc>>,
    /// Tabs with unsaved edits; closing one asks first.
    pub dirty_tabs: Signal<HashSet<u64>>,
    /// Dirty tab waiting for the user to confirm closing it.
    pub closing: Signal<Option<u64>>,
    /// Queries run, newest first; mirrors the log file (see [`crate::querylog`]).
    pub query_log: Signal<Vec<LogEntry>>,
    /// Whether the command palette (Ctrl+Shift+P / F1) is showing.
    pub palette_open: Signal<bool>,
    /// Ctrl+P: the "go to object" picker (`finder::TableFinder`).
    pub table_finder: Signal<bool>,
    /// Ctrl+F: the "go to column" picker, with the columns of the grid on screen.
    pub column_finder: Signal<Option<crate::finder::ColumnFinder>>,
    /// A column picked there: the columns panel with this id scrolls to it.
    pub column_request: Signal<Option<(u64, String)>>,
    /// App-wide dialogs, opened from the sidebar buttons or the command palette. Rendered by
    /// `App`, not the sidebar, so they show while the sidebar is hidden or a closed drawer.
    pub export_open: Signal<bool>,
    pub import_open: Signal<bool>,
    pub log_open: Signal<bool>,
    pub history_open: Signal<bool>,
    pub prefs_open: Signal<bool>,
    pub prefs_tab: Signal<crate::prefs::PrefsTab>,
    /// Current SQL of each query tab, by tab id, kept by `QueryView` so a closed query tab
    /// is remembered with what was typed. Only read when a tab closes.
    pub query_texts: Signal<HashMap<u64, String>>,
    /// Split view: (left, right) tabs shown side by side. The active tab is one of them;
    /// picking another tab in the tab bar puts it in the active one's place.
    pub split: Signal<Option<(u64, u64)>>,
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
    /// Shows the table's structure editor instead of its rows.
    pub structure: bool,
    /// Some for a JSON value tab; `table.display` is its title.
    pub json: Option<String>,
    /// For a query tab: the saved query it edits, if saved.
    pub saved: Option<u64>,
    /// For a table tab: filters it opened with (column, filter input), e.g. from a foreign key.
    pub filter: Vec<(String, String)>,
    /// A schema compare tab; `conn` and `table.database` are its starting source.
    pub compare: bool,
    /// A tool tab (activity, search, data compare).
    pub tool: Option<Tool>,
}

impl AppState {
    /// Record a query run on connection `conn` in the log file and the log view.
    pub fn log_query(mut self, conn: u64, mut entry: LogEntry) {
        if let Some(c) = self.data.peek().connections.iter().find(|c| c.id == conn) {
            entry.conn_name = c.display_name();
            entry.engine = c.engine.label().to_string();
        }
        entry.conn = conn;
        entry.at = querylog::now();
        querylog::tidy(&mut entry);
        if let Err(e) = querylog::append(&entry) {
            self.save_error.set(Some(e));
        }
        let mut log = self.query_log.write();
        log.insert(0, entry);
        log.truncate(querylog::KEEP_ENTRIES);
    }

    /// Change saved data and write it to disk.
    pub fn update(mut self, change: impl FnOnce(&mut Data)) {
        change(&mut self.data.write());
        let result = store::save(&self.data.read());
        self.save_error.set(result.err());
    }

    /// Records the open tabs without re-rendering what reads `data` (nothing shows them),
    /// and writes the file on a blocking thread: this runs every few seconds while query
    /// text changes, and a synchronous write plus a redraw of the sidebar and every other
    /// reader of `data` made typing stall.
    async fn save_open_snapshot(mut self, (tabs, active): (Vec<ClosedTab>, Option<usize>)) {
        let (order, copy) = {
            #[allow(deprecated)] // write_silent: the one write that doesn't notify readers.
            let mut d = self.data.write_silent();
            (d.open_tabs, d.active_open) = (tabs, active);
            (store::save_order(), d.clone())
        };
        let result = tokio::task::spawn_blocking(move || store::save_at(order, &copy))
            .await
            .unwrap_or_else(|e| Err(format!("Could not save: {e}")));
        if *self.save_error.peek() != result.as_ref().err().cloned() {
            self.save_error.set(result.err());
        }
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
        // Cleared even if this future is dropped half way (its task cancelled), so the
        // connection doesn't stay "connecting" for good.
        struct Connecting(Signal<HashSet<u64>>, u64);
        impl Drop for Connecting {
            fn drop(&mut self) {
                if let Ok(mut set) = self.0.try_write() {
                    set.remove(&self.1);
                }
            }
        }
        let _connecting = Connecting(self.connecting, id);
        self.connect_errors.write().remove(&id);
        let result = Backend::open(&config).await;
        self.connecting.write().remove(&id);
        match result {
            Ok((backend, version, tunnel)) => {
                let db = config.default_database();
                let tunnel = tunnel.map(std::sync::Arc::new);
                self.sessions.write().insert(id, Session { config, backend, version, tunnel });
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

    /// Show a table's rows (or its structure) in its tab, opening a new tab if it isn't open yet.
    pub fn open_tab(mut self, conn: u64, table: TableRef, structure: bool) {
        let existing = self
            .tabs
            .peek()
            .iter()
            .find(|t| t.conn == conn && t.table == table && t.structure == structure && t.query.is_none() && t.json.is_none() && t.filter.is_empty())
            .map(|t| t.id);
        self.update(|d| d.remember_recent(conn, table.clone(), None));
        let id = existing.unwrap_or_else(|| {
            let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
            self.tabs.write().push(Tab { id, conn, table, query: None, structure, json: None, saved: None, filter: Vec::new(), compare: false, tool: None });
            id
        });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Show the active tab and its neighbour in the tab bar side by side, or end the split.
    pub fn toggle_split(mut self) {
        if self.split.peek().is_some() {
            self.split.set(None);
            return;
        }
        let Some(active) = *self.active_tab.peek() else { return };
        let ids: Vec<u64> = self.tabs.peek().iter().map(|t| t.id).collect();
        let Some(at) = ids.iter().position(|&i| i == active) else { return };
        let other = ids.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| ids.get(i)));
        if let Some(&other) = other {
            self.split.set(Some((active, other)));
        }
    }

    /// Open `table`'s rows in a new tab with `filter` applied (column, filter input).
    pub fn open_filtered(mut self, conn: u64, table: TableRef, filter: Vec<(String, String)>) {
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        self.tabs.write().push(Tab { id, conn, table, query: None, structure: false, json: None, saved: None, filter, compare: false, tool: None });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a tool tab for `database` on `conn`; server activity is one per connection.
    pub fn open_tool(mut self, conn: u64, database: String, tool: Tool) {
        // One activity tab per connection, one health tab or Redis console per database.
        if matches!(tool, Tool::Activity | Tool::Health | Tool::RedisConsole) {
            let open = self
                .tabs
                .peek()
                .iter()
                .find(|t| t.conn == conn && t.tool == Some(tool) && (tool == Tool::Activity || t.table.database == database))
                .map(|t| t.id);
            if let Some(id) = open {
                self.active_tab.set(Some(id));
                self.form_open.set(false);
                return;
            }
        }
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let table = TableRef { display: tool.title().into(), database, schema: None, name: String::new() };
        let tab = Tab { id, conn, table, query: None, structure: false, json: None, saved: None, filter: Vec::new(), compare: false, tool: Some(tool) };
        self.tabs.write().push(tab);
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Show a Redis key or MongoDB collection (`name`) in its tab, opening one if needed.
    pub fn open_object(mut self, conn: u64, database: String, name: String, tool: Tool) {
        let open = self
            .tabs
            .peek()
            .iter()
            .find(|t| t.conn == conn && t.tool == Some(tool) && t.table.database == database && t.table.name == name)
            .map(|t| t.id);
        // A notebook isn't a database object.
        if tool != Tool::Notebook {
            self.update(|d| {
                let table = TableRef { display: name.clone(), database: database.clone(), schema: None, name: name.clone() };
                d.remember_recent(conn, table, Some(tool));
            });
        }
        let id = open.unwrap_or_else(|| {
            let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
            let table = TableRef { display: name.clone(), database, schema: None, name };
            self.tabs.write().push(Tab { id, conn, table, query: None, structure: false, json: None, saved: None, filter: Vec::new(), compare: false, tool: Some(tool) });
            id
        });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a schema compare tab with `database` on `conn` as the source.
    pub fn open_compare(mut self, conn: u64, database: String) {
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let table = TableRef { display: "Schema compare".into(), database, schema: None, name: String::new() };
        self.tabs.write().push(Tab { id, conn, table, query: None, structure: false, json: None, saved: None, filter: Vec::new(), compare: true, tool: None });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a new SQL query tab on `database`, starting with `sql`.
    pub fn open_query(mut self, conn: u64, database: String, sql: String) {
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let table = TableRef { display: format!("Query {id}"), database, schema: None, name: String::new() };
        self.tabs.write().push(Tab { id, conn, table, query: Some(sql), structure: false, json: None, saved: None, filter: Vec::new(), compare: false, tool: None });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a new query tab on `conn`, connecting first if it isn't open.
    pub fn open_query_on(self, conn: u64, database: String, sql: String) {
        if self.sessions.peek().contains_key(&conn) {
            self.open_query(conn, database, sql);
            return;
        }
        let Some(config) = self.data.peek().connections.iter().find(|c| c.id == conn).cloned() else { return };
        // In the root scope: the caller (e.g. the palette) may unmount first.
        dioxus::dioxus_core::spawn_forever(async move {
            if self.connect(config).await.is_ok() {
                self.open_query(conn, database, sql);
            }
        });
    }

    /// Show `sql`, an object's definition, in a query tab titled `title`; switches to an
    /// unsaved tab already showing it.
    pub fn open_definition(mut self, conn: u64, database: String, title: String, sql: String) {
        let existing = self
            .tabs
            .peek()
            .iter()
            .find(|t| t.conn == conn && t.saved.is_none() && t.table.database == database && t.query.as_deref() == Some(sql.as_str()))
            .map(|t| t.id);
        let id = existing.unwrap_or_else(|| {
            let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
            let table = TableRef { display: title, database, schema: None, name: String::new() };
            self.tabs.write().push(Tab { id, conn, table, query: Some(sql), structure: false, json: None, saved: None, filter: Vec::new(), compare: false, tool: None });
            id
        });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Open a saved query, or switch to its tab if it is already open.
    pub fn open_saved(mut self, q: SavedQuery) {
        let existing = self.tabs.peek().iter().find(|t| t.saved == Some(q.id)).map(|t| t.id);
        let id = existing.unwrap_or_else(|| {
            let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
            let table = TableRef { display: q.name, database: q.database, schema: None, name: String::new() };
            self.tabs.write().push(Tab { id, conn: q.conn, table, query: Some(q.sql), structure: false, json: None, saved: Some(q.id), filter: Vec::new(), compare: false, tool: None });
            id
        });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Rename a query tab, and the saved query behind it.
    pub fn rename_tab(mut self, id: u64, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        let saved = self.tabs.write().iter_mut().find(|t| t.id == id).and_then(|t| {
            t.table.display = name.to_string();
            t.saved
        });
        if let Some(saved) = saved {
            self.update(|d| d.rename_query(saved, name));
        }
    }

    /// Mark a tab as having unsaved edits or not.
    pub fn set_dirty(mut self, id: u64, dirty: bool) {
        if self.dirty_tabs.peek().contains(&id) != dirty {
            if dirty {
                self.dirty_tabs.write().insert(id);
            } else {
                self.dirty_tabs.write().remove(&id);
            }
        }
    }

    /// Open a JSON value in a new tab.
    pub fn open_json(mut self, doc: JsonDoc) {
        let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
        let table = TableRef { display: doc.title, database: doc.database, schema: None, name: String::new() };
        self.tabs.write().push(Tab { id, conn: doc.conn, table, query: None, structure: false, json: Some(doc.text), saved: None, filter: Vec::new(), compare: false, tool: None });
        self.active_tab.set(Some(id));
        self.form_open.set(false);
    }

    /// Close a tab, asking first if it has unsaved edits.
    pub fn close_tab(mut self, id: u64) {
        if self.dirty_tabs.peek().contains(&id) {
            self.closing.set(Some(id));
        } else {
            self.discard_tab(id);
        }
    }

    /// Open Preferences on the Shortcuts tab.
    pub fn show_shortcuts(self) {
        let (mut tab, mut open) = (self.prefs_tab, self.prefs_open);
        tab.set(crate::prefs::PrefsTab::Shortcuts);
        open.set(true);
    }

    /// Close every tab without unsaved edits. Tabs with unsaved edits stay open, and the
    /// first of them asks whether to discard its edits.
    pub fn close_all_tabs(mut self) {
        let ids: Vec<u64> = self.tabs.peek().iter().map(|t| t.id).collect();
        let dirty = self.dirty_tabs.peek().clone();
        let clean: Vec<u64> = ids.iter().copied().filter(|id| !dirty.contains(id)).collect();
        self.discard_tabs(&clean);
        if let Some(&id) = ids.iter().find(|id| dirty.contains(id)) {
            self.active_tab.set(Some(id));
            self.form_open.set(false);
            self.close_tab(id);
        }
    }

    /// The connection and database a new query should go to: the active tab's, else the one
    /// picked in the sidebar. Only open connections count.
    pub fn current_db(self) -> Option<(u64, String)> {
        let sessions = self.sessions.peek();
        let from_tab = (!*self.form_open.peek())
            .then(|| *self.active_tab.peek())
            .flatten()
            .and_then(|id| self.tabs.peek().iter().find(|t| t.id == id).map(|t| (t.conn, t.table.database.clone())));
        from_tab.or_else(|| self.selected_db.peek().clone()).filter(|(conn, _)| sessions.contains_key(conn))
    }

    /// Ctrl+T: a new query on [`Self::current_db`]: a SQL tab, the Redis console or a
    /// MongoDB query tab, by engine.
    pub fn new_query(self) {
        let Some((conn, db)) = self.current_db() else { return };
        let Some(engine) = self.sessions.peek().get(&conn).map(|s| s.config.engine) else { return };
        match engine {
            Engine::Redis => self.open_tool(conn, db, Tool::RedisConsole),
            Engine::Mongo => self.open_tool(conn, db, Tool::MongoQuery),
            _ => self.open_query(conn, db, String::new()),
        }
    }

    /// Close a tab, dropping any unsaved edits. The active tab passes to its
    /// right-hand neighbour, else its left.
    pub fn discard_tab(self, id: u64) {
        self.discard_tabs(&[id]);
    }

    /// [`Self::discard_tab`] for several tabs, remembering them with one write to disk.
    pub fn discard_tabs(mut self, ids: &[u64]) {
        let mut closed = Vec::new();
        for &id in ids {
            self.dirty_tabs.write().remove(&id);
            let Some(i) = self.tabs.peek().iter().position(|t| t.id == id) else { continue };
            let tab = self.tabs.write().remove(i);
            let text = self.query_texts.write().remove(&id);
            closed.extend(closed_tab(tab, text));
            if *self.active_tab.peek() == Some(id) {
                let tabs = self.tabs.peek();
                let next = tabs.get(i).or_else(|| tabs.last()).map(|t| t.id);
                drop(tabs);
                self.active_tab.set(next);
            }
        }
        if !closed.is_empty() {
            self.update(|d| closed.into_iter().for_each(|t| d.remember_closed(t)));
        }
    }

    /// Show the tab `step` places to the right (negative: left) of the active one, wrapping.
    pub fn cycle_tab(mut self, step: isize) {
        let tabs = self.tabs.peek();
        if tabs.is_empty() {
            return;
        }
        let at = self.active_tab.peek().and_then(|id| tabs.iter().position(|t| t.id == id)).unwrap_or(0);
        let next = tabs[(at as isize + step).rem_euclid(tabs.len() as isize) as usize].id;
        drop(tabs);
        self.active_tab.set(Some(next));
        self.form_open.set(false);
    }

    /// Reopen the closed tab at `index` in the closed-tab history (0: the last closed),
    /// connecting first if its connection isn't open. Entries whose connection was deleted
    /// are dropped and the next one is tried.
    pub fn reopen_closed(self, index: usize) {
        loop {
            let Some(tab) = self.data.peek().closed_tabs.get(index).cloned() else { return };
            let Some(config) = self.data.peek().connections.iter().find(|c| c.id == tab.conn).cloned() else {
                self.update(|d| {
                    d.closed_tabs.remove(index);
                });
                continue;
            };
            // Forgotten only once it's open again, so a failed connect keeps it.
            let reopen = move |tab: ClosedTab| {
                self.update(|d| d.closed_tabs.retain(|t| *t != tab));
                self.open_closed(tab);
            };
            if self.sessions.peek().contains_key(&tab.conn) {
                reopen(tab);
            } else {
                // In the root scope: the caller (e.g. the palette) may unmount first.
                dioxus::dioxus_core::spawn_forever(async move {
                    if self.connect(config).await.is_ok() {
                        reopen(tab);
                    }
                });
            }
            return;
        }
    }

    /// Open a remembered tab on its (open) connection.
    fn open_closed(mut self, tab: ClosedTab) {
        let ClosedTab { conn, kind, table, sql, saved, filter } = tab;
        match kind {
            ClosedKind::Table if filter.is_empty() => self.open_tab(conn, table, false),
            ClosedKind::Table => self.open_filtered(conn, table, filter),
            ClosedKind::Structure => self.open_tab(conn, table, true),
            ClosedKind::Compare => self.open_compare(conn, table.database),
            ClosedKind::Tool(tool) if tool.is_object() => self.open_object(conn, table.database, table.name, tool),
            ClosedKind::Tool(tool) => self.open_tool(conn, table.database, tool),
            ClosedKind::Query => {
                // A saved query that's open already: just switch to it.
                let saved = saved.filter(|s| self.data.peek().queries.iter().any(|q| q.id == *s));
                let open = saved.and_then(|s| self.tabs.peek().iter().find(|t| t.saved == Some(s)).map(|t| t.id));
                let id = open.unwrap_or_else(|| {
                    let id = self.tabs.peek().iter().map(|t| t.id).max().unwrap_or(0) + 1;
                    let table = TableRef { schema: None, name: String::new(), ..table };
                    let query = Some(sql.unwrap_or_default());
                    self.tabs.write().push(Tab { id, conn, table, query, structure: false, json: None, saved, filter: Vec::new(), compare: false, tool: None });
                    id
                });
                self.active_tab.set(Some(id));
                self.form_open.set(false);
            }
        }
    }

    /// Reopen the tabs that were open when the app last ran, connecting first (all at
    /// once) to whatever they need. Tabs whose connection was deleted are dropped; those
    /// whose connection fails are returned, to keep remembering them for next time.
    pub async fn restore_open_tabs(mut self) -> Vec<ClosedTab> {
        let (tabs, active) = {
            let data = self.data.peek();
            if !data.prefs.restore_tabs {
                return Vec::new();
            }
            (data.open_tabs.clone(), data.active_open)
        };
        let mut conns: Vec<ConnConfig> = Vec::new();
        for tab in &tabs {
            if conns.iter().any(|c| c.id == tab.conn) {
                continue;
            }
            if let Some(c) = self.data.peek().connections.iter().find(|c| c.id == tab.conn) {
                conns.push(c.clone());
            }
        }
        futures_util::future::join_all(conns.into_iter().map(|c| self.connect(c))).await;
        let mut active_id = None;
        let mut pending = Vec::new();
        // Reopening isn't opening anew: keep the recent objects in the order they were.
        let recent = self.data.peek().recent.clone();
        for (i, tab) in tabs.into_iter().enumerate() {
            if !self.sessions.peek().contains_key(&tab.conn) {
                if self.data.peek().connections.iter().any(|c| c.id == tab.conn) {
                    pending.push(tab);
                }
                continue;
            }
            self.open_closed(tab);
            if Some(i) == active {
                active_id = *self.active_tab.peek();
            }
        }
        if active_id.is_some() {
            self.active_tab.set(active_id);
        }
        self.update(|d| d.recent = recent);
        pending
    }

    /// Write the open tabs to disk now (before a restart).
    pub fn save_open_tabs(self) {
        let now = self.open_snapshot();
        self.update(|d| {
            // Keep tabs remembered for connections that aren't open (see the snapshot loop).
            let sessions = self.sessions.peek();
            let keep: Vec<ClosedTab> = d.open_tabs.iter().filter(|t| !sessions.contains_key(&t.conn)).cloned().collect();
            (d.open_tabs, d.active_open) = now;
            d.open_tabs.extend(keep);
        });
    }

    /// The open tabs as [`Data::open_tabs`] keeps them, and the active one's place among them.
    fn open_snapshot(self) -> (Vec<ClosedTab>, Option<usize>) {
        let texts = self.query_texts.peek();
        let active = *self.active_tab.peek();
        let mut out = Vec::new();
        let mut at = None;
        for tab in self.tabs.peek().iter() {
            let id = tab.id;
            if let Some(t) = closed_tab(tab.clone(), texts.get(&id).cloned()) {
                if Some(id) == active {
                    at = Some(out.len());
                }
                out.push(t);
            }
        }
        (out, at)
    }

    /// Close a connection and forget whatever was open from it.
    pub fn disconnect(mut self, id: u64) {
        let Some(session) = self.sessions.write().remove(&id) else { return };
        if self.selected_db.peek().as_ref().is_some_and(|(c, _)| *c == id) {
            self.selected_db.set(None);
        }
        let closing: Vec<u64> = self.tabs.peek().iter().filter(|t| t.conn == id).map(|t| t.id).collect();
        self.discard_tabs(&closing);
        if *self.focused.peek() == Some(id) {
            self.focused.set(None);
        }
        // Redis and MongoDB clients close when the last handle drops.
        if let Some(pool) = session.sql() {
            spawn(async move { pool.close().await });
        }
    }
}

/// What to remember of a closed tab; JSON value tabs aren't kept. `text`: a query tab's
/// current SQL.
fn closed_tab(tab: Tab, text: Option<String>) -> Option<ClosedTab> {
    if tab.json.is_some() {
        return None;
    }
    let kind = if tab.query.is_some() {
        ClosedKind::Query
    } else if let Some(tool) = tab.tool {
        ClosedKind::Tool(tool)
    } else if tab.compare {
        ClosedKind::Compare
    } else if tab.structure {
        ClosedKind::Structure
    } else {
        ClosedKind::Table
    };
    let sql = if kind == ClosedKind::Query { text.or(tab.query) } else { None };
    Some(ClosedTab { conn: tab.conn, kind, table: tab.table, sql, saved: tab.saved, filter: tab.filter })
}

/// App-wide shortcuts, listened for on the whole document so they work whatever has focus.
/// Ctrl/Cmd+F: focus the column search of the active table or query-result tab,
///   opening its columns panel first if collapsed. (The SQL editor keeps Ctrl+F for find.)
/// Ctrl/Cmd+P: focus the table search (connection search if no database is picked),
///   expanding its pane first if collapsed.
/// Ctrl/Cmd+B: sent to Rust to hide or show the sidebar.
/// Ctrl/Cmd+W: sent to Rust to close the active tab.
/// Ctrl/Cmd+Shift+T: sent to Rust to reopen the last closed tab.
/// Ctrl/Cmd+T: sent to Rust to open a new query (`AppState::new_query`).
/// Ctrl/Cmd+Shift+W: sent to Rust to close every tab (`AppState::close_all_tabs`).
/// Ctrl/Cmd+Shift+/: sent to Rust to show the keyboard shortcuts (Preferences, Shortcuts tab).
/// Ctrl/Cmd+S: sent to Rust to save the active structure tab.
/// Ctrl/Cmd+Shift+P or F1: sent to Rust to open the command palette.
const SHORTCUTS: &str = r#"
// Pop-up menus open at the pointer; nudge them back inside the window (narrow phone screens).
if (!window.__nidoranFit) {
  window.__nidoranFit = true;
  const fit = (m) => {
    if (!m.isConnected || getComputedStyle(m).position !== 'fixed') return;
    const r = m.getBoundingClientRect();
    if (!r.width) return;
    const k = r.width / (m.offsetWidth || r.width); // CSS zoom
    let dx = 0, dy = 0;
    if (r.right > innerWidth - 4) dx = innerWidth - 4 - r.right;
    if (r.left + dx < 4) dx = 4 - r.left;
    if (r.bottom > innerHeight - 4) dy = innerHeight - 4 - r.bottom;
    if (r.top + dy < 4) dy = 4 - r.top;
    const s = getComputedStyle(m);
    if (dx) m.style.left = (parseFloat(s.left) + dx / k) + 'px';
    if (dy) m.style.top = (parseFloat(s.top) + dy / k) + 'px';
  };
  new MutationObserver((muts) => {
    for (const mu of muts) for (const n of mu.addedNodes) {
      if (n.nodeType === 1 && n.matches('.menu, .swatches')) requestAnimationFrame(() => fit(n));
    }
  }).observe(document.body, { childList: true, subtree: true });
}
if (!window.__nidoranKeys) {
window.__nidoranKeys = true;
// A dialog is open: tab shortcuts (Ctrl+W, Ctrl+Shift+W, Ctrl+T) leave the tabs behind it alone.
const dialogOpen = () => !!document.querySelector('.modal, .json-dialog, .palette');
document.addEventListener('keydown', (e) => {
  // Objects pane: Down from the search box goes to the first match, then Up/Down move
  // between the listed items (Enter opens one); Up from the first goes back to the search.
  if ((e.key === 'ArrowDown' || e.key === 'ArrowUp') && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
    const pane = e.target.closest && e.target.closest('.objects-pane');
    if (pane) {
      const items = [...pane.querySelectorAll('.pane-body [tabindex="0"]')].filter((el) => el.offsetParent !== null);
      const search = pane.querySelector('.pane-top input[type=search]');
      const at = items.indexOf(e.target);
      let next = null;
      if (e.target === search) next = e.key === 'ArrowDown' ? items[0] : null;
      else if (at >= 0) next = e.key === 'ArrowDown' ? items[at + 1] : (at === 0 ? search : items[at - 1]);
      if (next) {
        e.preventDefault();
        next.focus();
        next.scrollIntoView({ block: 'nearest' });
      }
      if (e.target === search || at >= 0) return;
    }
  }
  if (e.key === 'F1' && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
    e.preventDefault();
    dioxus.send('palette');
    return;
  }
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
  const key = e.key.toLowerCase();
  if (key === 'tab') {
    e.preventDefault();
    e.stopPropagation();
    if (!dialogOpen()) dioxus.send(e.shiftKey ? 'prev-tab' : 'next-tab');
    return;
  }
  if (e.shiftKey && key === 'p') {
    e.preventDefault();
    dioxus.send('palette');
    return;
  }
  // Undo/redo of grid changes. In text fields the browser's own text undo applies.
  if (key === 'z' || key === 'y') {
    const t = e.target;
    const typing = t && t.closest && t.closest('input, textarea, select, [contenteditable=""], [contenteditable=true]');
    if (typing) return;
    e.preventDefault();
    dioxus.send(key === 'y' || e.shiftKey ? 'redo' : 'undo');
    return;
  }
  if (e.shiftKey && key === 't') {
    e.preventDefault();
    dioxus.send('reopen-tab');
    return;
  }
  if (e.shiftKey && key === 'w') {
    e.preventDefault();
    if (!dialogOpen()) dioxus.send('close-all');
    return;
  }
  if (e.shiftKey && (key === '?' || key === '/')) {
    e.preventDefault();
    dioxus.send('shortcuts');
    return;
  }
  if (e.shiftKey) return;
  // Pickers (finder.rs). Not over other dialogs, except the pickers themselves (the same
  // key again closes them, the other key switches).
  const picker = document.querySelector('.palette');
  const blocked = dialogOpen() && !picker;
  if (key === 'f') {
    e.preventDefault();
    if (blocked) return;
    if (picker && picker.classList.contains('finder-columns')) { dioxus.send('find-column:'); return; }
    // The grid on screen: the one holding the focus, else the first visible one.
    const panels = [...document.querySelectorAll('.main .col-panel[data-panel]')].filter((p) => p.getClientRects().length);
    const panel = panels.find((p) => p.parentElement && p.parentElement.contains(document.activeElement)) || panels[0];
    if (!panel) return;
    dioxus.send('find-column:' + JSON.stringify({ panel: Number(panel.dataset.panel), columns: JSON.parse(panel.dataset.columns || '[]') }));
  } else if (key === 'p') {
    e.preventDefault();
    if (!blocked) dioxus.send('find-table');
  } else if (key === '\\') {
    e.preventDefault();
    if (!dialogOpen()) dioxus.send('toggle-split');
  } else if (key === 'b') {
    e.preventDefault();
    dioxus.send('toggle-sidebar');
  } else if (key === 'w') {
    e.preventDefault();
    if (!dialogOpen()) dioxus.send('close-tab');
  } else if (key === 't') {
    e.preventDefault();
    if (!dialogOpen()) dioxus.send('new-query');
  } else if (key === 's') {
    e.preventDefault();
    dioxus.send('save');
  }
});
}
"#;

/// GNOME's text scaling factor. The system WebKitGTK multiplies the page zoom by it, but the
/// AppImage's bundled GTK doesn't see the setting, so the same build looked bigger when run
/// locally. Dividing it out makes every build the same size; the Text size preference replaces it.
#[cfg(feature = "desktop")]
fn system_text_scale() -> f64 {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::ObjectExt;
        let dpi = gtk::Settings::default().map_or(0, |s| s.property::<i32>("gtk-xft-dpi"));
        if dpi > 0 {
            return f64::from(dpi) / 1024.0 / 96.0;
        }
    }
    1.0
}

/// The window is undecorated (see the desktop launcher); this is its title bar: a drag
/// area (double-click maximizes) and minimize / maximize / close in the theme's colours.
#[component]
fn TitleBar() -> Element {
    #[cfg(feature = "desktop")]
    {
        use dioxus::desktop::window;
        use dioxus_free_icons::icons::ld_icons::{LdCopy, LdMinus, LdSquare, LdX};
        // Tracked here: maximizing through the window manager isn't seen until the next click.
        let mut maximized = use_signal(|| window().is_maximized());
        let mut last_press = use_signal(|| None::<std::time::Instant>);
        let state = use_context::<AppState>();
        // The skins draw the title as a status line.
        let phosphor = state.data.read().prefs.skin() != crate::prefs::Skin::Plain;
        let links = state.sessions.read().len();
        let mut toggle = move || {
            let next = !window().is_maximized();
            window().set_maximized(next);
            maximized.set(next);
        };
        rsx! {
            header {
                class: "titlebar",
                // A drag grabs the pointer, so no dblclick event follows; spot the second
                // press of a double-click here instead.
                onmousedown: move |e| {
                    if e.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary) {
                        return;
                    }
                    let now = std::time::Instant::now();
                    let double = last_press()
                        .is_some_and(|t| now.duration_since(t).as_millis() < 400);
                    last_press.set(if double { None } else { Some(now) });
                    if double {
                        toggle();
                    } else {
                        window().drag();
                    }
                },
                if phosphor {
                    span { class: "titlebar-title",
                        span { class: "tb-name", "NIDORAN" }
                        span { class: "tb-ver", "v{env!(\"CARGO_PKG_VERSION\")}" }
                        span { class: "tb-rule" }
                        span { class: if links > 0 { "tb-links on" } else { "tb-links" },
                            "{links} LINK"
                            if links != 1 {
                                "S"
                            }
                        }
                        span { class: "tb-ok", "SYS OK" }
                    }
                } else {
                    span { class: "titlebar-title", "Nidoran" }
                }
                div {
                    class: "window-controls",
                    onmousedown: move |e| e.stop_propagation(),
                    button {
                        class: "window-btn",
                        title: "Minimize",
                        onclick: move |_| window().set_minimized(true),
                        Icon { icon: LdMinus }
                    }
                    button {
                        class: "window-btn",
                        title: if maximized() { "Restore" } else { "Maximize" },
                        onclick: move |_| toggle(),
                        if maximized() {
                            Icon { icon: LdCopy }
                        } else {
                            Icon { icon: LdSquare }
                        }
                    }
                    button {
                        class: "window-btn close",
                        title: "Close",
                        onclick: move |_| window().close(),
                        Icon { icon: LdX }
                    }
                }
            }
        }
    }
    #[cfg(not(feature = "desktop"))]
    rsx! {}
}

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
        let mut data = store::load();
        data.prefs.system_dark = crate::prefs::system_dark_at_start();
        AppState {
            draft: Signal::new(ConnConfig::default()),
            editing: Signal::new(None),
            // First run: nothing saved yet, so start on the form.
            form_open: Signal::new(data.connections.is_empty()),
            data: Signal::new(data),
            save_error: Signal::new(store::load_error()),
            sessions: Signal::new(HashMap::new()),
            connecting: Signal::new(HashSet::new()),
            connect_errors: Signal::new(HashMap::new()),
            focused: Signal::new(None),
            selected_db: Signal::new(None),
            tabs: Signal::new(Vec::new()),
            active_tab: Signal::new(None),
            // Collapsed until asked for (the columns button in the tab header, or Ctrl+L / Ctrl+F).
            columns_panel_open: Signal::new(false),
            cards: Signal::new(false),
            save_request: Signal::new(0),
            undo_request: Signal::new(0),
            redo_request: Signal::new(0),
            json_modal: Signal::new(None),
            dirty_tabs: Signal::new(HashSet::new()),
            closing: Signal::new(None),
            sidebar_hidden: Signal::new(false),
            query_log: Signal::new(querylog::load()),
            palette_open: Signal::new(false),
            table_finder: Signal::new(false),
            column_finder: Signal::new(None),
            column_request: Signal::new(None),
            export_open: Signal::new(false),
            import_open: Signal::new(false),
            log_open: Signal::new(false),
            history_open: Signal::new(false),
            prefs_open: Signal::new(false),
            prefs_tab: Signal::new(crate::prefs::PrefsTab::Theme),
            query_texts: Signal::new(HashMap::new()),
            split: Signal::new(None),
        }
    });
    // Keep the split in step: a tab picked in the tab bar takes the place of the pane that
    // was active (`split_right`: the right one); a closed tab ends the split.
    let mut split_right = use_signal(|| false);
    use_effect(move || {
        let active = (state.active_tab)();
        let ids: Vec<u64> = state.tabs.read().iter().map(|t| t.id).collect();
        let mut split = state.split;
        let Some((l, r)) = *split.peek() else { return };
        if !ids.contains(&l) || !ids.contains(&r) {
            split.set(None);
            return;
        }
        match active {
            Some(a) if a == l => split_right.set(false),
            Some(a) if a == r => split_right.set(true),
            Some(a) if *split_right.peek() => split.set(Some((l, a))),
            Some(a) => split.set(Some((a, r))),
            None => split.set(None),
        }
    });
    // Styles are sized in px for a compact look; on desktop the whole page is scaled up a
    // notch, times the user's text size. (Other platforms scale with CSS, see `Prefs::css`.)
    // Prefs on their own, so App re-renders when they change, not on every save.
    let prefs = use_memo(move || state.data.read().prefs.clone());
    crate::prefs::use_system_dark();
    #[cfg(feature = "desktop")]
    use_effect(move || {
        let size = prefs.read().text_size();
        let _ = dioxus::desktop::window().webview.zoom(1.15 * f64::from(size) / 100.0 / system_text_scale());
    });
    // The webview's own background, seen while WebKit redraws (e.g. on switching back to
    // the window): the theme's, not white.
    #[cfg(feature = "desktop")]
    use_effect(move || {
        let (r, g, b, a) = prefs.read().background_rgba();
        let _ = dioxus::desktop::window().webview.set_background_color((r, g, b, a));
    });
    #[cfg(feature = "desktop")]
    crate::winstate::use_window_state();
    let theme_css = prefs.read().css();
    let skin = prefs.read().skin();
    let phosphor = skin == crate::prefs::Skin::Phosphor;
    let font_faces = use_hook(|| {
        format!(
            "@font-face {{ font-family: 'Inter'; src: url('{INTER_FONT}') format('woff2'); font-weight: 100 900; font-display: swap; }}\n\
             @font-face {{ font-family: 'JetBrains Mono'; src: url('{MONO_FONT}') format('woff2'); font-weight: 100 800; font-display: swap; }}\n\
             @font-face {{ font-family: 'VT323'; src: url('{CRT_FONT}') format('woff2'); font-display: swap; }}"
        )
    });
    let show_table = !(state.form_open)() && state.active_tab.read().is_some();
    let split_pair = (state.split)();
    let active_now = (state.active_tab)();
    let pane_shown = move |id: u64| active_now == Some(id) || split_pair.is_some_and(|(l, r)| l == id || r == id);
    let focused = state.focused.read().filter(|id| state.sessions.read().contains_key(id));

    // Reopen last time's tabs, then keep the saved list in step with the tab bar: checked
    // every two seconds; written at once when tabs open, close or move, but only every
    // ten seconds while just query text changes, since each write rewrites the whole file.
    use_future(move || async move {
        // Tabs whose connection failed at startup stay remembered until it opens (or is
        // deleted), so a server that's down for one start doesn't lose them.
        let mut pending = state.restore_open_tabs().await;
        let mut written = std::time::Instant::now();
        loop {
            {
                let (sessions, data) = (state.sessions.peek(), state.data.peek());
                pending.retain(|t| !sessions.contains_key(&t.conn) && data.connections.iter().any(|c| c.id == t.conn));
            }
            let mut now = state.open_snapshot();
            now.0.extend(pending.iter().cloned());
            let saved = {
                let d = state.data.peek();
                (d.open_tabs.clone(), d.active_open)
            };
            let shape = |tabs: &[ClosedTab]| -> Vec<ClosedTab> { tabs.iter().map(|t| ClosedTab { sql: None, ..t.clone() }).collect() };
            let moved = now.1 != saved.1 || shape(&now.0) != shape(&saved.0);
            if now != saved && (moved || written.elapsed() >= std::time::Duration::from_secs(10)) {
                state.save_open_snapshot(now).await;
                written = std::time::Instant::now();
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
    use_future(move || async move {
        // Phones start with rows as cards.
        let narrow = document::eval("return matchMedia('(max-width: 640px)').matches").await;
        if narrow.ok().and_then(|v| v.as_bool()) == Some(true) {
            let mut cards = state.cards;
            cards.set(true);
        }
        let mut keys = document::eval(SHORTCUTS);
        while let Ok(command) = keys.recv::<String>().await {
            if command == "save" {
                let mut request = state.save_request;
                *request.write() += 1;
                continue;
            }
            if command == "palette" {
                let mut open = state.palette_open;
                open.toggle();
                continue;
            }
            // One picker at a time; the same shortcut again closes it.
            if command == "find-table" {
                let (mut tables, mut columns, mut palette) = (state.table_finder, state.column_finder, state.palette_open);
                columns.set(None);
                palette.set(false);
                tables.toggle();
                continue;
            }
            if let Some(json) = command.strip_prefix("find-column:") {
                let (mut tables, mut columns, mut palette) = (state.table_finder, state.column_finder, state.palette_open);
                let was_open = columns.peek().is_some();
                tables.set(false);
                palette.set(false);
                columns.set(if was_open { None } else { serde_json::from_str(json).ok() });
                continue;
            }
            if command == "toggle-split" {
                state.toggle_split();
                continue;
            }
            if command == "toggle-sidebar" {
                let mut hidden = state.sidebar_hidden;
                hidden.toggle();
                continue;
            }
            if command == "next-tab" || command == "prev-tab" {
                if !*state.form_open.peek() {
                    state.cycle_tab(if command == "next-tab" { 1 } else { -1 });
                }
                continue;
            }
            if command == "reopen-tab" {
                state.reopen_closed(0);
                continue;
            }
            if command == "new-query" {
                state.new_query();
                continue;
            }
            if command == "close-all" {
                if !*state.form_open.peek() {
                    state.close_all_tabs();
                }
                continue;
            }
            if command == "shortcuts" {
                state.show_shortcuts();
                continue;
            }
            if command == "undo" || command == "redo" {
                let mut request = if command == "undo" { state.undo_request } else { state.redo_request };
                *request.write() += 1;
                continue;
            }
            let tab = *state.active_tab.peek();
            if let ("close-tab", Some(id), false) = (command.as_str(), tab, *state.form_open.peek()) {
                state.close_tab(id);
            }
        }
    });

    // Starts at the saved width; saved again when a drag, reset or arrow-key step ends.
    let mut sidebar_width = use_signal(|| match state.data.peek().prefs.sidebar_width {
        w if w > 0.0 => clamp_sidebar(w),
        _ => SIDEBAR_DEFAULT,
    });
    let mut resizing = use_signal(|| false);
    let save_width = move || {
        let width = sidebar_width();
        if state.data.peek().prefs.sidebar_width != width {
            state.update(|d| d.prefs.sidebar_width = width);
        }
    };
    let mut stop_resizing = move || {
        if resizing() {
            resizing.set(false);
            save_width();
        }
    };

    // Phones: the sidebar is a drawer (see the narrow-screen CSS). It starts open unless the
    // connection form is showing, and closes when a tab or the form opens.
    let mut drawer = use_signal(|| !*state.form_open.peek());
    let mut shown = use_signal(|| (*state.active_tab.peek(), *state.form_open.peek()));
    use_effect(move || {
        let now = ((state.active_tab)(), (state.form_open)());
        if now != *shown.peek() {
            shown.set(now);
            drawer.set(false);
        }
    });
    let shell_class = match (resizing(), drawer()) {
        (true, _) => "shell resizing",
        (false, true) => "shell drawer-open",
        (false, false) => "shell",
    };
    let shell_class = if (state.sidebar_hidden)() { format!("{shell_class} sidebar-hidden") } else { shell_class.to_string() };
    let bar_title = state
        .active_tab
        .read()
        .and_then(|id| state.tabs.read().iter().find(|t| t.id == id).map(|t| t.table.display.clone()))
        .unwrap_or_else(|| "Nidoran".into());

    rsx! {
        document::Title { "Nidoran" }
        JsonModal {}
        CloseConfirm {}
        if (state.export_open)() {
            ExportDialog { open: state.export_open }
        }
        if (state.history_open)() {
            HistoryDialog {
                conn: None,
                on_pick: move |h: store::HistoryEntry| {
                    let mut open = state.history_open;
                    open.set(false);
                    state.open_query_on(h.conn, h.database, h.sql);
                },
                on_close: move |_| {
                    let mut open = state.history_open;
                    open.set(false);
                },
            }
        }
        if (state.log_open)() {
            QueryLogDialog { open: state.log_open }
        }
        if (state.prefs_open)() {
            PrefsDialog { open: state.prefs_open }
        }
        if (state.import_open)() {
            ImportConfigDialog { open: state.import_open }
        }
        // Last, so it shows above any open dialog.
        if (state.palette_open)() {
            CommandPalette {}
        }
        if (state.table_finder)() {
            crate::finder::TableFinder {}
        }
        if let Some(finder) = (state.column_finder)() {
            crate::finder::ColumnFinderDialog { finder }
        }
        document::Stylesheet { href: APP_CSS }
        // Declared here, not in app.css, because only rsx can resolve the bundled asset path.
        // One text node: `Style` takes a single text child (more fail to render, and the
        // fonts never load), and its props mustn't change, so the text is made once.
        document::Style { "{font_faces}" }
        // The user's theme; comes after app.css so its `:root` wins.
        style { {theme_css} }
        if phosphor {
            style { {PHOSPHOR_CSS} }
            BootScreen {}
        }
        if skin == crate::prefs::Skin::Instrument {
            style { {INSTRUMENT_CSS} }
            if prefs.read().light() {
                style { {INSTRUMENT_LIGHT_CSS} }
            }
        }
        TitleBar {}
        div {
            class: shell_class,
            style: "--sidebar-w: {sidebar_width}px",
            onmousemove: move |e| {
                if resizing() {
                    sidebar_width.set(clamp_sidebar(e.client_coordinates().x));
                }
            },
            onmouseup: move |_| stop_resizing(),
            onmouseleave: move |_| stop_resizing(),
            // Narrow screens only (hidden by CSS elsewhere): opens the sidebar drawer.
            div { class: "mobile-bar",
                button {
                    class: "icon-btn",
                    title: "Connections and tables",
                    onclick: move |_| drawer.set(true),
                    Icon { icon: LdMenu }
                }
                span { class: "mobile-title", "{bar_title}" }
                button {
                    class: "icon-btn",
                    title: "Commands",
                    onclick: move |_| {
                        let mut open = state.palette_open;
                        open.set(true);
                    },
                    Icon { icon: LdCommand }
                }
            }
            div { class: "drawer-backdrop", onclick: move |_| drawer.set(false) }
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
                ondoubleclick: move |_| {
                    sidebar_width.set(SIDEBAR_DEFAULT);
                    save_width();
                },
                onkeydown: move |e| {
                    let step = match e.key() {
                        Key::ArrowLeft => -16.0,
                        Key::ArrowRight => 16.0,
                        _ => return,
                    };
                    sidebar_width.set(clamp_sidebar(sidebar_width() + step));
                    save_width();
                },
            }
            main { class: if show_table { "main flush" } else { "main" },
                if (state.form_open)() {
                    ConnectionForm {}
                } else if show_table {
                    TabBar {}
                    div {
                        class: "tab-panes",
                        class: if split_pair.is_some() { "split" },
                        for tab in state.tabs.read().iter().cloned() {
                            div {
                                key: "{tab.id}",
                                class: "tab-pane",
                                class: if split_pair.is_some_and(|(_, r)| r == tab.id) { "right" },
                                class: if split_pair.is_some() && (state.active_tab)() == Some(tab.id) { "focused" },
                                hidden: !pane_shown(tab.id),
                                // In a split, clicking into a pane makes its tab the active one.
                                onmousedown: move |_| {
                                    let mut active = state.active_tab;
                                    if state.split.peek().is_some() && *active.peek() != Some(tab.id) {
                                        active.set(Some(tab.id));
                                    }
                                },
                                if let Some(text) = tab.json {
                                    JsonTab {
                                        key: "{tab.id}",
                                        doc: JsonDoc {
                                            error: None,
                                            conn: tab.conn,
                                            database: tab.table.database,
                                            title: tab.table.display,
                                            text,
                                            on_save: None,
                                        },
                                        visible: pane_shown(tab.id),
                                    }
                                } else if let Some(initial) = tab.query {
                                    QueryView {
                                        key: "{tab.id}",
                                        id: tab.id,
                                        conn: tab.conn,
                                        database: tab.table.database,
                                        initial,
                                        visible: pane_shown(tab.id),
                                    }
                                } else if let Some(tool) = tab.tool {
                                    match tool {
                                        Tool::Activity => rsx! {
                                            ActivityView {
                                                key: "{tab.id}",
                                                id: tab.id,
                                                conn: tab.conn,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::Search => rsx! {
                                            SearchView {
                                                key: "{tab.id}",
                                                conn: tab.conn,
                                                database: tab.table.database,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::DataCompare => rsx! {
                                            DataCompareView {
                                                key: "{tab.id}",
                                                conn: tab.conn,
                                                database: tab.table.database,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::Health => rsx! {
                                            HealthView {
                                                key: "{tab.id}",
                                                conn: tab.conn,
                                                database: tab.table.database,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::RedisKey => rsx! {
                                            crate::redisview::RedisKeyView {
                                                key: "{tab.id}",
                                                id: tab.id,
                                                conn: tab.conn,
                                                db: tab.table.database,
                                                name: tab.table.name,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::RedisConsole => rsx! {
                                            crate::redisview::RedisConsole {
                                                key: "{tab.id}",
                                                conn: tab.conn,
                                                db: tab.table.database,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::MongoCollection => rsx! {
                                            crate::mongoview::MongoCollectionView {
                                                key: "{tab.id}",
                                                id: tab.id,
                                                conn: tab.conn,
                                                db: tab.table.database,
                                                coll: tab.table.name,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::Notebook => rsx! {
                                            crate::notebook::NotebookView {
                                                key: "{tab.id}",
                                                id: tab.id,
                                                conn: tab.conn,
                                                db: tab.table.database,
                                                notebook: tab.table.name,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                        Tool::MongoQuery => rsx! {
                                            crate::mongoview::MongoQueryView {
                                                key: "{tab.id}",
                                                conn: tab.conn,
                                                db: tab.table.database,
                                                visible: pane_shown(tab.id),
                                            }
                                        },
                                    }
                                } else if tab.compare {
                                    CompareView {
                                        key: "{tab.id}",
                                        conn: tab.conn,
                                        database: tab.table.database,
                                        visible: pane_shown(tab.id),
                                    }
                                } else if tab.structure {
                                    StructureView {
                                        key: "{tab.id}",
                                        id: tab.id,
                                        conn: tab.conn,
                                        table: tab.table,
                                        visible: pane_shown(tab.id),
                                    }
                                } else {
                                    TableView {
                                        key: "{tab.id}",
                                        id: tab.id,
                                        conn: tab.conn,
                                        table: tab.table,
                                        filter: tab.filter,
                                        visible: pane_shown(tab.id),
                                    }
                                }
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

/// Asks before closing a tab with unsaved edits.
#[component]
fn CloseConfirm() -> Element {
    let state = use_context::<AppState>();
    let mut closing = state.closing;
    let Some(id) = closing() else { return rsx! {} };
    let name = state.tabs.read().iter().find(|t| t.id == id).map(|t| t.table.display.clone()).unwrap_or_default();
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| closing.set(None) }
        div {
            class: "modal confirm",
            role: "alertdialog",
            aria_label: "Unsaved changes",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    closing.set(None);
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Close \"{name}\"?" }
            }
            p { class: "muted", "It has unsaved changes. Closing the tab discards them." }
            div { class: "actions",
                button { class: "btn", onclick: move |_| closing.set(None), "Keep open" }
                button {
                    class: "btn btn-danger",
                    onclick: move |_| {
                        closing.set(None);
                        state.discard_tab(id);
                    },
                    Icon { icon: LdTrash2 }
                    "Discard and close"
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum FormTab {
    General,
    Ssh,
    Ssl,
}

/// SSH tunnel settings of the connection being edited.
#[component]
fn SshForm(draft: Signal<ConnConfig>) -> Element {
    let ssh = draft.read().ssh.clone();
    let off = !ssh.enabled;
    rsx! {
        label { class: "check",
            input {
                r#type: "checkbox",
                checked: ssh.enabled,
                onchange: move |e| draft.write().ssh.enabled = e.checked(),
            }
            "Use SSH tunnel"
        }
        p { class: "hint",
            "The database host and port (General tab) are reached from the SSH server, so \"localhost\" there means the SSH server itself."
        }
        fieldset { class: "fields", disabled: off,
            div { class: "row",
                Field {
                    label: "SSH host",
                    class: "grow",
                    value: ssh.host.clone(),
                    oninput: move |v| draft.write().ssh.host = v,
                }
                Field {
                    label: "Port",
                    class: "port",
                    value: ssh.port.clone(),
                    oninput: move |v| draft.write().ssh.port = v,
                }
            }
            Field {
                label: "Bastion host (jump host)",
                placeholder: "Optional: host or host:port, same login as the SSH host",
                value: ssh.bastion.clone(),
                oninput: move |v| draft.write().ssh.bastion = v,
            }
            label { class: "field",
                span { class: "field-label", "SSH authentication" }
                select {
                    onchange: move |e| {
                        draft.write().ssh.auth = match e.value().as_str() {
                            "key" => SshAuth::Key,
                            "agent" => SshAuth::Agent,
                            _ => SshAuth::Password,
                        };
                    },
                    option {
                        value: "password",
                        selected: ssh.auth == SshAuth::Password,
                        "Username & password"
                    }
                    option { value: "key", selected: ssh.auth == SshAuth::Key, "Private key file" }
                    option { value: "agent", selected: ssh.auth == SshAuth::Agent, "SSH agent" }
                }
            }
            div { class: "row",
                Field {
                    label: "Login",
                    class: "grow",
                    value: ssh.user.clone(),
                    oninput: move |v| draft.write().ssh.user = v,
                }
                if ssh.auth == SshAuth::Password {
                    Field {
                        label: "Password",
                        class: "grow",
                        kind: "password",
                        value: ssh.password.clone(),
                        oninput: move |v| draft.write().ssh.password = v,
                    }
                }
            }
            if ssh.auth == SshAuth::Key {
                PathField {
                    label: "Private key file",
                    placeholder: "~/.ssh/id_ed25519",
                    value: ssh.key_file.clone(),
                    oninput: move |v| draft.write().ssh.key_file = v,
                }
                Field {
                    label: "Key passphrase",
                    placeholder: "Only if the key is encrypted",
                    kind: "password",
                    value: ssh.passphrase.clone(),
                    oninput: move |v| draft.write().ssh.passphrase = v,
                }
            }
        }
    }
}

/// TLS settings of the connection being edited.
#[component]
fn SslForm(draft: Signal<ConnConfig>) -> Element {
    let ssl = draft.read().ssl.clone();
    rsx! {
        label { class: "check",
            input {
                r#type: "checkbox",
                checked: ssl.enabled,
                onchange: move |e| draft.write().ssl.enabled = e.checked(),
            }
            "Use SSL"
        }
        fieldset { class: "fields", disabled: !ssl.enabled,
            PathField {
                label: "CA certificate (optional)",
                placeholder: "PEM file",
                value: ssl.ca_cert.clone(),
                oninput: move |v| draft.write().ssl.ca_cert = v,
            }
            PathField {
                label: "Client certificate (optional)",
                placeholder: "PEM file",
                value: ssl.client_cert.clone(),
                oninput: move |v| draft.write().ssl.client_cert = v,
            }
            PathField {
                label: "Client key file (optional)",
                placeholder: "PEM file, unencrypted",
                value: ssl.client_key.clone(),
                oninput: move |v| draft.write().ssl.client_key = v,
            }
            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: ssl.verify,
                    onchange: move |e| draft.write().ssl.verify = e.checked(),
                }
                "Reject unauthorized (verify the server certificate)"
            }
        }
    }
}

/// A file path input with a Browse button where a native file picker exists.
#[component]
fn PathField(label: String, value: String, oninput: EventHandler<String>, #[props(default)] placeholder: String) -> Element {
    rsx! {
        // A div, not a label: the Browse control on Android is itself a label.
        div { class: "field",
            span { class: "field-label", "{label}" }
            div { class: "path-input",
                input {
                    value,
                    placeholder,
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    oninput: move |e| oninput.call(e.value()),
                }
                // Android: the system picker gives a content:// URI the app can read once, while
                // a typed path (say in Download) is off limits under scoped storage, so the file
                // is copied into the app's own storage and the field points there.
                if cfg!(not(feature = "desktop")) {
                    MobileBrowse { oninput }
                }
                if cfg!(feature = "desktop") {
                    button {
                        class: "btn",
                        r#type: "button",
                        onclick: move |e| {
                            // Inside a label, a click would also focus the input.
                            e.prevent_default();
                            async move {
                                if let Some(path) = pick_file().await {
                                    oninput.call(path);
                                }
                            }
                        },
                        "Browse"
                    }
                }
            }
        }
    }
}

/// Browse on Android: a real file input (the tap must open the picker itself), whose file
/// the page reads and hands over; it is saved under `files/` in the app's storage.
#[cfg(not(feature = "desktop"))]
#[component]
fn MobileBrowse(oninput: EventHandler<String>) -> Element {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let input_id = use_hook(|| format!("path-pick-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let mut error = use_signal(|| None::<String>);
    let script = crate::importwizard::READ_PICKED.replace("INPUT_ID", &format!("{input_id:?}"));
    use_future(move || {
        let script = script.clone();
        async move {
            let mut eval = document::eval(&script);
            while let Ok(picked) = eval.recv::<crate::importwizard::PickedFile>().await {
                let saved = match (picked.data, picked.error) {
                    (Some(data), _) => tokio::task::spawn_blocking(move || {
                        let dir = crate::store::dir().ok_or("No app storage found")?.join("files");
                        save_private_file(&dir, &picked.name, &data)
                    })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r),
                    (None, e) => Err(e.unwrap_or_else(|| "Could not read the file".into())),
                };
                match saved {
                    Ok(path) => {
                        error.set(None);
                        oninput.call(path);
                    }
                    Err(e) => error.set(Some(e)),
                }
            }
        }
    });
    rsx! {
        label { class: "btn file-input",
            input { id: "{input_id}", r#type: "file" }
            "Browse"
        }
        if let Some(e) = error() {
            span { class: "field-error", "{e}" }
        }
    }
}

#[cfg(feature = "desktop")]
#[component]
fn MobileBrowse(oninput: EventHandler<String>) -> Element {
    let _ = oninput;
    rsx! {}
}

/// Save a picked file (base64) into `dir`, readable by the owner only since it is usually
/// a private key. Earlier picks stay: other connections may point at them.
#[cfg(not(feature = "desktop"))]
fn save_private_file(dir: &std::path::Path, name: &str, base64_data: &str) -> Result<String, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(base64_data).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the file: {e}"))?;
    // Keep the name readable, nothing that could leave the folder, and a stamp so a pick
    // never replaces a file another connection uses.
    let safe: String = name.chars().map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c }).collect();
    let safe = if safe.trim_matches('.').is_empty() { "file".to_string() } else { safe };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let path = dir.join(format!("{stamp}-{safe}"));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path).map_err(|e| format!("Could not save the file: {e}"))?;
    std::io::Write::write_all(&mut file, &bytes).map_err(|e| format!("Could not save the file: {e}"))?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(feature = "desktop")]
async fn pick_file() -> Option<String> {
    let file = rfd::AsyncFileDialog::new().pick_file().await?;
    Some(file.path().to_string_lossy().into_owned())
}

#[cfg(not(feature = "desktop"))]
async fn pick_file() -> Option<String> {
    None
}

#[component]
fn ConnectionForm() -> Element {
    let state = use_context::<AppState>();
    let AppState { mut draft, mut editing, mut form_open, data, .. } = state;
    let mut status = use_signal(|| Status::Idle);
    let mut tab = use_signal(|| FormTab::General);
    let busy = status() == Status::Busy;
    let engine = draft.read().engine;
    let use_url = draft.read().use_url;
    let project = draft.read().project;
    let projects = data.read().projects.clone();
    let url_hint = match Engine::from_url(&draft.read().url) {
        Some(e) => format!("Detected {}", e.label()),
        None => "Supports postgres://, mysql://, sqlite:, redis://, rediss://, mongodb:// and mongodb+srv:// URLs".to_string(),
    };

    let test = move |_| async move {
        status.set(Status::Busy);
        status.set(match Backend::open(&draft()).await {
            // The tunnel stays up until the backend has closed.
            Ok((backend, version, _tunnel)) => {
                backend.close().await;
                Status::Ok(if version.is_empty() { "Connection OK".into() } else { format!("Connection OK · {version}") })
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

    // Tabs of connection `id` with unsaved edits, which reconnecting or deleting would close.
    let unsaved_tabs = move |id: u64| {
        let dirty = state.dirty_tabs.peek();
        state.tabs.peek().iter().filter(|t| t.conn == id && dirty.contains(&t.id)).count()
    };
    let delete = move |_| {
        let Some(id) = editing() else { return };
        if unsaved_tabs(id) > 0 {
            status.set(Status::Err("Save or discard the unsaved edits in this connection's tabs first".into()));
            return;
        }
        state.disconnect(id);
        state.update(|d| d.remove_connection(id));
        state.new_connection(None);
        status.set(match state.save_error.cloned() {
            None => Status::Idle,
            Some(e) => Status::Err(e),
        });
    };

    // Connecting saves first: open connections are keyed by saved id, and it keeps the
    // sidebar entry in step with what is connected. Changed params replace an open session;
    // unchanged ones keep it (and its tabs).
    let connect = move |_| async move {
        let open = editing().and_then(|id| state.sessions.peek().get(&id).map(|s| s.config.clone()));
        let changed = open.as_ref().is_some_and(|c| *c != draft());
        if let (true, Some(id)) = (changed, editing()) {
            if unsaved_tabs(id) > 0 {
                status.set(Status::Err("Save or discard the unsaved edits in this connection's tabs first: reconnecting closes them".into()));
                return;
            }
        }
        let mut id = 0;
        state.update(|d| id = d.upsert(draft()));
        draft.write().id = id;
        editing.set(Some(id));
        if let Some(e) = state.save_error.cloned() {
            status.set(Status::Err(e));
            return;
        }
        if open.is_some() && !changed {
            status.set(Status::Idle);
            form_open.set(false);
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
                p { class: "muted",
                    "Connect to a PostgreSQL, MySQL, SQLite, Redis or MongoDB database."
                }
            }
            if engine != Engine::Sqlite {
                div { class: "form-tabs", role: "tablist",
                    for (t, label, on) in [
                        (FormTab::General, "General", false),
                        (FormTab::Ssh, "SSH tunnel", draft.read().ssh.enabled),
                        (FormTab::Ssl, "SSL", draft.read().ssl.enabled),
                    ]
                    {
                        button {
                            class: if tab() == t { "form-tab active" } else { "form-tab" },
                            role: "tab",
                            onclick: move |_| tab.set(t),
                            "{label}"
                            if on {
                                span { class: "dot on", title: "Enabled" }
                            }
                        }
                    }
                }
            }
            div { class: "card",
                if engine != Engine::Sqlite && tab() == FormTab::Ssh {
                    SshForm { draft }
                } else if engine != Engine::Sqlite && tab() == FormTab::Ssl {
                    SslForm { draft }
                } else {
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
                    label { class: "field",
                        span { class: "field-label", "Safety" }
                        select {
                            title: "Production asks before every change; read-only refuses changes, on the server too",
                            onchange: move |e| {
                                let picked = Safety::ALL
                                    .into_iter()
                                    .find(|s| s.key() == e.value())
                                    .unwrap_or_default();
                                draft.write().safety = picked;
                            },
                            for s in Safety::ALL {
                                option {
                                    value: "{s.key()}",
                                    selected: draft.read().safety == s,
                                    "{s.label()}"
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
                                label: match engine {
                                    Engine::Redis => "Database number",
                                    Engine::Mongo => "Database (also used to sign in)",
                                    _ => "Database",
                                }
                                    .to_string(),
                                placeholder: match engine {
                                    Engine::Redis => "0",
                                    Engine::Mongo => "Optional, e.g. admin",
                                    _ => "Optional",
                                }
                                    .to_string(),
                                value: draft.read().database.clone(),
                                oninput: move |v| draft.write().database = v,
                            }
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
    // Password fields get an eye button that shows the value as plain text.
    let mut shown = use_signal(|| false);
    let secret = kind == "password";
    let kind = if secret && shown() { "text".to_string() } else { kind };
    rsx! {
        label { class: "field {class}",
            span { class: "field-label", "{label}" }
            div { class: if secret { "field-input secret" } else { "field-input" },
                input {
                    r#type: "{kind}",
                    value,
                    placeholder,
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    oninput: move |e| oninput.call(e.value()),
                }
                if secret {
                    button {
                        r#type: "button",
                        class: "icon-btn",
                        title: if shown() { "Hide password" } else { "Show password" },
                        onclick: move |e| {
                            e.prevent_default();
                            shown.toggle();
                        },
                        if shown() {
                            Icon { icon: LdEyeOff }
                        } else {
                            Icon { icon: LdEye }
                        }
                    }
                }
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
                p { class: "muted",
                    match s.config.engine {
                        Engine::Redis => "Pick a database in the sidebar, then a key to view its value.",
                        Engine::Mongo => {
                            "Pick a database in the sidebar, then a collection to view its documents."
                        }
                        _ => "Pick a database in the sidebar, then a table to view its rows.",
                    }
                }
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
            if state.data.read().prefs.phosphor() {
                pre { class: "banner", "aria-label": "Nidoran", "{BANNER}" }
                p { class: "banner-sub", "DATABASE TERMINAL · POSTGRES · MYSQL · SQLITE" }
            } else {
                img {
                    class: "brand-logo big",
                    src: logo(&state.data.read().prefs),
                    alt: "Nidoran",
                }
                if state.data.read().prefs.skin() == crate::prefs::Skin::Instrument {
                    p { class: "plate",
                        span { "NIDORAN" }
                        span { class: "plate-model", "DB-{env!(\"CARGO_PKG_VERSION_MINOR\")}" }
                        span { class: "plate-spec", "POSTGRES / MYSQL / SQLITE" }
                    }
                }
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
            crate::recent::RecentWork {}
        }
    }
}

/// The phosphor themes' start-up: a few seconds of POST lines that fade out (CSS only; a
/// click skips it). Mounted with the theme, so picking it again replays the boot.
#[component]
fn BootScreen() -> Element {
    let state = use_context::<AppState>();
    // Plays the first time a Phosphor theme is used (first launch, or after picking another
    // theme), not on every start: it holds the window for almost three seconds.
    let theme = use_hook(|| state.data.peek().prefs.theme_id().to_string());
    let fresh = use_hook(|| state.data.peek().prefs.booted != theme);
    let mut skipped = use_signal(move || !fresh);
    use_effect(move || {
        if fresh && state.data.peek().prefs.booted != theme {
            let theme = theme.clone();
            state.update(|d| d.prefs.booted = theme);
        }
    });
    // Gone from the page once faded, so its blinking caret stops repainting.
    use_future(move || async move {
        tokio::time::sleep(std::time::Duration::from_millis(2800)).await;
        skipped.set(true);
    });
    let lines = [
        format!("NIDORAN BIOS v{}  (C) NIDORAN SYSTEMS", env!("CARGO_PKG_VERSION")),
        "MEMORY TEST ............ 640K OK".to_string(),
        "LOADING DRIVERS: POSTGRES  MYSQL  SQLITE ........ OK".to_string(),
        "SSH TUNNEL MODULE ...... OK".to_string(),
        "MOUNTING QUERY ENGINE .. OK".to_string(),
        "READY.".to_string(),
    ];
    if skipped() {
        return rsx! {};
    }
    rsx! {
        div {
            class: "boot",
            "aria-hidden": "true",
            onclick: move |_| skipped.set(true),
            div { class: "boot-lines",
                for (i, line) in lines.into_iter().enumerate() {
                    div { key: "{i}", class: "boot-line", style: "--i: {i}", "{line}" }
                }
                span { class: "boot-caret", "█" }
            }
        }
    }
}

/// Engine logos from Simple Icons (CC0), in brand colours lightened where needed to read on the dark theme.
const POSTGRES_LOGO: &str = "M23.5594 14.7228a.5269.5269 0 0 0-.0563-.1191c-.139-.2632-.4768-.3418-1.0074-.2321-1.6533.3411-2.2935.1312-2.5256-.0191 1.342-2.0482 2.445-4.522 3.0411-6.8297.2714-1.0507.7982-3.5237.1222-4.7316a1.5641 1.5641 0 0 0-.1509-.235C21.6931.9086 19.8007.0248 17.5099.0005c-1.4947-.0158-2.7705.3461-3.1161.4794a9.449 9.449 0 0 0-.5159-.0816 8.044 8.044 0 0 0-1.3114-.1278c-1.1822-.0184-2.2038.2642-3.0498.8406-.8573-.3211-4.7888-1.645-7.2219.0788C.9359 2.1526.3086 3.8733.4302 6.3043c.0409.818.5069 3.334 1.2423 5.7436.4598 1.5065.9387 2.7019 1.4334 3.582.553.9942 1.1259 1.5933 1.7143 1.7895.4474.1491 1.1327.1441 1.8581-.7279.8012-.9635 1.5903-1.8258 1.9446-2.2069.4351.2355.9064.3625 1.39.3772a.0569.0569 0 0 0 .0004.0041 11.0312 11.0312 0 0 0-.2472.3054c-.3389.4302-.4094.5197-1.5002.7443-.3102.064-1.1344.2339-1.1464.8115-.0025.1224.0329.2309.0919.3268.2269.4231.9216.6097 1.015.6331 1.3345.3335 2.5044.092 3.3714-.6787-.017 2.231.0775 4.4174.3454 5.0874.2212.5529.7618 1.9045 2.4692 1.9043.2505 0 .5263-.0291.8296-.0941 1.7819-.3821 2.5557-1.1696 2.855-2.9059.1503-.8707.4016-2.8753.5388-4.1012.0169-.0703.0357-.1207.057-.1362.0007-.0005.0697-.0471.4272.0307a.3673.3673 0 0 0 .0443.0068l.2539.0223.0149.001c.8468.0384 1.9114-.1426 2.5312-.4308.6438-.2988 1.8057-1.0323 1.5951-1.6698zM2.371 11.8765c-.7435-2.4358-1.1779-4.8851-1.2123-5.5719-.1086-2.1714.4171-3.6829 1.5623-4.4927 1.8367-1.2986 4.8398-.5408 6.108-.13-.0032.0032-.0066.0061-.0098.0094-2.0238 2.044-1.9758 5.536-1.9708 5.7495-.0002.0823.0066.1989.0162.3593.0348.5873.0996 1.6804-.0735 2.9184-.1609 1.1504.1937 2.2764.9728 3.0892.0806.0841.1648.1631.2518.2374-.3468.3714-1.1004 1.1926-1.9025 2.1576-.5677.6825-.9597.5517-1.0886.5087-.3919-.1307-.813-.5871-1.2381-1.3223-.4796-.839-.9635-2.0317-1.4155-3.5126zm6.0072 5.0871c-.1711-.0428-.3271-.1132-.4322-.1772.0889-.0394.2374-.0902.4833-.1409 1.2833-.2641 1.4815-.4506 1.9143-1.0002.0992-.126.2116-.2687.3673-.4426a.3549.3549 0 0 0 .0737-.1298c.1708-.1513.2724-.1099.4369-.0417.156.0646.3078.26.3695.4752.0291.1016.0619.2945-.0452.4444-.9043 1.2658-2.2216 1.2494-3.1676 1.0128zm2.094-3.988-.0525.141c-.133.3566-.2567.6881-.3334 1.003-.6674-.0021-1.3168-.2872-1.8105-.8024-.6279-.6551-.9131-1.5664-.7825-2.5004.1828-1.3079.1153-2.4468.079-3.0586-.005-.0857-.0095-.1607-.0122-.2199.2957-.2621 1.6659-.9962 2.6429-.7724.4459.1022.7176.4057.8305.928.5846 2.7038.0774 3.8307-.3302 4.7363-.084.1866-.1633.3629-.2311.5454zm7.3637 4.5725c-.0169.1768-.0358.376-.0618.5959l-.146.4383a.3547.3547 0 0 0-.0182.1077c-.0059.4747-.054.6489-.115.8693-.0634.2292-.1353.4891-.1794 1.0575-.11 1.4143-.8782 2.2267-2.4172 2.5565-1.5155.3251-1.7843-.4968-2.0212-1.2217a6.5824 6.5824 0 0 0-.0769-.2266c-.2154-.5858-.1911-1.4119-.1574-2.5551.0165-.5612-.0249-1.9013-.3302-2.6462.0044-.2932.0106-.5909.019-.8918a.3529.3529 0 0 0-.0153-.1126 1.4927 1.4927 0 0 0-.0439-.208c-.1226-.4283-.4213-.7866-.7797-.9351-.1424-.059-.4038-.1672-.7178-.0869.067-.276.1831-.5875.309-.9249l.0529-.142c.0595-.16.134-.3257.213-.5012.4265-.9476 1.0106-2.2453.3766-5.1772-.2374-1.0981-1.0304-1.6343-2.2324-1.5098-.7207.0746-1.3799.3654-1.7088.5321a5.6716 5.6716 0 0 0-.1958.1041c.0918-1.1064.4386-3.1741 1.7357-4.4823a4.0306 4.0306 0 0 1 .3033-.276.3532.3532 0 0 0 .1447-.0644c.7524-.5706 1.6945-.8506 2.802-.8325.4091.0067.8017.0339 1.1742.081 1.939.3544 3.2439 1.4468 4.0359 2.3827.8143.9623 1.2552 1.9315 1.4312 2.4543-1.3232-.1346-2.2234.1268-2.6797.779-.9926 1.4189.543 4.1729 1.2811 5.4964.1353.2426.2522.4522.2889.5413.2403.5825.5515.9713.7787 1.2552.0696.087.1372.1714.1885.245-.4008.1155-1.1208.3825-1.0552 1.717-.0123.1563-.0423.4469-.0834.8148-.0461.2077-.0702.4603-.0994.7662zm.8905-1.6211c-.0405-.8316.2691-.9185.5967-1.0105a2.8566 2.8566 0 0 0 .135-.0406 1.202 1.202 0 0 0 .1342.103c.5703.3765 1.5823.4213 3.0068.1344-.2016.1769-.5189.3994-.9533.6011-.4098.1903-1.0957.333-1.7473.3636-.7197.0336-1.0859-.0807-1.1721-.151zm.5695-9.2712c-.0059.3508-.0542.6692-.1054 1.0017-.055.3576-.112.7274-.1264 1.1762-.0142.4368.0404.8909.0932 1.3301.1066.887.216 1.8003-.2075 2.7014a3.5272 3.5272 0 0 1-.1876-.3856c-.0527-.1276-.1669-.3326-.3251-.6162-.6156-1.1041-2.0574-3.6896-1.3193-4.7446.3795-.5427 1.3408-.5661 2.1781-.463zm.2284 7.0137a12.3762 12.3762 0 0 0-.0853-.1074l-.0355-.0444c.7262-1.1995.5842-2.3862.4578-3.4385-.0519-.4318-.1009-.8396-.0885-1.2226.0129-.4061.0666-.7543.1185-1.0911.0639-.415.1288-.8443.1109-1.3505.0134-.0531.0188-.1158.0118-.1902-.0457-.4855-.5999-1.938-1.7294-3.253-.6076-.7073-1.4896-1.4972-2.6889-2.0395.5251-.1066 1.2328-.2035 2.0244-.1859 2.0515.0456 3.6746.8135 4.8242 2.2824a.908.908 0 0 1 .0667.1002c.7231 1.3556-.2762 6.2751-2.9867 10.5405zm-8.8166-6.1162c-.025.1794-.3089.4225-.6211.4225a.5821.5821 0 0 1-.0809-.0056c-.1873-.026-.3765-.144-.5059-.3156-.0458-.0605-.1203-.178-.1055-.2844.0055-.0401.0261-.0985.0925-.1488.1182-.0894.3518-.1226.6096-.0867.3163.0441.6426.1938.6113.4186zm7.9305-.4114c.0111.0792-.049.201-.1531.3102-.0683.0717-.212.1961-.4079.2232a.5456.5456 0 0 1-.075.0052c-.2935 0-.5414-.2344-.5607-.3717-.024-.1765.2641-.3106.5611-.352.297-.0414.6111.0088.6356.1851z";
/// The dolphin alone, from Devicon (MIT); Simple Icons' MySQL logo includes the wordmark.
const MYSQL_LOGO: &str = "M117.688 98.242c-6.973-.191-12.297.461-16.852 2.379-1.293.547-3.355.559-3.566 2.18.711.746.82 1.859 1.387 2.777 1.086 1.754 2.922 4.113 4.559 5.352 1.789 1.348 3.633 2.793 5.551 3.961 3.414 2.082 7.223 3.27 10.504 5.352 1.938 1.23 3.859 2.777 5.75 4.164.934.684 1.563 1.75 2.773 2.18v-.195c-.637-.812-.801-1.93-1.387-2.777l-2.578-2.578c-2.52-3.344-5.719-6.281-9.117-8.719-2.711-1.949-8.781-4.578-9.91-7.73l-.199-.199c1.922-.219 4.172-.914 5.949-1.391 2.98-.797 5.645-.59 8.719-1.387l4.164-1.187v-.793c-1.555-1.594-2.664-3.707-4.359-5.152-4.441-3.781-9.285-7.555-14.273-10.703-2.766-1.746-6.184-2.883-9.117-4.363-.988-.496-2.719-.758-3.371-1.586-1.539-1.961-2.379-4.449-3.566-6.738-2.488-4.793-4.93-10.023-7.137-15.066-1.504-3.437-2.484-6.828-4.359-9.91-9-14.797-18.687-23.73-33.695-32.508-3.195-1.867-7.039-2.605-11.102-3.57l-6.543-.395c-1.332-.555-2.715-2.184-3.965-2.977C16.977 3.52 4.223-3.312.539 5.672-1.785 11.34 4.016 16.871 6.09 19.746c1.457 2.012 3.32 4.273 4.359 6.539.688 1.492.805 2.984 1.391 4.559 1.438 3.883 2.695 8.109 4.559 11.695.941 1.816 1.98 3.727 3.172 5.352.727.996 1.98 1.438 2.18 2.973-1.227 1.715-1.297 4.375-1.984 6.543-3.098 9.77-1.926 21.91 2.578 29.137 1.383 2.223 4.641 6.98 9.117 5.156 3.918-1.598 3.043-6.539 4.164-10.902.254-.988.098-1.715.594-2.379v.199l3.57 7.133c2.641 4.254 7.324 8.699 11.297 11.699 2.059 1.555 3.68 4.242 6.344 5.152v-.199h-.199c-.516-.805-1.324-1.137-1.98-1.781-1.551-1.523-3.277-3.414-4.559-5.156-3.613-4.902-6.805-10.27-9.711-15.855-1.391-2.668-2.598-5.609-3.77-8.324-.453-1.047-.445-2.633-1.387-3.172-1.281 1.988-3.172 3.598-4.164 5.945-1.582 3.754-1.789 8.336-2.375 13.082-.348.125-.195.039-.398.199-2.762-.668-3.73-3.508-4.758-5.949-2.594-6.164-3.078-16.09-.793-23.191.59-1.836 3.262-7.617 2.18-9.316-.516-1.691-2.219-2.672-3.172-3.965-1.18-1.598-2.355-3.703-3.172-5.551-2.125-4.805-3.113-10.203-5.352-15.062-1.07-2.324-2.875-4.676-4.359-6.738-1.645-2.289-3.484-3.977-4.758-6.742-.453-.984-1.066-2.559-.398-3.566.215-.684.516-.969 1.191-1.191 1.148-.887 4.352.297 5.547.793 3.18 1.32 5.832 2.578 8.527 4.363 1.289.855 2.598 2.512 4.16 2.973h1.785c2.789.641 5.914.195 8.523.988 4.609 1.402 8.738 3.582 12.488 5.949 11.422 7.215 20.766 17.48 27.156 29.734 1.027 1.973 1.473 3.852 2.379 5.945 1.824 4.219 4.125 8.559 5.941 12.688 1.816 4.113 3.582 8.27 6.148 11.695 1.348 1.801 6.551 2.766 8.918 3.766 1.66.699 4.379 1.43 5.949 2.379 3 1.809 5.906 3.965 8.723 5.945 1.402.992 5.73 3.168 5.945 4.957zm-88.605-75.52c-1.453-.027-2.48.156-3.566.395v.199h.195c.695 1.422 1.918 2.34 2.777 3.566l1.98 4.164.199-.195c1.227-.867 1.789-2.25 1.781-4.363-.492-.52-.562-1.164-.992-1.785-.562-.824-1.66-1.289-2.375-1.98zm0 0";
const SQLITE_LOGO: &str = "M21.678.521c-1.032-.92-2.28-.55-3.513.544a8.71 8.71 0 0 0-.547.535c-2.109 2.237-4.066 6.38-4.674 9.544.237.48.422 1.093.544 1.561a13.044 13.044 0 0 1 .164.703s-.019-.071-.096-.296l-.05-.146a1.689 1.689 0 0 0-.033-.08c-.138-.32-.518-.995-.686-1.289-.143.423-.27.818-.376 1.176.484.884.778 2.4.778 2.4s-.025-.099-.147-.442c-.107-.303-.644-1.244-.772-1.464-.217.804-.304 1.346-.226 1.478.152.256.296.698.422 1.186.286 1.1.485 2.44.485 2.44l.017.224a22.41 22.41 0 0 0 .056 2.748c.095 1.146.273 2.13.5 2.657l.155-.084c-.334-1.038-.47-2.399-.41-3.967.09-2.398.642-5.29 1.661-8.304 1.723-4.55 4.113-8.201 6.3-9.945-1.993 1.8-4.692 7.63-5.5 9.788-.904 2.416-1.545 4.684-1.931 6.857.666-2.037 2.821-2.912 2.821-2.912s1.057-1.304 2.292-3.166c-.74.169-1.955.458-2.362.629-.6.251-.762.337-.762.337s1.945-1.184 3.613-1.72C21.695 7.9 24.195 2.767 21.678.521m-18.573.543A1.842 1.842 0 0 0 1.27 2.9v16.608a1.84 1.84 0 0 0 1.835 1.834h9.418a22.953 22.953 0 0 1-.052-2.707c-.006-.062-.011-.141-.016-.2a27.01 27.01 0 0 0-.473-2.378c-.121-.47-.275-.898-.369-1.057-.116-.197-.098-.31-.097-.432 0-.12.015-.245.037-.386a9.98 9.98 0 0 1 .234-1.045l.217-.028c-.017-.035-.014-.065-.031-.097l-.041-.381a32.8 32.8 0 0 1 .382-1.194l.2-.019c-.008-.016-.01-.038-.018-.053l-.043-.316c.63-3.28 2.587-7.443 4.8-9.791.066-.069.133-.128.198-.194Z";

/// Redis and MongoDB marks from Simple Icons (CC0).
const REDIS_LOGO: &str = "M22.71 13.145c-1.66 2.092-3.452 4.483-7.038 4.483-3.203 0-4.397-2.825-4.48-5.12.701 1.484 2.073 2.685 4.214 2.63 4.117-.133 6.94-3.852 6.94-7.239 0-4.05-3.022-6.972-8.268-6.972-3.752 0-8.4 1.428-11.455 3.685C2.59 6.937 3.885 9.958 4.35 9.626c2.648-1.904 4.748-3.13 6.784-3.744C8.12 9.244.886 17.05 0 18.425c.1 1.261 1.66 4.648 2.424 4.648.232 0 .431-.133.664-.365a100.49 100.49 0 0 0 5.54-6.765c.222 3.104 1.748 6.898 6.014 6.898 3.819 0 7.604-2.756 9.33-8.965.2-.764-.73-1.361-1.261-.73zm-4.349-5.013c0 1.959-1.926 2.922-3.685 2.922-.941 0-1.664-.247-2.235-.568 1.051-1.592 2.092-3.225 3.21-4.973 1.972.334 2.71 1.43 2.71 2.619z";
const MONGO_LOGO: &str = "M17.193 9.555c-1.264-5.58-4.252-7.414-4.573-8.115-.28-.394-.53-.954-.735-1.44-.036.495-.055.685-.523 1.184-.723.566-4.438 3.682-4.74 10.02-.282 5.912 4.27 9.435 4.888 9.884l.07.05A73.49 73.49 0 0111.91 24h.481c.114-1.032.284-2.056.51-3.07.417-.296.604-.463.85-.693a11.342 11.342 0 003.639-8.464c.01-.814-.103-1.662-.197-2.218zm-5.336 8.195s0-8.291.275-8.29c.213 0 .49 10.695.49 10.695-.381-.045-.765-1.76-.765-2.405z";

pub(crate) fn engine_icon(engine: Engine) -> Element {
    let (d, color, view_box) = match engine {
        Engine::Postgres => (POSTGRES_LOGO, "#4169e1", "0 0 24 24"),
        // MySQL's orange: its blue is too close to Postgres'.
        Engine::MySql => (MYSQL_LOGO, "#f29111", "0 0 128 128"),
        // The feather's light blue: the official #003b57 is invisible on the dark panel.
        Engine::Sqlite => (SQLITE_LOGO, "#44a8e0", "0 0 24 24"),
        // Redis' red and MongoDB's leaf green, from Simple Icons (CC0).
        Engine::Redis => (REDIS_LOGO, "#ff4438", "0 0 24 24"),
        Engine::Mongo => (MONGO_LOGO, "#47a248", "0 0 24 24"),
    };
    rsx! {
        svg {
            class: "engine-logo",
            width: "20",
            height: "20",
            view_box,
            fill: color,
            "aria-hidden": "true",
            path { d }
        }
    }
}

#[cfg(all(test, not(feature = "desktop")))]
mod tests {
    use super::*;

    #[test]
    fn picked_files_stay_private_and_inside_the_folder() {
        let dir = std::env::temp_dir().join(format!("nidoran-keys-{}", std::process::id()));
        // "key" in base64.
        let a = save_private_file(&dir, "../../id_ed25519", "a2V5").unwrap();
        let a = std::path::Path::new(&a);
        assert_eq!(a.parent(), Some(dir.as_path()));
        assert_eq!(std::fs::read_to_string(a).unwrap(), "key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(a).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = save_private_file(&dir, "id_ed25519", "a2V5").unwrap();
        assert!(a.exists() && std::path::Path::new(&b).exists(), "an earlier pick is kept");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
