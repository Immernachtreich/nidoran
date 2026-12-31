//! Saved connections and projects, stored as JSON in the app's config directory.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::db::{ConnConfig, TableRef};

const FILE: &str = "connections.json";

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub collapsed: bool,
    /// Label colour (CSS hex), see [`crate::app::COLORS`].
    #[serde(default)]
    pub color: Option<String>,
}

/// Everything saved. Order in each list is the order shown in the sidebar.
/// Projects and connections share one id space.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Data {
    pub projects: Vec<Project>,
    pub connections: Vec<ConnConfig>,
    /// Tables and views pinned to the top of the objects list.
    pub pins: Vec<Pin>,
    /// Saved SQL queries, in the order they were saved.
    pub queries: Vec<SavedQuery>,
    /// Queries run, newest first, at most [`HISTORY_LIMIT`].
    pub history: Vec<HistoryEntry>,
    /// Theme and text size.
    pub prefs: crate::prefs::Prefs,
    /// Recently closed tabs, newest first, at most [`CLOSED_TABS_LIMIT`]; Ctrl+Shift+T and
    /// the tab bar's history menu reopen them.
    pub closed_tabs: Vec<ClosedTab>,
    /// The user's SQL snippets, offered by autocomplete with the built-in ones.
    pub snippets: Vec<Snippet>,
    /// Tabs open when the app last ran, in tab-bar order, and which one was showing;
    /// reopened at startup when [`crate::prefs::Prefs::restore_tabs`] is on.
    pub open_tabs: Vec<ClosedTab>,
    pub active_open: Option<usize>,
    /// Tables, views, collections and keys opened lately, newest first, at most
    /// [`RECENT_LIMIT`]: listed first by Ctrl+P and on the welcome page.
    pub recent: Vec<Recent>,
    /// Query notebooks: notes and SQL cells, per connection and database.
    pub notebooks: Vec<Notebook>,
    /// The highest project/connection id ever given out, so a deleted connection's id
    /// (still named by remembered tabs elsewhere) is never reused.
    pub last_id: u64,
}

/// A SQL snippet: typing its name in the editor offers its body; `{{placeholders}}` in
/// the body are selected in turn with Tab.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub name: String,
    pub body: String,
}

/// Snippets every editor has; the user's own come first and can shadow these by name.
pub const BUILTIN_SNIPPETS: &[(&str, &str)] = &[
    ("sel", "SELECT {{columns}}\nFROM {{table}}\nWHERE {{condition}};"),
    ("selc", "SELECT COUNT(*)\nFROM {{table}}\nWHERE {{condition}};"),
    ("ins", "INSERT INTO {{table}} ({{columns}})\nVALUES ({{values}});"),
    ("upd", "UPDATE {{table}}\nSET {{column}} = {{value}}\nWHERE {{condition}};"),
    ("del", "DELETE FROM {{table}}\nWHERE {{condition}};"),
    ("join", "SELECT *\nFROM {{table}} a\nJOIN {{other}} b ON b.{{key}} = a.{{key}};"),
    ("grp", "SELECT {{column}}, COUNT(*)\nFROM {{table}}\nGROUP BY {{column}}\nORDER BY 2 DESC;"),
    ("cte", "WITH {{name}} AS (\n  {{query}}\n)\nSELECT *\nFROM {{name}};"),
    ("dup", "SELECT {{column}}, COUNT(*)\nFROM {{table}}\nGROUP BY {{column}}\nHAVING COUNT(*) > 1;"),
];

impl Data {
    /// The user's snippets, then the built-in ones they don't shadow, as (name, body).
    pub fn all_snippets(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.snippets.iter().map(|s| (s.name.clone(), s.body.clone())).collect();
        for (name, body) in BUILTIN_SNIPPETS {
            if !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                out.push((name.to_string(), body.to_string()));
            }
        }
        out
    }
}

/// Closed tabs kept for reopening.
pub const CLOSED_TABS_LIMIT: usize = 30;

/// What a closed tab showed.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClosedKind {
    Table,
    Structure,
    Query,
    Compare,
    Tool(Tool),
}

/// Tabs that aren't about one table or query: server activity, database-wide search and
/// data compare. `table.database` is their starting database.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tool {
    Activity,
    Search,
    DataCompare,
    Health,
    /// A Redis key: `table.database` is the db number, `table.name` the key.
    RedisKey,
    /// Redis commands on db `table.database`.
    RedisConsole,
    /// A MongoDB collection's documents: `table.name` is the collection.
    MongoCollection,
    /// Find / aggregate / command on MongoDB database `table.database`.
    MongoQuery,
    /// A query notebook: `table.name` is its id, `table.display` its title.
    Notebook,
}

impl Tool {
    pub fn title(self) -> &'static str {
        match self {
            Tool::Activity => "Server activity",
            Tool::Search => "Search database",
            Tool::DataCompare => "Data compare",
            Tool::Health => "Database health",
            Tool::RedisKey => "Key",
            Tool::RedisConsole => "Redis console",
            Tool::MongoCollection => "Collection",
            Tool::MongoQuery => "MongoDB query",
            Tool::Notebook => "Notebook",
        }
    }

    /// Tabs about one key or collection (named by `table.name`), one tab each.
    pub fn is_object(self) -> bool {
        matches!(self, Tool::RedisKey | Tool::MongoCollection | Tool::Notebook)
    }
}

/// A closed tab, enough to open it again. For a query tab, `table.display` is its title.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ClosedTab {
    pub conn: u64,
    pub kind: ClosedKind,
    pub table: TableRef,
    /// Query tabs: the SQL as it was when closed, and the saved query it edited.
    #[serde(default)]
    pub sql: Option<String>,
    #[serde(default)]
    pub saved: Option<u64>,
    /// Table tabs opened filtered (e.g. from a foreign key).
    #[serde(default)]
    pub filter: Vec<(String, String)>,
}

/// A query notebook (notebook.rs). Results aren't saved, only the cells.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Notebook {
    /// Own id space.
    pub id: u64,
    pub conn: u64,
    pub database: String,
    pub title: String,
    pub cells: Vec<Cell>,
}

/// A notebook cell: a note, or SQL (`sql`) whose result can be charted (`chart`).
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cell {
    /// Unique in its notebook, so results stay with their cell as cells move.
    pub id: u64,
    pub sql: bool,
    pub text: String,
    pub chart: bool,
}

/// Objects kept in [`Data::recent`].
pub const RECENT_LIMIT: usize = 40;

/// An object opened lately. `table.display` is its name as listed (Ctrl+P matches on it);
/// `tool` is set for Redis keys and MongoDB collections.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub conn: u64,
    pub table: TableRef,
    #[serde(default)]
    pub tool: Option<Tool>,
    /// When it was opened, in seconds since 1970.
    #[serde(default)]
    pub at: u64,
}

/// Runs kept in the history.
pub const HISTORY_LIMIT: usize = 200;
/// Longer SQL is cut in the history so one huge script can't bloat the file.
const HISTORY_SQL_LIMIT: usize = 20_000;

/// A query saved under a name. It belongs to one connection and database.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct SavedQuery {
    /// Own id space, separate from connections and projects.
    pub id: u64,
    pub name: String,
    pub conn: u64,
    pub database: String,
    pub sql: String,
}

/// One run of a query.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub conn: u64,
    pub database: String,
    pub sql: String,
    /// Unix seconds.
    pub at: u64,
    pub millis: u64,
    /// Why it failed, if it did.
    #[serde(default)]
    pub error: Option<String>,
    /// Starred runs are kept past [`HISTORY_LIMIT`].
    #[serde(default)]
    pub starred: bool,
}

/// A pinned table or view: `name` is its sidebar name (schema-qualified where shown so).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Pin {
    pub conn: u64,
    pub database: String,
    pub name: String,
}

impl Data {
    fn next_id(&mut self) -> u64 {
        let ids = self.projects.iter().map(|p| p.id);
        let id = ids.chain(self.connections.iter().map(|c| c.id)).max().unwrap_or(0).max(self.last_id) + 1;
        self.last_id = id;
        id
    }

    fn conn_pos(&self, id: u64) -> Option<usize> {
        self.connections.iter().position(|c| c.id == id)
    }

    fn project_pos(&self, id: u64) -> Option<usize> {
        self.projects.iter().position(|p| p.id == id)
    }

    #[cfg(test)]
    fn project(&self, id: u64) -> Option<&Project> {
        self.project_pos(id).map(|i| &self.projects[i])
    }

    /// Insert a new connection or replace the saved one with the same id. Returns its id.
    pub fn upsert(&mut self, mut c: ConnConfig) -> u64 {
        if c.project.is_some_and(|p| self.project_pos(p).is_none()) {
            c.project = None;
        }
        match self.conn_pos(c.id).filter(|_| c.id != 0) {
            Some(i) => {
                let id = c.id;
                self.connections[i] = c;
                id
            }
            None => {
                let id = self.next_id();
                c.id = id;
                self.connections.push(c);
                id
            }
        }
    }

    pub fn remove_connection(&mut self, id: u64) {
        self.connections.retain(|c| c.id != id);
        self.pins.retain(|p| p.conn != id);
        self.queries.retain(|q| q.conn != id);
        self.history.retain(|h| h.conn != id);
        self.closed_tabs.retain(|t| t.conn != id);
        let active = self.active_open.and_then(|i| self.open_tabs.get(i)).filter(|t| t.conn != id).cloned();
        self.open_tabs.retain(|t| t.conn != id);
        self.active_open = active.and_then(|a| self.open_tabs.iter().position(|t| *t == a));
    }

    /// Save a new query, or overwrite saved query `id`. Returns its id.
    pub fn save_query(&mut self, id: Option<u64>, conn: u64, database: &str, name: &str, sql: &str) -> u64 {
        if let Some(q) = id.and_then(|id| self.queries.iter_mut().find(|q| q.id == id)) {
            q.database = database.into();
            q.sql = sql.into();
            return q.id;
        }
        let id = self.queries.iter().map(|q| q.id).max().unwrap_or(0) + 1;
        let name = match name.trim() {
            "" => format!("Query {id}"),
            n => n.to_string(),
        };
        self.queries.push(SavedQuery { id, name, conn, database: database.into(), sql: sql.into() });
        id
    }

    /// Rename a saved query; blank names are ignored.
    pub fn rename_query(&mut self, id: u64, name: &str) {
        let name = name.trim();
        if let (Some(q), false) = (self.queries.iter_mut().find(|q| q.id == id), name.is_empty()) {
            q.name = name.into();
        }
    }

    pub fn delete_query(&mut self, id: u64) {
        self.queries.retain(|q| q.id != id);
    }

    /// Record a run, newest first, dropping the oldest past [`HISTORY_LIMIT`].
    /// Put a closed tab at the top of the closed tabs, dropping an older copy of it.
    /// Query text longer than the run history keeps isn't stored; that tab is left out.
    pub fn remember_closed(&mut self, tab: ClosedTab) {
        if tab.sql.as_ref().is_some_and(|s| s.len() > HISTORY_SQL_LIMIT) {
            return;
        }
        self.closed_tabs.retain(|t| *t != tab);
        self.closed_tabs.insert(0, tab);
        self.closed_tabs.truncate(CLOSED_TABS_LIMIT);
    }

    /// Put an opened object at the top of [`Data::recent`], dropping an older entry for it.
    pub fn remember_recent(&mut self, conn: u64, table: TableRef, tool: Option<Tool>) {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.recent.retain(|r| !(r.conn == conn && r.table == table && r.tool == tool));
        self.recent.insert(0, Recent { conn, table, tool, at });
        self.recent.truncate(RECENT_LIMIT);
    }

    pub fn push_history(&mut self, mut entry: HistoryEntry) {
        if let Some((cut, _)) = entry.sql.char_indices().nth(HISTORY_SQL_LIMIT) {
            entry.sql.truncate(cut);
        }
        self.history.insert(0, entry);
        // Drop the oldest unstarred runs past the limit.
        while self.history.len() > HISTORY_LIMIT {
            match self.history.iter().rposition(|h| !h.starred) {
                Some(i) => {
                    self.history.remove(i);
                }
                None => break,
            }
        }
    }

    pub fn is_pinned(&self, pin: &Pin) -> bool {
        self.pins.contains(pin)
    }

    /// Follow a renamed (`to` = Some) or dropped (`to` = None) table with its pin.
    pub fn move_pin(&mut self, conn: u64, database: &str, from: &str, to: Option<&str>) {
        let matches = |p: &Pin| p.conn == conn && p.database == database && p.name == from;
        match to {
            Some(to) => self.pins.iter_mut().filter(|p| matches(p)).for_each(|p| p.name = to.into()),
            None => self.pins.retain(|p| !matches(p)),
        }
    }

    /// Pin, or unpin if already pinned. New pins go last.
    pub fn toggle_pin(&mut self, pin: Pin) {
        if self.is_pinned(&pin) {
            self.pins.retain(|p| *p != pin);
        } else {
            self.pins.push(pin);
        }
    }

    pub fn add_project(&mut self, name: &str) -> u64 {
        let id = self.next_id();
        self.projects.push(Project { id, name: name.into(), collapsed: false, color: None });
        id
    }

    pub fn rename_project(&mut self, id: u64, name: &str) {
        let name = name.trim();
        if let (Some(i), false) = (self.project_pos(id), name.is_empty()) {
            self.projects[i].name = name.into();
        }
    }

    /// Set or clear the colour of a project or connection (they share one id space).
    pub fn set_color(&mut self, id: u64, color: Option<String>) {
        if let Some(i) = self.project_pos(id) {
            self.projects[i].color = color;
        } else if let Some(i) = self.conn_pos(id) {
            self.connections[i].color = color;
        }
    }

    /// A connection's own colour, else its project's.
    pub fn color_of(&self, conn: u64) -> Option<String> {
        let c = &self.connections[self.conn_pos(conn)?];
        c.color.clone().or_else(|| c.project.and_then(|p| self.projects[self.project_pos(p)?].color.clone()))
    }

    pub fn toggle_project(&mut self, id: u64) {
        if let Some(i) = self.project_pos(id) {
            self.projects[i].collapsed ^= true;
        }
    }

    /// Delete a project. Its connections are kept and become ungrouped.
    pub fn remove_project(&mut self, id: u64) {
        self.projects.retain(|p| p.id != id);
        for c in &mut self.connections {
            if c.project == Some(id) {
                c.project = None;
            }
        }
    }

    /// Move a connection into `project`, placed before connection `before` (or at the end).
    pub fn move_connection(&mut self, id: u64, project: Option<u64>, before: Option<u64>) {
        if before == Some(id) || project.is_some_and(|p| self.project_pos(p).is_none()) {
            return;
        }
        let Some(from) = self.conn_pos(id) else { return };
        let mut c = self.connections.remove(from);
        c.project = project;
        let to = before.and_then(|b| self.conn_pos(b)).unwrap_or(self.connections.len());
        self.connections.insert(to, c);
    }

    /// Move a project before project `before` (or to the end).
    pub fn move_project(&mut self, id: u64, before: Option<u64>) {
        if before == Some(id) {
            return;
        }
        let Some(from) = self.project_pos(id) else { return };
        let p = self.projects.remove(from);
        let to = before.and_then(|b| self.project_pos(b)).unwrap_or(self.projects.len());
        self.projects.insert(to, p);
    }

    /// Give every item a unique id and drop links to missing projects.
    /// Needed for files written before ids existed.
    fn repair(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for p in &mut self.projects {
            if p.id == 0 || !seen.insert(p.id) {
                p.id = 0;
            }
        }
        for c in &mut self.connections {
            if c.id == 0 || !seen.insert(c.id) {
                c.id = 0;
            }
        }
        let mut next = seen.iter().max().copied().unwrap_or(0) + 1;
        let ids = self.projects.iter_mut().map(|p| &mut p.id);
        for id in ids.chain(self.connections.iter_mut().map(|c| &mut c.id)) {
            if *id == 0 {
                *id = next;
                next += 1;
            }
        }
        let projects: Vec<u64> = self.projects.iter().map(|p| p.id).collect();
        for c in &mut self.connections {
            if c.project.is_some_and(|p| !projects.contains(&p)) {
                c.project = None;
            }
        }
    }
}

/// The file before projects existed was a bare list of connections.
#[derive(Deserialize)]
#[serde(untagged)]
enum OnDisk {
    Legacy(Vec<ConnConfig>),
    Current(Box<Data>),
}

/// The app's folder name. Debug builds (`dx serve`, `dx build`, `cargo run`) keep their own
/// config, so a development build never sees the connections of the installed app.
const DIR_NAME: &str = if cfg!(debug_assertions) { "nidoran-dev" } else { "nidoran" };

/// `~/.config/nidoran` on Linux, `%APPDATA%\nidoran` on Windows (`nidoran-dev` in debug
/// builds, see [`DIR_NAME`]), the app's private files dir on Android.
pub(crate) fn dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        // shortcut: Android names an app's process after its package, so we read that instead
        // of calling Context.getFilesDir() over JNI. Switch to JNI if multi-process is ever used.
        let cmdline = fs::read_to_string("/proc/self/cmdline").ok()?;
        let package = cmdline.split(['\0', ':']).next().filter(|p| !p.is_empty())?;
        Some(PathBuf::from(format!("/data/data/{package}/files")))
    }
    #[cfg(not(target_os = "android"))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            // Windows sets neither XDG_CONFIG_HOME nor HOME, but always APPDATA (Roaming).
            .or_else(|| if cfg!(windows) { std::env::var_os("APPDATA").map(PathBuf::from) } else { None })
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join(DIR_NAME))
    }
}

fn path() -> io::Result<PathBuf> {
    dir()
        .map(|d| d.join(FILE))
        .ok_or_else(|| io::Error::other("no config directory found"))
}

/// Set when the config file exists but couldn't be read: saving would replace it with
/// empty data, so saves are refused for the rest of the run.
static UNREADABLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The saved preferences, read without side effects (an unreadable or invalid file gives
/// the defaults and is left for [`load`] to deal with).
pub fn peek_prefs() -> crate::prefs::Prefs {
    path().ok().and_then(|p| fs::read(p).ok()).and_then(|b| parse(&b).ok()).map(|d| d.prefs).unwrap_or_default()
}

pub fn load() -> Data {
    path().map(|p| load_from(&p)).unwrap_or_default()
}

/// Why the config file couldn't be read at startup, if it couldn't.
pub fn load_error() -> Option<String> {
    UNREADABLE.lock().unwrap_or_else(|e| e.into_inner()).clone().map(|why| format!("{why}; changes won't be saved"))
}

/// Order of the snapshots handed to [`save_at`], taken on the UI thread when the data is read.
static NEXT_SAVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// The newest snapshot written so far; held while writing, so saves never interleave.
static LAST_SAVED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// A number for a snapshot about to be saved: take it when the data is read, so a later
/// snapshot always gets a larger one.
pub fn save_order() -> u64 {
    NEXT_SAVE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub fn save(data: &Data) -> Result<(), String> {
    save_at(save_order(), data)
}

/// Saves a snapshot numbered by [`save_order`], off the UI thread if need be. A snapshot
/// older than one already written is dropped, so a slow background save can't put back
/// data that a newer save replaced.
pub fn save_at(order: u64, data: &Data) -> Result<(), String> {
    if let Some(why) = UNREADABLE.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Err(format!("Not saving: {why}. Fix the file's permissions and restart"));
    }
    let mut last = LAST_SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if order < *last {
        return Ok(());
    }
    path()
        .and_then(|p| save_to(&p, data))
        .map_err(|e| format!("Could not save: {e}"))?;
    *last = order;
    Ok(())
}

/// A config file's contents, in the current or the legacy layout, repaired.
pub fn parse(bytes: &[u8]) -> Result<Data, serde_json::Error> {
    let mut data = match serde_json::from_slice(bytes)? {
        OnDisk::Current(data) => *data,
        OnDisk::Legacy(connections) => Data { connections, ..Default::default() },
    };
    data.repair();
    Ok(data)
}

fn load_from(path: &Path) -> Data {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Data::default(),
        Err(e) => {
            *UNREADABLE.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{} couldn't be read ({e})", path.display()));
            return Data::default();
        }
    };
    match parse(&bytes) {
        Ok(data) => data,
        Err(e) => {
            // Move the unreadable file aside so the next save doesn't destroy it; named by
            // time so an earlier backup isn't overwritten.
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let backup = path.with_extension(format!("json.{stamp}.bak"));
            eprintln!("{} is invalid ({e}), moved to {}", path.display(), backup.display());
            let _ = fs::rename(path, backup);
            Data::default()
        }
    }
}

/// A copy of `data` for exporting. Without `passwords`, saved passwords are blanked,
/// including any in a connection URL; without `history`, the run history is dropped.
pub fn export(data: &Data, passwords: bool, history: bool) -> Data {
    let mut out = data.clone();
    if !passwords {
        for c in &mut out.connections {
            c.password.clear();
            c.url = strip_url_password(&c.url);
            c.ssh.password.clear();
            c.ssh.passphrase.clear();
        }
        out.prefs.ai_key.clear();
    }
    if !history {
        out.history.clear();
    }
    out
}

/// `scheme://user:secret@host/db?password=x` to `scheme://user@host/db`; anything else
/// unchanged. The user info ends at the last `@` before any query string, so a password
/// with an unescaped `/` in it is still caught.
fn strip_url_password(url: &str) -> String {
    let Some(scheme_end) = url.find("://").map(|i| i + 3) else { return url.to_string() };
    let (head, query) = match url.find('?') {
        Some(q) if q > scheme_end => (&url[..q], Some(&url[q + 1..])),
        _ => (url, None),
    };
    let rest = &head[scheme_end..];
    let mut out = match rest.rfind('@') {
        Some(at) => match rest[..at].find(':') {
            Some(colon) => format!("{}{}{}", &head[..scheme_end], &rest[..colon], &rest[at..]),
            None => head.to_string(),
        },
        None => head.to_string(),
    };
    if let Some(query) = query {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|kv| {
                let key = kv.split('=').next().unwrap_or_default().to_ascii_lowercase();
                !matches!(key.as_str(), "password" | "pass" | "pwd" | "sslpassword" | "authpassword")
            })
            .collect();
        if !kept.is_empty() {
            out.push('?');
            out.push_str(&kept.join("&"));
        }
    }
    out
}

/// Write an export, owner-readable only like the config file itself.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn export_to(path: &Path, data: &Data) -> Result<(), String> {
    save_to(path, data).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Write to a temp file and rename, so a crash mid-write never leaves a half-written file.
/// The file holds passwords, so it is created readable by the owner only.
fn save_to(path: &Path, data: &Data) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Per process, so two running copies of the app don't write into the same temp file.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(data)?)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn debug_builds_keep_their_own_config() {
        // Tests are debug builds: they must never resolve the installed app's folder.
        assert_eq!(DIR_NAME, "nidoran-dev");
        #[cfg(not(target_os = "android"))]
        assert!(dir().is_none_or(|d| d.ends_with("nidoran-dev")));
    }

    use super::*;

    #[test]
    fn remembers_closed_tabs_newest_first() {
        let tab = |name: &str| ClosedTab {
            conn: 1,
            kind: ClosedKind::Table,
            table: TableRef { database: "db".into(), schema: None, name: name.into(), display: name.into() },
            sql: None,
            saved: None,
            filter: Vec::new(),
        };
        let mut d = Data::default();
        d.remember_closed(tab("a"));
        d.remember_closed(tab("b"));
        d.remember_closed(tab("a"));
        let names: Vec<_> = d.closed_tabs.iter().map(|t| t.table.name.as_str()).collect();
        assert_eq!(names, ["a", "b"], "reclosing moves the tab to the top, once");
        for i in 0..CLOSED_TABS_LIMIT + 5 {
            d.remember_closed(tab(&i.to_string()));
        }
        assert_eq!(d.closed_tabs.len(), CLOSED_TABS_LIMIT);
        let huge = ClosedTab { kind: ClosedKind::Query, sql: Some("x".repeat(HISTORY_SQL_LIMIT + 1)), ..tab("q") };
        d.remember_closed(huge);
        assert_ne!(d.closed_tabs[0].table.name, "q", "oversized SQL isn't kept");
        // Round-trips, and files from before closed tabs existed still load.
        let back: Data = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(back.closed_tabs, d.closed_tabs);
        let old: Data = serde_json::from_str(r#"{"connections": []}"#).unwrap();
        assert!(old.closed_tabs.is_empty());
    }
    use crate::db::Engine;

    fn temp_path(tag: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("nidoran-store-{tag}-{}", std::process::id()))
            .join(FILE)
    }

    #[test]
    fn round_trips_and_keeps_corrupt_files() {
        let path = temp_path("rt");
        assert_eq!(load_from(&path), Data::default(), "missing file loads as empty");

        let mut data = Data::default();
        let p = data.add_project("Work");
        data.upsert(ConnConfig { name: "prod".into(), project: Some(p), password: "p@ss/:#".into(), ..Default::default() });
        data.upsert(ConnConfig { engine: Engine::Sqlite, database: "/tmp/a.db".into(), ..Default::default() });
        save_to(&path, &data).unwrap();
        assert_eq!(load_from(&path), data);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        fs::write(&path, "{not json").unwrap();
        assert_eq!(load_from(&path), Data::default());
        let backup = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.to_string_lossy().ends_with(".bak"))
            .unwrap();
        assert_eq!(fs::read_to_string(backup).unwrap(), "{not json");

        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn deleted_connection_ids_are_not_reused() {
        let mut data = Data::default();
        let a = data.upsert(ConnConfig { name: "a".into(), ..Default::default() });
        let b = data.upsert(ConnConfig { name: "b".into(), ..Default::default() });
        let tab = ClosedTab {
            conn: b,
            kind: ClosedKind::Query,
            table: TableRef { database: "db".into(), schema: None, name: String::new(), display: "Query".into() },
            sql: Some("select 1".into()),
            saved: None,
            filter: Vec::new(),
        };
        data.remember_closed(tab.clone());
        data.open_tabs = vec![tab];
        data.active_open = Some(0);
        data.remove_connection(b);
        assert!(data.closed_tabs.is_empty() && data.open_tabs.is_empty() && data.active_open.is_none());
        let c = data.upsert(ConnConfig { name: "c".into(), ..Default::default() });
        assert!(c > b && c > a);
    }

    #[test]
    fn exports_without_secrets_unless_asked() {
        let mut data = Data::default();
        let mut a = ConnConfig { name: "a".into(), password: "hunter2".into(), ..Default::default() };
        a.ssh.password = "sshpw".into();
        a.ssh.passphrase = "keypass".into();
        a.ssh.key_file = "/home/me/.ssh/id_ed25519".into();
        data.upsert(a);
        data.upsert(ConnConfig {
            use_url: true,
            url: "postgres://me:p%40ss:w@db.example.com:5432/app?sslmode=require".into(),
            ..Default::default()
        });
        data.upsert(ConnConfig { use_url: true, url: "sqlite:///tmp/a.db".into(), ..Default::default() });

        let safe = export(&data, false, true);
        assert_eq!(safe.connections[0].password, "");
        assert_eq!(safe.connections[1].url, "postgres://me@db.example.com:5432/app?sslmode=require");
        assert_eq!(safe.connections[2].url, "sqlite:///tmp/a.db");
        assert_eq!(strip_url_password("mysql://u:a/b@h/db?password=x&ssl=1"), "mysql://u@h/db?ssl=1");
        assert_eq!(strip_url_password("redis://:secret@h:6379/0"), "redis://@h:6379/0");
        let text = serde_json::to_string(&safe).unwrap();
        for secret in ["hunter2", "sshpw", "keypass", "p%40ss"] {
            assert!(!text.contains(secret), "{secret} leaked");
        }
        assert_eq!(safe.connections[0].ssh.key_file, "/home/me/.ssh/id_ed25519", "paths are kept");
        assert_eq!(export(&data, true, true), data);

        // The export is a normal config file: it loads back as is.
        let path = temp_path("export");
        export_to(&path, &safe).unwrap();
        assert_eq!(load_from(&path), safe);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn pins_toggle_and_go_with_their_connection() {
        let mut data = Data::default();
        let a = data.upsert(ConnConfig::default());
        let pin = Pin { conn: a, database: "app".into(), name: "users".into() };
        data.toggle_pin(pin.clone());
        assert!(data.is_pinned(&pin));
        data.toggle_pin(pin.clone());
        assert!(!data.is_pinned(&pin));
        data.toggle_pin(pin.clone());
        data.remove_connection(a);
        assert!(data.pins.is_empty());
    }

    #[test]
    fn connections_inherit_project_color() {
        let mut data = Data::default();
        let p = data.add_project("Work");
        let a = data.upsert(ConnConfig { project: Some(p), ..Default::default() });
        let b = data.upsert(ConnConfig::default());
        assert_eq!(data.color_of(a), None);
        data.set_color(p, Some("#e5484d".into()));
        assert_eq!(data.color_of(a).as_deref(), Some("#e5484d"));
        data.set_color(a, Some("#6fbf73".into()));
        assert_eq!(data.color_of(a).as_deref(), Some("#6fbf73"), "own colour wins");
        assert_eq!(data.color_of(b), None);
        // Older files without colours still load.
        let old: Project = serde_json::from_str(r#"{"id":1,"name":"x"}"#).unwrap();
        assert_eq!(old.color, None);
    }

    #[test]
    fn loads_legacy_list_and_assigns_ids() {
        let path = temp_path("legacy");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"[{"name":"a","engine":"mysql"},{"name":"b"}]"#).unwrap();
        let data = load_from(&path);
        let ids: Vec<u64> = data.connections.iter().map(|c| c.id).collect();
        assert_eq!(ids, [1, 2]);
        assert_eq!(data.connections[0].engine, Engine::MySql);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn groups_moves_and_ungroups() {
        let mut d = Data::default();
        let work = d.add_project("Work");
        let home = d.add_project("Home");
        let a = d.upsert(ConnConfig { name: "a".into(), project: Some(work), ..Default::default() });
        let b = d.upsert(ConnConfig { name: "b".into(), project: Some(work), ..Default::default() });
        let c = d.upsert(ConnConfig { name: "c".into(), ..Default::default() });
        let names = |d: &Data| d.connections.iter().map(|c| c.name.clone()).collect::<Vec<_>>();

        // Updating keeps the id and position.
        assert_eq!(d.upsert(ConnConfig { id: a, name: "a2".into(), project: Some(work), ..Default::default() }), a);
        assert_eq!(names(&d), ["a2", "b", "c"]);

        // Drop c onto a: c joins Work, placed before a.
        d.move_connection(c, Some(work), Some(a));
        assert_eq!(names(&d), ["c", "a2", "b"]);
        assert_eq!(d.connections[0].project, Some(work));

        // Drop b onto the Home header: joins Home at the end.
        d.move_connection(b, Some(home), None);
        assert_eq!(d.connections[2].project, Some(home));

        // Reorder projects, then delete Work: its connections survive ungrouped.
        d.move_project(home, Some(work));
        assert_eq!(d.projects[0].id, home);
        d.remove_project(work);
        assert!(d.connections.iter().filter(|c| c.name != "b").all(|c| c.project.is_none()));
        assert_eq!(d.connections.len(), 3);

        // Unknown project ids are ignored.
        d.move_connection(c, Some(999), None);
        assert_eq!(d.connections.iter().find(|x| x.id == c).unwrap().project, None);

        d.rename_project(home, "  ");
        assert_eq!(d.project(home).unwrap().name, "Home", "blank rename is ignored");
        d.toggle_project(home);
        assert!(d.project(home).unwrap().collapsed);
    }

    #[test]
    fn saves_renames_and_forgets_queries() {
        let mut d = Data::default();
        let c = d.upsert(ConnConfig::default());
        let a = d.save_query(None, c, "app", " ", "SELECT 1");
        assert_eq!(d.queries[0].name, "Query 1", "blank name gets a default");
        assert_eq!(d.save_query(Some(a), c, "other", "ignored", "SELECT 2"), a, "saving again overwrites");
        assert_eq!((d.queries[0].sql.as_str(), d.queries[0].database.as_str()), ("SELECT 2", "other"));
        d.rename_query(a, "  Totals ");
        d.rename_query(a, "");
        assert_eq!(d.queries[0].name, "Totals");

        for i in 0..HISTORY_LIMIT + 5 {
            d.push_history(HistoryEntry { conn: c, database: "app".into(), sql: format!("SELECT {i}"), at: 0, millis: 1, error: None, starred: i == 0 });
        }
        assert_eq!(d.history.len(), HISTORY_LIMIT);
        assert_eq!(d.history[0].sql, format!("SELECT {}", HISTORY_LIMIT + 4), "newest first");
        assert_eq!(d.history.last().unwrap().sql, "SELECT 0", "the starred first run is kept");
        assert!(!d.history.iter().any(|h| h.sql == "SELECT 1"));

        // Older files without these lists still load.
        let old: Data = serde_json::from_str(r#"{"connections":[]}"#).unwrap();
        assert!(old.queries.is_empty() && old.history.is_empty());

        d.remove_connection(c);
        assert!(d.queries.is_empty() && d.history.is_empty());
        let b = d.save_query(None, c, "app", "x", "");
        d.delete_query(b);
        assert!(d.queries.is_empty());
    }
}
