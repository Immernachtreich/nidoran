//! Database connections. Each engine uses its typed sqlx driver so passwords
//! with special characters never pass through a URL we build ourselves.

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, Serialize};
use sqlx::{
    mysql::{MySqlConnectOptions, MySqlConnection, MySqlPool, MySqlPoolOptions},
    postgres::{PgConnectOptions, PgConnection, PgPool, PgPoolOptions},
    sqlite::{SqliteConnectOptions, SqliteConnection, SqlitePool, SqlitePoolOptions},
    Connection,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: u32 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Postgres,
    MySql,
    Sqlite,
    /// Not SQL: sessions hold a [`crate::rediskv::Redis`], not a [`Pool`].
    Redis,
    /// Not SQL: sessions hold a [`crate::mongo::Mongo`], not a [`Pool`].
    Mongo,
}

impl Engine {
    pub const ALL: [Self; 5] = [Self::Postgres, Self::MySql, Self::Sqlite, Self::Redis, Self::Mongo];

    pub fn label(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::MySql => "MySQL",
            Self::Sqlite => "SQLite",
            Self::Redis => "Redis",
            Self::Mongo => "MongoDB",
        }
    }

    /// Postgres, MySQL and SQLite: everything that goes through [`Pool`].
    pub fn is_sql(self) -> bool {
        matches!(self, Self::Postgres | Self::MySql | Self::Sqlite)
    }

    /// Engine named by a connection URL's scheme.
    pub fn from_url(url: &str) -> Option<Self> {
        let (scheme, _) = url.trim().split_once(':')?;
        match scheme.to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => Some(Self::Postgres),
            "mysql" | "mariadb" => Some(Self::MySql),
            "sqlite" => Some(Self::Sqlite),
            "redis" | "rediss" => Some(Self::Redis),
            "mongodb" | "mongodb+srv" => Some(Self::Mongo),
            _ => None,
        }
    }

    fn default_port(self) -> &'static str {
        match self {
            Self::Postgres => "5432",
            Self::MySql => "3306",
            Self::Sqlite => "",
            Self::Redis => "6379",
            Self::Mongo => "27017",
        }
    }

    fn default_user(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::MySql => "root",
            Self::Sqlite | Self::Redis | Self::Mongo => "",
        }
    }
}

/// What the user typed into the connection form. `database` is the file path for SQLite.
/// With `use_url` set, only `name` and `url` matter and `engine` follows the URL's scheme.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ConnConfig {
    /// Stable id for the sidebar; 0 until first saved.
    pub id: u64,
    /// Id of the project this connection is grouped under.
    pub project: Option<u64>,
    pub name: String,
    pub engine: Engine,
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: String,
    pub database: String,
    pub use_url: bool,
    pub url: String,
    /// Label colour (CSS hex), see [`crate::app::COLORS`].
    pub color: Option<String>,
    pub ssh: SshConfig,
    pub ssl: SslConfig,
    /// Guard against changing data by mistake.
    pub safety: Safety,
}

/// How careful to be with a connection's data.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Safety {
    #[default]
    Off,
    /// Production: confirm every statement that can change data; tabs are marked.
    Confirm,
    /// Writes are refused, by the server too (read-only sessions).
    ReadOnly,
}

impl Safety {
    pub const ALL: [Safety; 3] = [Safety::Off, Safety::Confirm, Safety::ReadOnly];

    pub fn label(self) -> &'static str {
        match self {
            Safety::Off => "Normal",
            Safety::Confirm => "Production: confirm changes",
            Safety::ReadOnly => "Read-only",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Safety::Off => "off",
            Safety::Confirm => "confirm",
            Safety::ReadOnly => "readonly",
        }
    }
}

/// How to log in to the SSH server.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshAuth {
    #[default]
    Password,
    /// A private key file, optionally encrypted with `passphrase`.
    Key,
    /// Keys held by the running ssh-agent (`SSH_AUTH_SOCK`).
    Agent,
}

/// Reach the database through an SSH tunnel (see [`crate::ssh`]).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SshConfig {
    pub enabled: bool,
    pub host: String,
    pub port: String,
    /// Jump host, `host` or `host:port`; empty for none.
    pub bastion: String,
    pub auth: SshAuth,
    pub user: String,
    pub password: String,
    pub key_file: String,
    pub passphrase: String,
}

impl Default for SshConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: "22".into(),
            bastion: String::new(),
            auth: SshAuth::Password,
            user: String::new(),
            password: String::new(),
            key_file: String::new(),
            passphrase: String::new(),
        }
    }
}

/// TLS settings. Paths to PEM files; empty means unused.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SslConfig {
    pub enabled: bool,
    pub ca_cert: String,
    pub client_cert: String,
    pub client_key: String,
    /// Reject a server certificate the CA can't vouch for (and, without a tunnel,
    /// one issued for another host name).
    pub verify: bool,
}

impl Default for ConnConfig {
    fn default() -> Self {
        Self {
            id: 0,
            project: None,
            name: String::new(),
            engine: Engine::Postgres,
            host: "localhost".into(),
            port: Engine::Postgres.default_port().into(),
            user: Engine::Postgres.default_user().into(),
            password: String::new(),
            database: String::new(),
            use_url: false,
            url: String::new(),
            color: None,
            ssh: SshConfig::default(),
            ssl: SslConfig::default(),
            safety: Safety::Off,
        }
    }
}

impl ConnConfig {
    /// Switch engine, swapping port and user only if they still hold the old engine's defaults.
    pub fn set_engine(&mut self, engine: Engine) {
        if self.port == self.engine.default_port() {
            self.port = engine.default_port().into();
        }
        if self.user == self.engine.default_user() {
            self.user = engine.default_user().into();
        }
        self.engine = engine;
    }

    pub fn set_url(&mut self, url: String) {
        if let Some(engine) = Engine::from_url(&url) {
            self.engine = engine;
        }
        self.url = url;
    }

    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        if self.use_url && self.engine != Engine::Sqlite {
            return self.address();
        }
        match self.engine {
            Engine::Sqlite => self
                .address()
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("SQLite")
                .to_string(),
            _ if self.user.trim().is_empty() => self.host.trim().to_string(),
            _ => format!("{}@{}", self.user.trim(), self.host.trim()),
        }
    }

    /// Where the connection points, never including the password.
    pub fn address(&self) -> String {
        match (self.use_url, self.engine) {
            (true, _) => url_address(&self.url).to_string(),
            (false, Engine::Sqlite) => self.database.clone(),
            (false, _) => format!("{}:{}", self.host.trim(), self.port.trim()),
        }
    }

    /// Search over what the sidebar shows plus the database name. Never looks at
    /// the password or raw URL. `query` must already be lowercase.
    pub fn matches(&self, query: &str) -> bool {
        let db = if self.use_url { "" } else { self.database.as_str() };
        [self.display_name().as_str(), &self.address(), self.engine.label(), db]
            .iter()
            .any(|s| s.to_lowercase().contains(query))
    }

    /// Database to show first after connecting: the one named, SQLite's `main`, or
    /// Redis' db 0.
    pub fn default_database(&self) -> Option<String> {
        match self.engine {
            Engine::Sqlite => Some("main".into()),
            Engine::Redis if self.use_url => Some(crate::rediskv::url_db(&self.url).to_string()),
            Engine::Redis => Some(self.database().unwrap_or("0").to_string()),
            _ => self.database().map(String::from),
        }
    }

    pub fn database(&self) -> Option<&str> {
        Some(self.database.trim()).filter(|d| !d.is_empty())
    }

    pub(crate) fn port(&self) -> Result<u16, String> {
        self.port
            .trim()
            .parse()
            .map_err(|_| format!("Invalid port \"{}\"", self.port))
    }

    fn options(&self) -> Result<Options, String> {
        if self.use_url {
            return Options::from_url(&self.url);
        }
        Ok(match self.engine {
            Engine::Postgres => {
                let mut opts = PgConnectOptions::new()
                    .host(self.host.trim())
                    .port(self.port()?)
                    .username(self.user.trim())
                    .password(&self.password);
                if let Some(db) = self.database() {
                    opts = opts.database(db);
                }
                Options::Postgres(opts)
            }
            Engine::MySql => {
                let mut opts = MySqlConnectOptions::new()
                    .host(self.host.trim())
                    .port(self.port()?)
                    .username(self.user.trim())
                    .password(&self.password);
                if let Some(db) = self.database() {
                    opts = opts.database(db);
                }
                Options::MySql(opts)
            }
            Engine::Sqlite => {
                let path = self.database().ok_or("Database file is required")?;
                Options::Sqlite(SqliteConnectOptions::new().filename(path))
            }
            Engine::Redis | Engine::Mongo => return Err(format!("{} isn't a SQL database", self.engine.label())),
        })
    }
}

/// Host (or SQLite path) of a URL with credentials and query stripped:
/// `postgres://u:p@db.x:5432/app?sslmode=require` gives `db.x:5432`.
fn url_address(url: &str) -> &str {
    let url = url.trim();
    let url = url.split('?').next().unwrap_or(url);
    if let Some(path) = url.strip_prefix("sqlite:") {
        return path.strip_prefix("//").unwrap_or(path);
    }
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    authority.rsplit_once('@').map_or(authority, |(_, host)| host)
}

enum Options {
    Postgres(PgConnectOptions),
    MySql(MySqlConnectOptions),
    Sqlite(SqliteConnectOptions),
}

impl Options {
    fn from_url(url: &str) -> Result<Self, String> {
        let url = url.trim();
        if url.is_empty() {
            return Err("Connection URL is required".into());
        }
        let engine = Engine::from_url(url)
            .ok_or("Unsupported URL. Use postgres://, mysql://, sqlite:, redis:// or mongodb://")?;
        let invalid = |e: sqlx::Error| format!("Invalid URL: {e}");
        Ok(match engine {
            Engine::Postgres => Self::Postgres(url.parse().map_err(invalid)?),
            Engine::MySql => Self::MySql(url.parse().map_err(invalid)?),
            Engine::Sqlite => Self::Sqlite(url.parse().map_err(invalid)?),
            Engine::Redis | Engine::Mongo => return Err(format!("{} isn't a SQL database", engine.label())),
        })
    }
}

/// A Postgres server: the pool for the connection's own database, plus a small pool per
/// other database browsed (a Postgres connection reaches one database), made on first use.
/// Browsing used to open (and handshake, through any SSH tunnel) a new connection per call.
#[derive(Clone)]
pub struct Pg {
    pool: PgPool,
    dbs: std::sync::Arc<std::sync::Mutex<HashMap<String, PgPool>>>,
}

impl std::ops::Deref for Pg {
    type Target = PgPool;
    fn deref(&self) -> &PgPool {
        &self.pool
    }
}

impl Pg {
    fn new(pool: PgPool) -> Self {
        Self { pool, dbs: Default::default() }
    }

    /// A pooled connection to `database`, for statements that leave no session state
    /// behind (raw SQL and query tabs get connections of their own).
    pub(crate) async fn conn(&self, database: &str) -> Result<sqlx::pool::PoolConnection<sqlx::Postgres>, sqlx::Error> {
        let pool = {
            let mut dbs = self.dbs.lock().unwrap_or_else(|e| e.into_inner());
            dbs.entry(database.to_string())
                .or_insert_with(|| {
                    PgPoolOptions::new()
                        .max_connections(3)
                        .min_connections(0)
                        .idle_timeout(Duration::from_secs(60))
                        .connect_lazy_with((*self.pool.connect_options()).clone().database(database))
                })
                .clone()
        };
        pool.acquire().await
    }

    pub async fn close(&self) {
        self.pool.close().await;
        let pools: Vec<PgPool> = self.dbs.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
        for p in pools {
            p.close().await;
        }
    }
}

/// A live connection pool. Cloning is cheap (shared handle).
#[derive(Clone)]
pub enum Pool {
    Postgres(Pg),
    MySql(MySqlPool),
    Sqlite(SqlitePool),
}

impl Pool {
    pub async fn close(&self) {
        match self {
            Self::Postgres(p) => p.close().await,
            Self::MySql(p) => p.close().await,
            Self::Sqlite(p) => p.close().await,
        }
    }
}

/// Open one real connection to surface the true error (a pool would hide it
/// behind "pool timed out"), read the server version, then hand back a lazy pool.
/// Also returns the SSH tunnel, if one is used; the pool only works while it is kept.
pub async fn connect(c: &ConnConfig) -> Result<(Pool, String, Option<crate::ssh::Tunnel>), String> {
    let opts = c.options()?;
    let attempt = async {
        let tunneled = c.ssh.enabled && c.engine != Engine::Sqlite;
        let (opts, tunnel) = match opts.target() {
            Some((host, port)) if tunneled => {
                let tunnel = crate::ssh::open(&c.ssh, &host, port).await?;
                (opts.via_local(tunnel.port), Some(tunnel))
            }
            Some((host, port)) => {
                let addr = crate::net::fastest_addr(&host, port).await.map_err(|e| e.to_string())?;
                (opts.pin_addr(addr.ip(), c.ssl.enabled && c.ssl.verify), None)
            }
            _ => (opts, None),
        };
        let opts = if c.ssl.enabled { opts.with_ssl(&c.ssl, tunneled) } else { opts };
        let read_only = c.safety == Safety::ReadOnly;
        let (pool, version) = open(opts.read_only(read_only), read_only).await?;
        Ok((pool, version, tunnel))
    };
    tokio::time::timeout(CONNECT_TIMEOUT, attempt)
        .await
        .map_err(|_| format!("Timed out after {}s", CONNECT_TIMEOUT.as_secs()))?
}

impl Options {
    /// Server host and port (not for SQLite).
    fn target(&self) -> Option<(String, u16)> {
        match self {
            Self::Postgres(o) => Some((o.get_host().to_string(), o.get_port())),
            Self::MySql(o) => Some((o.get_host().to_string(), o.get_port())),
            Self::Sqlite(_) => None,
        }
    }

    /// Make every session read-only on the server (MySQL: see [`open`]).
    fn read_only(self, on: bool) -> Self {
        match self {
            Self::Postgres(o) if on => Self::Postgres(o.options([("default_transaction_read_only", "on")])),
            Self::Sqlite(o) if on => Self::Sqlite(o.read_only(true)),
            s => s,
        }
    }

    /// Point at a local tunnel port instead of the server.
    fn via_local(self, port: u16) -> Self {
        match self {
            Self::Postgres(o) => Self::Postgres(o.host("127.0.0.1").port(port)),
            Self::MySql(o) => Self::MySql(o.host("127.0.0.1").port(port)),
            s => s,
        }
    }

    /// Connect to `ip` rather than resolving the host again (see `net::fastest_addr`).
    /// Postgres keeps the host name for TLS. MySQL has no separate address, so a
    /// connection that verifies the server's name keeps resolving it.
    fn pin_addr(self, ip: std::net::IpAddr, verify_name: bool) -> Self {
        match self {
            Self::Postgres(o) => Self::Postgres(o.hostaddr(ip)),
            Self::MySql(o) if !verify_name => Self::MySql(o.host(&ip.to_string())),
            s => s,
        }
    }

    /// Require TLS. Through a tunnel the host name is 127.0.0.1, so only the CA is checked.
    fn with_ssl(self, ssl: &SslConfig, tunneled: bool) -> Self {
        use sqlx::{mysql::MySqlSslMode, postgres::PgSslMode};
        let file = |p: &str| Some(p.trim().to_string()).filter(|p| !p.is_empty());
        match self {
            Self::Postgres(mut o) => {
                o = o.ssl_mode(match (ssl.verify, tunneled) {
                    (false, _) => PgSslMode::Require,
                    (true, true) => PgSslMode::VerifyCa,
                    (true, false) => PgSslMode::VerifyFull,
                });
                if let Some(p) = file(&ssl.ca_cert) {
                    o = o.ssl_root_cert(p);
                }
                if let Some(p) = file(&ssl.client_cert) {
                    o = o.ssl_client_cert(p);
                }
                if let Some(p) = file(&ssl.client_key) {
                    o = o.ssl_client_key(p);
                }
                Self::Postgres(o)
            }
            Self::MySql(mut o) => {
                o = o.ssl_mode(match (ssl.verify, tunneled) {
                    (false, _) => MySqlSslMode::Required,
                    (true, true) => MySqlSslMode::VerifyCa,
                    (true, false) => MySqlSslMode::VerifyIdentity,
                });
                if let Some(p) = file(&ssl.ca_cert) {
                    o = o.ssl_ca(p);
                }
                if let Some(p) = file(&ssl.client_cert) {
                    o = o.ssl_client_cert(p);
                }
                if let Some(p) = file(&ssl.client_key) {
                    o = o.ssl_client_key(p);
                }
                Self::MySql(o)
            }
            s => s,
        }
    }
}

/// MySQL has no connect option for it, so a read-only connection runs this on each new
/// session (pool connections and query tabs alike).
pub(crate) const MYSQL_READ_ONLY: &str = "SET SESSION TRANSACTION READ ONLY";

async fn open(opts: Options, read_only: bool) -> Result<(Pool, String), String> {
    let err = |e: sqlx::Error| e.to_string();
    match opts {
        Options::Postgres(opts) => {
            let mut conn = PgConnection::connect_with(&opts).await.map_err(err)?;
            let version: String = sqlx::query_scalar("SELECT version()")
                .fetch_one(&mut conn)
                .await
                .map_err(err)?;
            let _ = conn.close().await;
            let pool = PgPoolOptions::new()
                .max_connections(MAX_CONNECTIONS)
                .connect_lazy_with(opts);
            Ok((Pool::Postgres(Pg::new(pool)), version))
        }
        Options::MySql(opts) => {
            let mut conn = MySqlConnection::connect_with(&opts).await.map_err(err)?;
            let version: String = sqlx::query_scalar("SELECT version()")
                .fetch_one(&mut conn)
                .await
                .map_err(err)?;
            let _ = conn.close().await;
            let mut pool = MySqlPoolOptions::new().max_connections(MAX_CONNECTIONS);
            if read_only {
                pool = pool.after_connect(|conn, _| {
                    Box::pin(async move { sqlx::raw_sql(MYSQL_READ_ONLY).execute(conn).await.map(drop) })
                });
            }
            let pool = pool.connect_lazy_with(opts);
            Ok((Pool::MySql(pool), format!("MySQL {version}")))
        }
        Options::Sqlite(opts) => {
            let mut conn = SqliteConnection::connect_with(&opts).await.map_err(err)?;
            let version: String = sqlx::query_scalar("SELECT sqlite_version()")
                .fetch_one(&mut conn)
                .await
                .map_err(err)?;
            let _ = conn.close().await;
            let pool = SqlitePoolOptions::new()
                .max_connections(MAX_CONNECTIONS)
                .connect_lazy_with(opts);
            Ok((Pool::Sqlite(pool), format!("SQLite {version}")))
        }
    }
}

// ---------------------------------------------------------------------------
// Schema browsing
// ---------------------------------------------------------------------------

pub(crate) const BROWSE_TIMEOUT: Duration = Duration::from_secs(20);

/// name, type, rows, bytes, engine
type MySqlTableRow = (String, String, Option<i64>, Option<i64>, Option<String>);

/// System schemas left out of Postgres listings.
const PG_SYSTEM: &str = "n.nspname NOT IN ('pg_catalog', 'information_schema') AND n.nspname NOT LIKE 'pg\\_%'";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ObjectKind {
    Table,
    View,
    Procedure,
    Function,
    Trigger,
    Event,
}

impl ObjectKind {
    pub const ALL: [Self; 6] = [
        Self::Table,
        Self::View,
        Self::Procedure,
        Self::Function,
        Self::Trigger,
        Self::Event,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Table => "Tables",
            Self::View => "Views",
            Self::Procedure => "Procedures",
            Self::Function => "Functions",
            Self::Trigger => "Triggers",
            Self::Event => "Events",
        }
    }
}

/// A table, view, routine, trigger or event. `detail` is a short muted summary
/// such as "22 rows, 16.4 KB, InnoDB".
#[derive(Clone, PartialEq, Debug)]
pub struct DbObject {
    pub kind: ObjectKind,
    /// Display name, schema-qualified outside Postgres's `public`.
    pub name: String,
    pub detail: String,
    /// Postgres schema; `None` elsewhere.
    pub schema: Option<String>,
    /// Unqualified name, for building queries.
    pub table: String,
}

impl DbObject {
    fn new(kind: ObjectKind, name: String, detail: impl Into<String>) -> Self {
        Self { kind, table: name.clone(), name, detail: detail.into(), schema: None }
    }

    fn pg(kind: ObjectKind, schema: String, name: String, detail: impl Into<String>) -> Self {
        Self {
            kind,
            name: qualify(&schema, name.clone()),
            detail: detail.into(),
            schema: Some(schema),
            table: name,
        }
    }

    /// Where to read this object's rows from.
    pub fn table_ref(&self, database: &str) -> TableRef {
        TableRef {
            database: database.to_string(),
            schema: self.schema.clone(),
            name: self.table.clone(),
            display: self.name.clone(),
        }
    }
}

impl Pool {
    /// Databases on the server (attached databases for SQLite).
    pub async fn databases(&self) -> Result<Vec<String>, String> {
        let list = match self {
            Self::Postgres(p) => {
                sqlx::query_scalar(
                    "SELECT datname::text FROM pg_database \
                     WHERE datallowconn AND NOT datistemplate ORDER BY datname",
                )
                .fetch_all(&**p)
                .await
            }
            // CAST: MySQL 8 reports information_schema names as binary strings.
            Self::MySql(p) => {
                sqlx::query_scalar(
                    "SELECT CAST(SCHEMA_NAME AS CHAR) FROM information_schema.SCHEMATA \
                     ORDER BY SCHEMA_NAME",
                )
                .fetch_all(p)
                .await
            }
            Self::Sqlite(p) => {
                sqlx::query_scalar("SELECT name FROM pragma_database_list ORDER BY seq")
                    .fetch_all(p)
                    .await
            }
        };
        list.map_err(|e| e.to_string())
    }

    /// The `CREATE` statement of a view, routine, trigger or event in `database`, as the
    /// server reports it.
    pub async fn definition(&self, database: &str, object: &DbObject) -> Result<String, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.definition_inner(database, object))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("No definition found for {} (or no permission to read it)", object.name))
    }

    async fn definition_inner(&self, db: &str, o: &DbObject) -> Result<Option<String>, sqlx::Error> {
        use sqlx::{Column, Row};
        use ObjectKind::*;
        Ok(match self {
            Self::MySql(p) => {
                let kind = match o.kind {
                    Procedure => "PROCEDURE",
                    Function => "FUNCTION",
                    Trigger => "TRIGGER",
                    Event => "EVENT",
                    View => "VIEW",
                    Table => return Ok(None),
                };
                let sql = format!("SHOW CREATE {kind} {}.{}", quote_mysql(db), quote_mysql(&o.table));
                let row = sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).fetch_one(p).await?;
                // "Create Procedure", "Create Event", or a trigger's "SQL Original Statement";
                // NULL when the user may not read the body.
                let Some(i) = row.columns().iter().position(|c| {
                    let n = c.name();
                    n.starts_with("Create ") || n == "SQL Original Statement"
                }) else {
                    return Ok(None);
                };
                match row.try_get::<Option<String>, _>(i) {
                    Ok(v) => v,
                    Err(_) => row.try_get::<Option<Vec<u8>>, _>(i)?.map(|b| String::from_utf8_lossy(&b).into_owned()),
                }
            }
            Self::Postgres(p) => {
                let mut conn = p.conn(db).await?;
                let schema = o.schema.clone().unwrap_or_else(|| "public".into());
                // Overloads share a name; show them all. Statements end with `;` so the tab runs.
                let sql = match o.kind {
                    Procedure | Function => {
                        "SELECT string_agg(pg_get_functiondef(p.oid) || ';', E'\n\n' ORDER BY p.oid) \
                         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                         WHERE n.nspname = $1 AND p.proname = $2"
                    }
                    Trigger => {
                        "SELECT string_agg(pg_get_triggerdef(t.oid, true) || ';', E'\n\n' ORDER BY t.oid) \
                         FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                         JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE NOT t.tgisinternal AND n.nspname = $1 AND t.tgname = $2"
                    }
                    // Ends with `;` already.
                    View => {
                        "SELECT 'CREATE ' || CASE c.relkind WHEN 'm' THEN 'MATERIALIZED ' ELSE '' END || 'VIEW ' \
                         || quote_ident(n.nspname) || '.' || quote_ident(c.relname) || E' AS\n' || pg_get_viewdef(c.oid, true) \
                         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE c.relkind IN ('v', 'm') AND n.nspname = $1 AND c.relname = $2"
                    }
                    Table | Event => return Ok(None),
                };
                // The aggregates always return a row; the view query may return none.
                let def: Option<String> =
                    sqlx::query_scalar(sql).bind(&schema).bind(&o.table).fetch_optional(&mut *conn).await?.flatten();
                let _ = conn.close().await;
                def
            }
            Self::Sqlite(p) => {
                let kind = match o.kind {
                    Trigger => "trigger",
                    View => "view",
                    _ => return Ok(None),
                };
                let sql = format!("SELECT sql FROM {}.sqlite_master WHERE type = ? AND name = ?", quote_ident(db));
                sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql))
                    .bind(kind)
                    .bind(&o.table)
                    .fetch_optional(p)
                    .await?
                    .flatten()
                    .map(|s| format!("{s};"))
            }
        })
    }

    /// Tables, views, routines, triggers and events in `database`.
    pub async fn objects(&self, database: &str) -> Result<Vec<DbObject>, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.objects_inner(database))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn objects_inner(&self, db: &str) -> Result<Vec<DbObject>, sqlx::Error> {
        use ObjectKind::*;
        let mut out = Vec::new();
        match self {
            Self::MySql(p) => {
                let tables: Vec<MySqlTableRow> =
                    sqlx::query_as(
                        "SELECT CAST(TABLE_NAME AS CHAR), CAST(TABLE_TYPE AS CHAR), \
                         CAST(TABLE_ROWS AS SIGNED), CAST(DATA_LENGTH + INDEX_LENGTH AS SIGNED), \
                         CAST(ENGINE AS CHAR) \
                         FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                    )
                    .bind(db)
                    .fetch_all(p)
                    .await?;
                for (name, kind, rows, size, engine) in tables {
                    out.push(if kind.contains("VIEW") {
                        DbObject::new(View, name, "")
                    } else {
                        DbObject::new(Table, name, table_detail(rows, size, engine.as_deref()))
                    });
                }

                let routines: Vec<(String, String)> = sqlx::query_as(
                    "SELECT CAST(ROUTINE_NAME AS CHAR), CAST(ROUTINE_TYPE AS CHAR) \
                     FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME",
                )
                .bind(db)
                .fetch_all(p)
                .await?;
                for (name, kind) in routines {
                    let kind = if kind == "PROCEDURE" { Procedure } else { Function };
                    out.push(DbObject::new(kind, name, ""));
                }

                let triggers: Vec<(String, String, String, String)> = sqlx::query_as(
                    "SELECT CAST(TRIGGER_NAME AS CHAR), CAST(ACTION_TIMING AS CHAR), \
                     CAST(EVENT_MANIPULATION AS CHAR), CAST(EVENT_OBJECT_TABLE AS CHAR) \
                     FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME",
                )
                .bind(db)
                .fetch_all(p)
                .await?;
                for (name, timing, event, table) in triggers {
                    let detail = format!("{} {} on {table}", timing.to_lowercase(), event.to_lowercase());
                    out.push(DbObject::new(Trigger, name, detail));
                }

                let events: Vec<(String, String)> = sqlx::query_as(
                    "SELECT CAST(EVENT_NAME AS CHAR), CAST(STATUS AS CHAR) \
                     FROM information_schema.EVENTS WHERE EVENT_SCHEMA = ? ORDER BY EVENT_NAME",
                )
                .bind(db)
                .fetch_all(p)
                .await?;
                for (name, status) in events {
                    out.push(DbObject::new(Event, name, status.to_lowercase()));
                }
            }

            // A Postgres connection only sees the database it opened, so browse
            // `db` over its own short-lived connection.
            Self::Postgres(p) => {
                let mut conn = p.conn(db).await?;

                let relations: Vec<(String, String, String, i64, i64)> = sqlx::query_as(
                    sqlx::AssertSqlSafe(format!(
                        "SELECT n.nspname::text, c.relname::text, c.relkind::text, \
                         c.reltuples::bigint, pg_total_relation_size(c.oid) \
                         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE c.relkind IN ('r', 'p', 'v', 'm') AND {PG_SYSTEM} \
                         ORDER BY n.nspname, c.relname"
                    )),
                )
                .fetch_all(&mut *conn)
                .await?;
                for (schema, name, kind, rows, size) in relations {
                    out.push(match kind.as_str() {
                        "v" => DbObject::pg(View, schema, name, ""),
                        "m" => DbObject::pg(View, schema, name, "materialized"),
                        // reltuples is -1 until the table is first analyzed
                        _ => DbObject::pg(Table, schema, name, table_detail(Some(rows).filter(|r| *r >= 0), Some(size), None)),
                    });
                }

                // Extension-owned routines (e.g. PostGIS's thousands) are left out.
                let routines: Vec<(String, String, String)> = sqlx::query_as(
                    sqlx::AssertSqlSafe(format!(
                        "SELECT n.nspname::text, p.proname::text, p.prokind::text \
                         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                         WHERE p.prokind IN ('f', 'p') AND {PG_SYSTEM} \
                         AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.objid = p.oid AND d.deptype = 'e') \
                         ORDER BY n.nspname, p.proname"
                    )),
                )
                .fetch_all(&mut *conn)
                .await?;
                for (schema, name, kind) in routines {
                    let kind = if kind == "p" { Procedure } else { Function };
                    out.push(DbObject::pg(kind, schema, name, ""));
                }

                let triggers: Vec<(String, String, String)> = sqlx::query_as(
                    sqlx::AssertSqlSafe(format!(
                        "SELECT n.nspname::text, t.tgname::text, c.relname::text \
                         FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                         JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE NOT t.tgisinternal AND {PG_SYSTEM} \
                         ORDER BY n.nspname, t.tgname"
                    )),
                )
                .fetch_all(&mut *conn)
                .await?;
                for (schema, name, table) in triggers {
                    out.push(DbObject::pg(Trigger, schema, name, format!("on {table}")));
                }

                let _ = conn.close().await;
            }

            Self::Sqlite(p) => {
                let rows: Vec<(String, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT type, name, tbl_name FROM {}.sqlite_master \
                     WHERE type IN ('table', 'view', 'trigger') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' \
                     ORDER BY name",
                    quote_ident(db)
                )))
                .fetch_all(p)
                .await?;
                for (kind, name, table) in rows {
                    out.push(match kind.as_str() {
                        "view" => DbObject::new(View, name, ""),
                        "trigger" => DbObject::new(Trigger, name, format!("on {table}")),
                        _ => DbObject::new(Table, name, ""),
                    });
                }
            }
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Table data
// ---------------------------------------------------------------------------

/// Rows fetched per page.
pub const PAGE_SIZE: usize = 200;

/// Cells per page: wide tables get fewer rows per page, since the webview's cost (and lag)
/// grows with the number of cells on screen, not rows.
const PAGE_CELLS: usize = 6000;

/// Rows per page for a table with `columns` columns: at most [`PAGE_SIZE`], at least 50.
pub fn page_rows(columns: usize) -> usize {
    (PAGE_CELLS / columns.max(1)).clamp(50, PAGE_SIZE)
}
/// Cells longer than this are cut off in SQL, so one huge value can't stall the grid.
const CELL_LIMIT: u32 = 500;
/// JSON is kept far longer so the JSON viewer gets a complete, parseable value.
// shortcut: very large JSON values still get cut (and show as invalid in the viewer);
// fetch the single value on demand if that matters.
const JSON_LIMIT: u32 = 256 * 1024;
/// Leading bytes of a binary value shown as hex.
const BINARY_PREVIEW: u32 = 32;

/// A table or view to read rows from.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct TableRef {
    pub database: String,
    pub schema: Option<String>,
    pub name: String,
    /// How the sidebar shows it.
    pub display: String,
}

/// Row order for a table page.
#[derive(Clone, PartialEq, Debug)]
pub struct Sort {
    pub column: String,
    pub descending: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Column {
    pub name: String,
    pub data_type: String,
}

/// One page of rows. Every value arrives as text (`None` is SQL NULL): it is cast in
/// SQL, so types sqlx can't decode here (numeric, timestamps, uuid…) still display.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Page {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    pub has_more: bool,
}

impl Pool {
    /// Up to [`page_rows`] rows of `table` matching every filter, starting at row `offset`.
    /// When sorted, `tiebreak` (the primary key) orders rows with equal sort values, so pages
    /// neither repeat nor skip rows.
    pub async fn page(
        &self,
        table: &TableRef,
        offset: usize,
        filters: &[Filter],
        sort: Option<&Sort>,
        tiebreak: &[String],
    ) -> Result<Page, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.page_inner(table, offset, filters, sort, tiebreak))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn page_inner(
        &self,
        t: &TableRef,
        offset: usize,
        filters: &[Filter],
        sort: Option<&Sort>,
        tiebreak: &[String],
    ) -> Result<Page, sqlx::Error> {
        use sqlx::Row;
        // Unsorted, MySQL (InnoDB) and SQLite page in key / rowid order anyway; Postgres has
        // no natural order (an updated row moves), so it pages by the primary key when known.
        // Sorts by the column itself, not its text cast, so numbers and dates order properly.
        let order = |quote: fn(&str) -> String, by_key: bool| match sort {
            Some(s) => {
                let mut keys = vec![format!("{} {}", quote(&s.column), if s.descending { "DESC" } else { "ASC" })];
                keys.extend(tiebreak.iter().filter(|k| **k != s.column).map(|k| quote(k)));
                format!(" ORDER BY {}", keys.join(", "))
            }
            None if by_key && !tiebreak.is_empty() => {
                format!(" ORDER BY {}", tiebreak.iter().map(|k| quote(k)).collect::<Vec<_>>().join(", "))
            }
            None => String::new(),
        };
        let window = |columns: usize| format!("LIMIT {} OFFSET {offset}", page_rows(columns) + 1);
        let (columns, rows): (Vec<Column>, Vec<Vec<Option<String>>>) = match self {
            Self::MySql(p) => {
                let cols: Vec<(String, String, String)> = sqlx::query_as(
                    "SELECT CAST(COLUMN_NAME AS CHAR), CAST(COLUMN_TYPE AS CHAR), CAST(DATA_TYPE AS CHAR) \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                let select: Vec<String> =
                    cols.iter().map(|(name, ty, base)| select_expr(Engine::MySql, name, ty, base, false)).collect();
                let types = cols.iter().map(|(n, t, _)| (n.as_str(), t.as_str())).collect();
                let (filter_sql, params) = where_clause(Engine::MySql, filters, &types)?;
                let rows = if select.is_empty() {
                    Vec::new()
                } else {
                    let sql = format!(
                        "SELECT {} FROM {}.{}{filter_sql}{} {}",
                        select.join(", "),
                        quote_mysql(&t.database),
                        quote_mysql(&t.name),
                        order(quote_mysql, false),
                        window(select.len()),
                    );
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                    for param in params {
                        query = query.bind(param);
                    }
                    let rows = query.fetch_all(p).await?;
                    rows.iter()
                        .map(|r| (0..cols.len()).map(|i| r.try_get(i)).collect())
                        .collect::<Result<_, _>>()?
                };
                let columns = cols.into_iter().map(|(name, data_type, _)| Column { name, data_type }).collect();
                (columns, rows)
            }

            Self::Postgres(p) => {
                // Like objects(), a Postgres database needs its own connection.
                let mut conn = p.conn(&t.database).await?;
                let relation = match &t.schema {
                    Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(&t.name)),
                    None => quote_ident(&t.name),
                };
                let cols: Vec<(String, String)> = sqlx::query_as(
                    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) \
                     FROM pg_attribute a WHERE a.attrelid = $1::regclass \
                     AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                )
                .bind(&relation)
                .fetch_all(&mut *conn)
                .await?;
                let select: Vec<String> =
                    cols.iter().map(|(name, ty)| select_expr(Engine::Postgres, name, ty, ty, false)).collect();
                let rows = if select.is_empty() {
                    Vec::new()
                } else {
                    let types = cols.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
                    let (filter_sql, params) = where_clause(Engine::Postgres, filters, &types)?;
                    let sql = format!(
                        "SELECT {} FROM {relation}{filter_sql}{} {}",
                        select.join(", "),
                        order(quote_ident, true),
                        window(select.len())
                    );
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                    for param in params {
                        query = query.bind(param);
                    }
                    let rows = query.fetch_all(&mut *conn).await?;
                    rows.iter()
                        .map(|r| (0..cols.len()).map(|i| r.try_get(i)).collect())
                        .collect::<Result<_, _>>()?
                };
                let _ = conn.close().await;
                let columns = cols.into_iter().map(|(name, data_type)| Column { name, data_type }).collect();
                (columns, rows)
            }

            Self::Sqlite(p) => {
                let cols: Vec<(String, String)> =
                    sqlx::query_as("SELECT name, type FROM pragma_table_info(?1, ?2) ORDER BY cid")
                        .bind(&t.name)
                        .bind(&t.database)
                        .fetch_all(p)
                        .await?;
                let select: Vec<String> =
                    cols.iter().map(|(name, ty)| select_expr(Engine::Sqlite, name, ty, ty, false)).collect();
                let rows = if select.is_empty() {
                    Vec::new()
                } else {
                    let types = cols.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
                    let (filter_sql, params) = where_clause(Engine::Sqlite, filters, &types)?;
                    let sql = format!(
                        "SELECT {} FROM {}.{}{filter_sql}{} {}",
                        select.join(", "),
                        quote_ident(&t.database),
                        quote_ident(&t.name),
                        order(quote_ident, false),
                        window(select.len()),
                    );
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                    for param in params {
                        query = query.bind(param);
                    }
                    let rows = query.fetch_all(p).await?;
                    rows.iter()
                        .map(|r| (0..cols.len()).map(|i| r.try_get(i)).collect())
                        .collect::<Result<_, _>>()?
                };
                let columns = cols.into_iter().map(|(name, data_type)| Column { name, data_type }).collect();
                (columns, rows)
            }
        };
        let mut rows = rows;
        let limit = page_rows(columns.len());
        let has_more = rows.len() > limit;
        rows.truncate(limit);
        Ok(Page { columns, rows, has_more })
    }
}

/// An aggregate over one column for the grouped view.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Agg {
    Count,
    Sum,
    Min,
    Max,
    Avg,
}

impl Agg {
    pub const ALL: [Self; 5] = [Self::Count, Self::Sum, Self::Min, Self::Max, Self::Avg];

    pub fn label(self) -> &'static str {
        match self {
            Self::Count => "Count",
            Self::Sum => "Sum",
            Self::Min => "Min",
            Self::Max => "Max",
            Self::Avg => "Avg",
        }
    }

    /// Sum and average only make sense on numbers.
    pub fn numeric_only(self) -> bool {
        matches!(self, Self::Sum | Self::Avg)
    }
}

impl Pool {
    /// The filtered rows of `t` grouped by `group` (all of them as one group when empty),
    /// with a row count per group and each of `aggs`, biggest groups first.
    pub async fn aggregate(
        &self,
        t: &TableRef,
        filters: &[Filter],
        group: &[String],
        aggs: &[(Agg, String)],
    ) -> Result<QueryOutput, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.aggregate_inner(t, filters, group, aggs))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn aggregate_inner(
        &self,
        t: &TableRef,
        filters: &[Filter],
        group: &[String],
        aggs: &[(Agg, String)],
    ) -> Result<QueryOutput, sqlx::Error> {
        use sqlx::Row;
        let (columns, mut rows): (Vec<String>, Vec<Vec<Option<String>>>) = match self {
            Self::MySql(p) => {
                let cols: Vec<(String, String, String)> = sqlx::query_as(
                    "SELECT CAST(COLUMN_NAME AS CHAR), CAST(COLUMN_TYPE AS CHAR), CAST(DATA_TYPE AS CHAR) \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?;
                let from = format!("{}.{}", quote_mysql(&t.database), quote_mysql(&t.name));
                let (sql, params, columns) = aggregate_sql(Engine::MySql, &from, &cols, filters, group, aggs)?;
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for param in params {
                    query = query.bind(param);
                }
                let rows = query.fetch_all(p).await?;
                let rows = rows.iter().map(|r| (0..columns.len()).map(|i| r.try_get(i)).collect()).collect::<Result<_, _>>()?;
                (columns, rows)
            }
            Self::Postgres(p) => {
                let mut conn = p.conn(&t.database).await?;
                let relation = match &t.schema {
                    Some(schema) => format!("{}.{}", quote_ident(schema), quote_ident(&t.name)),
                    None => quote_ident(&t.name),
                };
                let cols: Vec<(String, String)> = sqlx::query_as(
                    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) \
                     FROM pg_attribute a WHERE a.attrelid = $1::regclass \
                     AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                )
                .bind(&relation)
                .fetch_all(&mut *conn)
                .await?;
                let cols: Vec<(String, String, String)> = cols.into_iter().map(|(n, ty)| (n, ty.clone(), ty)).collect();
                let (sql, params, columns) = aggregate_sql(Engine::Postgres, &relation, &cols, filters, group, aggs)?;
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for param in params {
                    query = query.bind(param);
                }
                let rows = query.fetch_all(&mut *conn).await;
                let _ = conn.close().await;
                let rows = rows?.iter().map(|r| (0..columns.len()).map(|i| r.try_get(i)).collect()).collect::<Result<_, _>>()?;
                (columns, rows)
            }
            Self::Sqlite(p) => {
                let cols: Vec<(String, String)> =
                    sqlx::query_as("SELECT name, type FROM pragma_table_info(?1, ?2) ORDER BY cid")
                        .bind(&t.name)
                        .bind(&t.database)
                        .fetch_all(p)
                        .await?;
                let cols: Vec<(String, String, String)> = cols.into_iter().map(|(n, ty)| (n, ty.clone(), ty)).collect();
                let from = format!("{}.{}", quote_ident(&t.database), quote_ident(&t.name));
                let (sql, params, columns) = aggregate_sql(Engine::Sqlite, &from, &cols, filters, group, aggs)?;
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
                for param in params {
                    query = query.bind(param);
                }
                let rows = query.fetch_all(p).await?;
                let rows = rows.iter().map(|r| (0..columns.len()).map(|i| r.try_get(i)).collect()).collect::<Result<_, _>>()?;
                (columns, rows)
            }
        };
        let truncated = rows.len() > QUERY_ROW_LIMIT;
        rows.truncate(QUERY_ROW_LIMIT);
        let types = vec![String::new(); columns.len()];
        Ok(QueryOutput { columns, types, rows, truncated, affected: 0, statements: 1, sets: Vec::new() })
    }
}

/// SQL for [`Pool::aggregate`] on `from` with columns (name, type, MySQL base type): the
/// query, its bound parameters and the output column names. Every output is text.
/// Unknown columns, and sum/average of non-numeric ones, are left out.
fn aggregate_sql(
    engine: Engine,
    from: &str,
    cols: &[(String, String, String)],
    filters: &[Filter],
    group: &[String],
    aggs: &[(Agg, String)],
) -> Result<(String, Vec<String>, Vec<String>), sqlx::Error> {
    let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
    let text = |e: String| match engine {
        Engine::Postgres => format!("({e})::text"),
        Engine::MySql => format!("CAST({e} AS CHAR)"),
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => format!("CAST({e} AS TEXT)"),
    };
    let find = |name: &str| cols.iter().find(|c| c.0 == name);
    let (mut select, mut names, mut keys) = (Vec::new(), Vec::new(), Vec::new());
    for (name, ty, base) in group.iter().filter_map(|g| find(g)) {
        // Whole values: they become `=` filters for the group's rows, which a cut-short
        // value wouldn't match.
        select.push(select_expr(engine, name, ty, base, true));
        names.push(name.clone());
        keys.push(quote(name));
    }
    select.push(text("COUNT(*)".into()));
    names.push("rows".into());
    for (agg, column) in aggs {
        let Some((name, ty, _)) = find(column) else { continue };
        if agg.numeric_only() && !is_numeric(engine, ty) {
            continue;
        }
        select.push(text(format!("{}({})", agg.label().to_uppercase(), quote(name))));
        names.push(format!("{}({name})", agg.label().to_lowercase()));
    }
    let types = cols.iter().map(|(n, t, _)| (n.as_str(), t.as_str())).collect();
    let (filter_sql, params) = where_clause(engine, filters, &types)?;
    let group_sql =
        if keys.is_empty() { String::new() } else { format!(" GROUP BY {} ORDER BY COUNT(*) DESC", keys.join(", ")) };
    let sql = format!("SELECT {} FROM {from}{filter_sql}{group_sql} LIMIT {}", select.join(", "), QUERY_ROW_LIMIT + 1);
    Ok((sql, params, names))
}

/// How a column is read as text: cut short for the grid, or whole (`full`) for exports.
/// `base` is MySQL's DATA_TYPE (e.g. `varbinary`); other engines pass the type again.
fn select_expr(engine: Engine, name: &str, data_type: &str, base: &str, full: bool) -> String {
    match engine {
        Engine::MySql => {
            let col = quote_mysql(name);
            match (is_binary(base), full) {
                (true, false) => format!("CONCAT('0x', HEX(LEFT({col}, {BINARY_PREVIEW})))"),
                (true, true) => format!("CONCAT('0x', HEX({col}))"),
                (false, false) => format!("LEFT(CAST({col} AS CHAR), {})", cell_limit(base)),
                (false, true) => format!("CAST({col} AS CHAR)"),
            }
        }
        Engine::Postgres if full => format!("{}::text", quote_ident(name)),
        Engine::Postgres => format!("left({}::text, {})", quote_ident(name), cell_limit(data_type)),
        // SQLite types are per value, so pick hex vs text per value.
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => {
            let col = quote_ident(name);
            if full {
                format!("CASE typeof({col}) WHEN 'blob' THEN '0x' || hex({col}) ELSE CAST({col} AS TEXT) END")
            } else {
                format!(
                    "CASE typeof({col}) WHEN 'blob' THEN '0x' || hex(substr({col}, 1, {BINARY_PREVIEW})) \
                     ELSE substr(CAST({col} AS TEXT), 1, {}) END",
                    cell_limit(data_type)
                )
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Table export
// ---------------------------------------------------------------------------

/// Receives an export: the columns once, then every row in order.
pub trait RowSink {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String>;
    fn row(&mut self, values: Vec<Option<String>>) -> Result<(), String>;
}

impl Pool {
    /// Stream every row of `t` matching `filters`, in `sort` order, with whole values
    /// (no grid cut-off). `only` limits and orders the columns written. Returns the row count.
    pub async fn export_rows(
        &self,
        t: &TableRef,
        filters: &[Filter],
        sort: Option<&Sort>,
        only: Option<&[String]>,
        sink: &mut dyn RowSink,
    ) -> Result<u64, String> {
        self.export_inner(t, filters, sort, only, sink).await.map_err(|e| e.to_string())
    }

    async fn export_inner(
        &self,
        t: &TableRef,
        filters: &[Filter],
        sort: Option<&Sort>,
        only: Option<&[String]>,
        sink: &mut dyn RowSink,
    ) -> Result<u64, sqlx::Error> {
        use futures_util::TryStreamExt;
        use sqlx::Row;
        let engine = match self {
            Self::Postgres(_) => Engine::Postgres,
            Self::MySql(_) => Engine::MySql,
            Self::Sqlite(_) => Engine::Sqlite,
        };
        let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
        let mut pg_conn = None;
        // (name, type, base type) of every column, as the grid sees them.
        let all: Vec<(String, String, String)> = match self {
            Self::MySql(p) => {
                sqlx::query_as(
                    "SELECT CAST(COLUMN_NAME AS CHAR), CAST(COLUMN_TYPE AS CHAR), CAST(DATA_TYPE AS CHAR) \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
                     ORDER BY ORDINAL_POSITION",
                )
                .bind(&t.database)
                .bind(&t.name)
                .fetch_all(p)
                .await?
            }
            Self::Postgres(p) => {
                let mut conn = p.conn(&t.database).await?;
                let cols: Vec<(String, String)> = sqlx::query_as(
                    "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod) \
                     FROM pg_attribute a WHERE a.attrelid = $1::regclass \
                     AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                )
                .bind(relation(engine, t))
                .fetch_all(&mut *conn)
                .await?;
                pg_conn = Some(conn);
                cols.into_iter().map(|(n, ty)| (n, ty.clone(), ty)).collect()
            }
            Self::Sqlite(p) => {
                let cols: Vec<(String, String)> =
                    sqlx::query_as("SELECT name, type FROM pragma_table_info(?1, ?2) ORDER BY cid")
                        .bind(&t.name)
                        .bind(&t.database)
                        .fetch_all(p)
                        .await?;
                cols.into_iter().map(|(n, ty)| (n, ty.clone(), ty)).collect()
            }
        };
        let chosen: Vec<&(String, String, String)> = match only {
            Some(names) => names.iter().filter_map(|n| all.iter().find(|c| &c.0 == n)).collect(),
            None => all.iter().collect(),
        };
        let columns: Vec<Column> =
            chosen.iter().map(|(n, ty, _)| Column { name: n.clone(), data_type: ty.clone() }).collect();
        sink.columns(&columns).map_err(sqlx::Error::Protocol)?;
        if chosen.is_empty() {
            return Ok(0);
        }
        let types = all.iter().map(|(n, ty, _)| (n.as_str(), ty.as_str())).collect();
        let (filter_sql, params) = where_clause(engine, filters, &types)?;
        let order = match sort {
            Some(s) => format!(" ORDER BY {} {}", quote(&s.column), if s.descending { "DESC" } else { "ASC" }),
            None => String::new(),
        };
        let select: Vec<String> = chosen.iter().map(|(n, ty, base)| select_expr(engine, n, ty, base, true)).collect();
        let sql = format!("SELECT {} FROM {}{filter_sql}{order}", select.join(", "), relation(engine, t));
        let width = chosen.len();
        let mut count = 0u64;
        // One query and stream per engine: their types differ.
        macro_rules! drain {
            ($executor:expr) => {{
                let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
                for param in &params {
                    query = query.bind(param.clone());
                }
                let mut stream = query.fetch($executor);
                while let Some(row) = stream.try_next().await? {
                    let values = (0..width).map(|i| row.try_get(i)).collect::<Result<Vec<Option<String>>, _>>()?;
                    sink.row(values).map_err(sqlx::Error::Protocol)?;
                    count += 1;
                }
            }};
        }
        match (self, pg_conn.as_mut()) {
            (Self::Postgres(_), Some(conn)) => drain!(&mut **conn),
            (Self::MySql(p), _) => drain!(p),
            (Self::Sqlite(p), _) => drain!(p),
            _ => {}
        }
        if let Some(conn) = pg_conn {
            let _ = conn.close().await;
        }
        Ok(count)
    }
}

// ---------------------------------------------------------------------------
// Table import
// ---------------------------------------------------------------------------

/// Bound values per INSERT statement, under every engine's parameter limit.
const IMPORT_PARAMS: usize = 30_000;
/// Rows per INSERT at most, so progress updates often enough.
const IMPORT_BATCH_ROWS: usize = 500;

/// Where imported rows go. `columns` are target names and types, in the order of each
/// row's values. With `create`, the table is created first with those columns.
#[derive(Clone, PartialEq, Debug)]
pub struct ImportPlan {
    pub table: TableRef,
    pub columns: Vec<Column>,
    pub create: bool,
}

impl ImportPlan {
    /// `CREATE TABLE` for a new table.
    pub fn create_sql(&self, engine: Engine) -> String {
        let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
        let cols: Vec<String> = self.columns.iter().map(|c| format!("  {} {}", quote(&c.name), c.data_type)).collect();
        format!("CREATE TABLE {} (\n{}\n)", relation(engine, &self.table), cols.join(",\n"))
    }

    /// `INSERT … VALUES (…), (…)` for `rows` rows, with placeholders.
    fn insert_sql(&self, engine: Engine, rows: usize) -> String {
        let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
        let names: Vec<String> = self.columns.iter().map(|c| quote(&c.name)).collect();
        let mut n = 0;
        let tuples: Vec<String> = (0..rows)
            .map(|_| {
                let values: Vec<String> = self
                    .columns
                    .iter()
                    .map(|c| match engine {
                        // Postgres won't turn text parameters into e.g. integers by itself.
                        Engine::Postgres => {
                            n += 1;
                            format!("CAST(${n} AS {})", c.data_type)
                        }
                        _ => "?".into(),
                    })
                    .collect();
                format!("({})", values.join(", "))
            })
            .collect();
        format!("INSERT INTO {} ({}) VALUES {}", relation(engine, &self.table), names.join(", "), tuples.join(", "))
    }

    /// What the import runs, for showing first: the CREATE (if any) and one INSERT shape.
    pub fn preview(&self, engine: Engine, rows: usize) -> String {
        let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
        let names: Vec<String> = self.columns.iter().map(|c| quote(&c.name)).collect();
        let mut out = String::new();
        if self.create {
            out += &self.create_sql(engine);
            out += ";\n\n";
        }
        out += &format!(
            "INSERT INTO {} ({})\nVALUES (…);  -- × {rows} row{}, in batches, one transaction",
            relation(engine, &self.table),
            names.join(", "),
            if rows == 1 { "" } else { "s" }
        );
        out
    }
}

impl Pool {
    /// Insert `rows` (each matching `plan.columns`) in one transaction, creating the table
    /// first when asked. `progress` gets the running row count after each batch.
    pub async fn import_rows(
        &self,
        plan: &ImportPlan,
        rows: &[Vec<Option<String>>],
        progress: &mut dyn FnMut(u64),
    ) -> Result<u64, String> {
        let engine = match self {
            Self::Postgres(_) => Engine::Postgres,
            Self::MySql(_) => Engine::MySql,
            Self::Sqlite(_) => Engine::Sqlite,
        };
        let width = plan.columns.len().max(1);
        let per_batch = (IMPORT_PARAMS / width).clamp(1, IMPORT_BATCH_ROWS);
        let mut done = 0u64;
        macro_rules! run_import {
            ($conn:expr) => {{
                let mut tx = $conn.begin().await?;
                // MySQL commits DDL on its own, so its CREATE runs before this transaction.
                if plan.create && engine != Engine::MySql {
                    sqlx::query(sqlx::AssertSqlSafe(plan.create_sql(engine))).execute(&mut *tx).await?;
                }
                for chunk in rows.chunks(per_batch) {
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(plan.insert_sql(engine, chunk.len())));
                    for row in chunk {
                        for value in row {
                            query = query.bind(value.clone());
                        }
                    }
                    query.execute(&mut *tx).await?;
                    done += chunk.len() as u64;
                    progress(done);
                }
                tx.commit().await?;
                Ok::<_, sqlx::Error>(())
            }};
        }
        let result = match self {
            Self::Postgres(p) => {
                let opts = (*p.connect_options()).clone().database(&plan.table.database);
                match PgConnection::connect_with(&opts).await {
                    Ok(mut conn) => {
                        let result = async { run_import!(conn) }.await;
                        let _ = conn.close().await;
                        result
                    }
                    Err(e) => Err(e),
                }
            }
            Self::MySql(p) => {
                if plan.create {
                    sqlx::query(sqlx::AssertSqlSafe(plan.create_sql(engine))).execute(p).await.map_err(|e| e.to_string())?;
                }
                let result = async { run_import!(p) }.await;
                if result.is_err() && plan.create {
                    // Don't leave a half-made table behind.
                    let drop = format!("DROP TABLE {}", relation(engine, &plan.table));
                    let _ = sqlx::query(sqlx::AssertSqlSafe(drop)).execute(p).await;
                }
                result
            }
            Self::Sqlite(p) => async { run_import!(p) }.await,
        };
        result.map(|()| done).map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Raw queries
// ---------------------------------------------------------------------------

/// Rows kept from a query's result; the rest are not fetched.
pub const QUERY_ROW_LIMIT: usize = 1000;

/// What a raw query returned. With several statements, `columns`/`rows` are the last
/// result set that had rows (also the last of `sets`) and `affected` sums every statement.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct QueryOutput {
    pub columns: Vec<String>,
    /// Type of each column as the server reports it, e.g. `INT4` or `VARCHAR`.
    pub types: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    /// More rows existed past the row limit.
    pub truncated: bool,
    pub affected: u64,
    pub statements: usize,
    /// Every result set that had columns, in order.
    pub sets: Vec<ResultSet>,
}

/// One statement's rows.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub types: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub truncated: bool,
}

impl QueryOutput {
    /// Result set `i` as an output of its own, for the grid.
    pub fn set(&self, i: usize) -> QueryOutput {
        let Some(s) = self.sets.get(i) else { return self.clone() };
        QueryOutput {
            columns: s.columns.clone(),
            types: s.types.clone(),
            rows: s.rows.clone(),
            truncated: s.truncated,
            affected: self.affected,
            statements: self.statements,
            sets: Vec::new(),
        }
    }
}

/// A table or view with its columns, for autocomplete.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct SchemaTable {
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<Column>,
}

/// schema, table, column, type
type ColumnRow = (Option<String>, String, String, String);

/// Run `sql` through the text protocol and collect the rows as text, at most `$limit`
/// per result set. The stream is read to the end, so every statement runs.
/// `$cell` reads column `i` of a row as display text.
macro_rules! collect_raw {
    ($executor:expr, $sql:expr, $limit:expr, $cell:expr) => {{
        use futures_util::StreamExt;
        use sqlx::{Column as _, Either, Row as _, TypeInfo as _};
        let mut out = QueryOutput::default();
        let mut stream = sqlx::raw_sql(sqlx::AssertSqlSafe($sql.to_string())).fetch_many($executor);
        let mut new_set = true;
        while let Some(item) = stream.next().await {
            match item? {
                Either::Left(done) => {
                    out.statements += 1;
                    out.affected += done.rows_affected();
                    new_set = true;
                }
                Either::Right(row) => {
                    if new_set {
                        out.sets.push(ResultSet {
                            columns: row.columns().iter().map(|c| c.name().to_string()).collect(),
                            types: row.columns().iter().map(|c| c.type_info().name().to_string()).collect(),
                            ..Default::default()
                        });
                        new_set = false;
                    }
                    let set = out.sets.last_mut().expect("pushed above");
                    if set.rows.len() >= $limit {
                        set.truncated = true;
                    } else {
                        set.rows.push((0..row.len()).map(|i| $cell(&row, i)).collect());
                    }
                }
            }
        }
        if let Some(last) = out.sets.last() {
            out.columns = last.columns.clone();
            out.types = last.types.clone();
            out.rows = last.rows.clone();
            out.truncated = last.truncated;
        }
        Ok::<_, sqlx::Error>(out)
    }};
}

/// Reads column `i` of a Postgres text-protocol row.
fn pg_cell(row: &sqlx::postgres::PgRow, i: usize) -> Option<String> {
    use sqlx::{Row, ValueRef};
    let value = row.try_get_raw(i).ok()?;
    if value.is_null() { None } else { value.as_str().ok().map(clip) }
}

/// Reads column `i` of a MySQL text-protocol row; non-UTF-8 bytes become a hex preview.
fn mysql_cell(row: &sqlx::mysql::MySqlRow, i: usize) -> Option<String> {
    use sqlx::Row;
    let bytes: Vec<u8> = row.try_get_unchecked::<Option<Vec<u8>>, _>(i).ok()??;
    Some(match String::from_utf8(bytes) {
        Ok(s) => clip(&s),
        Err(e) => hex_preview(e.as_bytes()),
    })
}

/// Reads column `i` of a SQLite row by the value's storage class.
fn sqlite_cell(row: &sqlx::sqlite::SqliteRow, i: usize) -> Option<String> {
    use sqlx::{Row, TypeInfo, ValueRef};
    let value = row.try_get_raw(i).ok()?;
    if value.is_null() {
        return None;
    }
    let kind = value.type_info().name().to_string();
    match kind.as_str() {
        "INTEGER" => row.try_get_unchecked::<i64, _>(i).ok().map(|v| v.to_string()),
        "REAL" => row.try_get_unchecked::<f64, _>(i).ok().map(|v| v.to_string()),
        "BLOB" => row.try_get_unchecked::<Vec<u8>, _>(i).ok().map(|b| hex_preview(&b)),
        _ => row.try_get_unchecked::<String, _>(i).ok().map(|s| clip(&s)),
    }
}

/// A query tab's own connection, kept between runs so `SET`, temporary tables and open
/// transactions carry over. Opened on the first run; closed (rolling back anything
/// uncommitted) when the last handle is dropped. Clones share the connection.
#[derive(Clone, Default)]
pub struct QuerySession {
    conn: std::sync::Arc<tokio::sync::Mutex<Option<SessionConn>>>,
    /// Whether a transaction is open, as far as can be told (see [`Pool::run_session`]).
    in_tx: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

struct SessionConn {
    database: String,
    conn: AnyConn,
    /// Server-side connection id, for [`Pool::cancel`].
    pid: u64,
    /// Set while a run is in flight; still set at the next run means the last one was
    /// abandoned mid-stream, so the connection is in an unknown state and is replaced.
    busy: bool,
    /// When the last run ended; a connection idle for longer is pinged before use.
    used: std::time::Instant,
}

/// Idle time after which a query tab's connection is checked before running on it: it may
/// have been closed by the server (`wait_timeout`, idle session timeouts) or lost with an
/// SSH tunnel.
const SESSION_CHECK_AFTER: Duration = Duration::from_secs(30);

enum AnyConn {
    Postgres(PgConnection),
    MySql(MySqlConnection),
    Sqlite(SqliteConnection),
}

impl QuerySession {
    pub fn in_transaction(&self) -> bool {
        self.in_tx.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// Server-side id of the connection running a query (0 until known), for [`Pool::cancel`].
pub type RunId = std::sync::Arc<std::sync::atomic::AtomicU64>;

/// Why a raw query failed, and the 0-based line of the SQL it failed at, when known.
#[derive(Clone, PartialEq, Debug)]
pub struct RunError {
    pub message: String,
    pub line: Option<usize>,
}

impl Pool {
    /// Run `sql` (one or more statements) in `database`.
    pub async fn run(&self, database: &str, sql: &str) -> Result<QueryOutput, String> {
        self.run_inner(database, sql).await.map_err(|e| e.to_string())
    }

    /// Ask the server to stop the query running on connection `id` (see [`RunId`]).
    pub async fn cancel(&self, id: u64) -> Result<(), String> {
        let result = match self {
            Self::Postgres(p) => sqlx::query("SELECT pg_cancel_backend($1)").bind(id as i32).execute(&**p).await.map(drop),
            Self::MySql(p) => sqlx::raw_sql(sqlx::AssertSqlSafe(format!("KILL QUERY {id}"))).execute(p).await.map(drop),
            Self::Sqlite(_) => return Err("SQLite queries can't be cancelled on the server".into()),
        };
        result.map_err(|e| e.to_string())
    }

    async fn run_inner(&self, database: &str, sql: &str) -> Result<QueryOutput, sqlx::Error> {
        match self {
            Self::Postgres(p) => {
                let opts = (*p.connect_options()).clone().database(database);
                let mut conn = PgConnection::connect_with(&opts).await?;
                // The simple query protocol sends every value as text.
                let out = collect_raw!(&mut conn, sql, QUERY_ROW_LIMIT, pg_cell);
                let _ = conn.close().await;
                out
            }
            Self::MySql(p) => {
                let mut conn = p.acquire().await?;
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!("USE {}", quote_mysql(database))))
                    .execute(&mut *conn)
                    .await?;
                // The text protocol sends every value as text, so raw bytes decode anything.
                collect_raw!(&mut *conn, sql, QUERY_ROW_LIMIT, mysql_cell)
            }
            Self::Sqlite(p) => collect_raw!(p, sql, QUERY_ROW_LIMIT, sqlite_cell),
        }
    }

    /// Run `sql` on the query tab's own connection (opened, or replaced when the
    /// Postgres database changed or the last run was abandoned), keeping up to `limit`
    /// rows per result set. Records the server connection id in `id` for cancelling, and
    /// whether a transaction is left open.
    pub async fn run_session(
        &self,
        session: &QuerySession,
        database: &str,
        sql: &str,
        id: &RunId,
        limit: usize,
        read_only: bool,
    ) -> Result<QueryOutput, RunError> {
        let to_run = if matches!(self, Self::MySql(_)) { crate::sql::strip_delimiters(sql) } else { sql.to_string() };
        let result = self.run_session_inner(session, database, &to_run, id, limit, read_only).await;
        result.map_err(|e| RunError { line: error_line(&e, &to_run), message: e.to_string() })
    }

    async fn run_session_inner(
        &self,
        session: &QuerySession,
        database: &str,
        sql: &str,
        id: &RunId,
        limit: usize,
        read_only: bool,
    ) -> Result<QueryOutput, sqlx::Error> {
        use std::sync::atomic::Ordering;
        let mut guard = session.conn.lock().await;
        let mut stale = guard.as_ref().is_some_and(|s| s.busy || (matches!(self, Self::Postgres(_)) && s.database != database));
        if let Some(s) = guard.as_mut().filter(|s| !stale && s.used.elapsed() > SESSION_CHECK_AFTER) {
            let alive = match &mut s.conn {
                AnyConn::Postgres(c) => c.ping().await,
                AnyConn::MySql(c) => c.ping().await,
                AnyConn::Sqlite(c) => c.ping().await,
            };
            if alive.is_err() {
                // An open transaction died with the connection; say so instead of quietly
                // running the next statements outside it.
                if session.in_transaction() {
                    *guard = None;
                    session.in_tx.store(false, Ordering::Relaxed);
                    return Err(sqlx::Error::Protocol(
                        "The connection was lost, and the open transaction with it (rolled back). Run again to reconnect.".into(),
                    ));
                }
                stale = true;
            }
        }
        if stale {
            *guard = None;
            session.in_tx.store(false, Ordering::Relaxed);
        }
        if guard.is_none() {
            let (conn, pid) = match self {
                Self::Postgres(p) => {
                    let opts = (*p.connect_options()).clone().database(database);
                    let mut conn = PgConnection::connect_with(&opts).await?;
                    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut conn).await?;
                    (AnyConn::Postgres(conn), pid as u64)
                }
                Self::MySql(p) => {
                    let mut conn = MySqlConnection::connect_with(&p.connect_options()).await?;
                    let pid: u64 = sqlx::query_scalar("SELECT CONNECTION_ID()").fetch_one(&mut conn).await?;
                    if read_only {
                        sqlx::raw_sql(MYSQL_READ_ONLY).execute(&mut conn).await?;
                    }
                    (AnyConn::MySql(conn), pid)
                }
                Self::Sqlite(p) => (AnyConn::Sqlite(SqliteConnection::connect_with(&p.connect_options()).await?), 0),
            };
            *guard = Some(SessionConn { database: String::new(), conn, pid, busy: false, used: std::time::Instant::now() });
        }
        let s = guard.as_mut().expect("opened above");
        if let AnyConn::MySql(c) = &mut s.conn {
            if s.database != database {
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!("USE {}", quote_mysql(database)))).execute(&mut *c).await?;
            }
        }
        s.database = database.to_string();
        id.store(s.pid, Ordering::Relaxed);
        s.busy = true;
        let out = match &mut s.conn {
            AnyConn::Postgres(c) => collect_raw!(&mut *c, sql, limit, pg_cell),
            AnyConn::MySql(c) => collect_raw!(&mut *c, sql, limit, mysql_cell),
            AnyConn::Sqlite(c) => collect_raw!(&mut *c, sql, limit, sqlite_cell),
        };
        s.busy = false;
        s.used = std::time::Instant::now();
        if matches!(out, Err(sqlx::Error::Io(_))) {
            // The connection is gone (and any transaction on it); the next run opens a new one.
            *guard = None;
            session.in_tx.store(false, Ordering::Relaxed);
            return out;
        }
        // Postgres: inside a transaction block now() is its start, not this statement's;
        // an aborted transaction rejects the check, and is still open.
        let in_tx = match &mut s.conn {
            // Simple protocol: a prepared statement's separate round trips skew the times.
            AnyConn::Postgres(c) => sqlx::raw_sql("SELECT now() <> statement_timestamp()")
                .fetch_one(&mut *c)
                .await
                .and_then(|r| sqlx::Row::try_get::<bool, _>(&r, 0))
                .unwrap_or(true),
            _ => {
                let engine = if matches!(s.conn, AnyConn::MySql(_)) { Engine::MySql } else { Engine::Sqlite };
                crate::sql::transaction_effect(sql, engine).unwrap_or(session.in_transaction())
            }
        };
        session.in_tx.store(in_tx, Ordering::Relaxed);
        out
    }

    /// Sessions on the server and what they run, newest activity first. The first column
    /// is the id [`Pool::kill`] takes; `idle` is whether the session runs nothing.
    pub async fn activity(&self) -> Result<(QueryOutput, Vec<bool>), String> {
        let sql = match self {
            Self::Postgres(_) => {
                "SELECT pid::text AS id, usename::text AS \"user\", datname::text AS database, \
                 COALESCE(client_addr::text, 'local') AS client, state, \
                 to_char(now() - COALESCE(query_start, backend_start), 'HH24:MI:SS') AS running_for, \
                 COALESCE(wait_event_type || ': ' || wait_event, '') AS waiting, backend_type, query \
                 FROM pg_stat_activity WHERE pid <> pg_backend_pid() \
                 ORDER BY state = 'active' DESC, query_start DESC NULLS LAST"
            }
            Self::MySql(_) => {
                "SELECT CAST(ID AS CHAR) AS id, CAST(USER AS CHAR) AS user, CAST(DB AS CHAR) AS `database`, \
                 CAST(HOST AS CHAR) AS client, CAST(COMMAND AS CHAR) AS command, CAST(TIME AS CHAR) AS seconds, \
                 CAST(STATE AS CHAR) AS state, CAST(INFO AS CHAR) AS query \
                 FROM information_schema.PROCESSLIST WHERE ID <> CONNECTION_ID() \
                 ORDER BY COMMAND = 'Sleep', TIME DESC"
            }
            Self::Sqlite(_) => return Err("SQLite has no server, so there are no other sessions to show.".into()),
        };
        let out = tokio::time::timeout(BROWSE_TIMEOUT, async {
            match self {
                Self::Postgres(p) => collect_raw!(&**p, sql, 5000, pg_cell),
                Self::MySql(p) => collect_raw!(p, sql, 5000, mysql_cell),
                Self::Sqlite(_) => unreachable!("returned above"),
            }
        })
        .await
        .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
        .map_err(|e| e.to_string())?;
        // Postgres `state`, MySQL `command`.
        let state_col = 4;
        let idle = out
            .rows
            .iter()
            .map(|r| {
                let v = r.get(state_col).cloned().flatten().unwrap_or_default();
                v == "idle" || v == "Sleep" || v.is_empty() && matches!(self, Self::Postgres(_))
            })
            .collect();
        Ok((out, idle))
    }

    /// Stop what session `id` runs (`connection`: also close the session).
    pub async fn kill(&self, id: u64, connection: bool) -> Result<(), String> {
        let result = match self {
            Self::Postgres(p) => {
                let f = if connection { "pg_terminate_backend" } else { "pg_cancel_backend" };
                sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(format!("SELECT {f}($1)")))
                    .bind(id as i32)
                    .fetch_one(&**p)
                    .await
                    .map(|ok| if ok { Ok(()) } else { Err("The server didn't stop it (it may have ended already, or you lack the permission)".to_string()) })
            }
            Self::MySql(p) => {
                let what = if connection { "KILL" } else { "KILL QUERY" };
                sqlx::raw_sql(sqlx::AssertSqlSafe(format!("{what} {id}"))).execute(p).await.map(|_| Ok(()))
            }
            Self::Sqlite(_) => return Err("SQLite has no server sessions".into()),
        };
        result.map_err(|e| e.to_string())?
    }

    /// Look for `term` in every column of each of `tables` (in `database`): contains,
    /// ignoring case, on text columns; equals on numeric ones (only when `term` is a
    /// number). Binary columns are skipped. Calls `found` once per table, in order, with
    /// each column that matched and its number of matching rows.
    pub async fn search(
        &self,
        database: &str,
        tables: &[SchemaTable],
        term: &str,
        mut found: impl FnMut(usize, Result<Vec<(String, i64)>, String>),
    ) -> Result<(), String> {
        let engine = match self {
            Self::Postgres(_) => Engine::Postgres,
            Self::MySql(_) => Engine::MySql,
            Self::Sqlite(_) => Engine::Sqlite,
        };
        let number = term.trim().parse::<f64>().is_ok();
        let pattern = format!("%{}%", like_escape(term));
        // Postgres browses each database on its own connection.
        let mut pg = match self {
            Self::Postgres(p) => {
                let opts = (*p.connect_options()).clone().database(database);
                Some(PgConnection::connect_with(&opts).await.map_err(|e| e.to_string())?)
            }
            _ => None,
        };
        for (i, t) in tables.iter().enumerate() {
            let cols: Vec<&Column> = t
                .columns
                .iter()
                .filter(|c| !is_binary(&c.data_type) && (number || !is_numeric(engine, &c.data_type)))
                .collect();
            if cols.is_empty() {
                found(i, Ok(Vec::new()));
                continue;
            }
            let table = TableRef { database: database.into(), schema: t.schema.clone(), name: t.name.clone(), display: String::new() };
            let mut binds: Vec<String> = Vec::new();
            let counts: Vec<String> = cols
                .iter()
                .map(|c| {
                    let numeric = is_numeric(engine, &c.data_type);
                    let (expr, value) = match engine {
                        Engine::Postgres => {
                            let e = format!("CAST({} AS text)", quote_ident(&c.name));
                            if numeric { (format!("{e} = $2"), None) } else { (format!("{e} ILIKE $1"), None) }
                        }
                        Engine::MySql => {
                            let e = format!("CAST({} AS CHAR)", quote_mysql(&c.name));
                            if numeric { (format!("{e} = ?"), Some(term.trim().to_string())) } else { (format!("{e} LIKE ?"), Some(pattern.clone())) }
                        }
                        // Redis and MongoDB never get here (no SQL pool).
                        Engine::Sqlite | Engine::Redis | Engine::Mongo => {
                            let e = format!("CAST({} AS TEXT)", quote_ident(&c.name));
                            if numeric { (format!("{e} = ?2"), None) } else { (format!("{e} LIKE ?1 ESCAPE '\\'"), None) }
                        }
                    };
                    binds.extend(value);
                    format!("COUNT(CASE WHEN {expr} THEN 1 END)")
                })
                .collect();
            let sql = format!("SELECT {} FROM {}", counts.join(", "), relation(engine, &table));
            if engine != Engine::MySql {
                binds = vec![pattern.clone(), term.trim().to_string()];
            }
            macro_rules! counts {
                ($executor:expr) => {{
                    use sqlx::Row;
                    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.clone()));
                    for b in &binds {
                        query = query.bind(b.clone());
                    }
                    let row = query.fetch_one($executor).await?;
                    (0..cols.len()).map(|j| row.try_get::<i64, _>(j)).collect::<Result<Vec<i64>, sqlx::Error>>()
                }};
            }
            let run = async {
                match (self, pg.as_mut()) {
                    (_, Some(conn)) => counts!(&mut *conn),
                    (Self::MySql(p), _) => counts!(p),
                    (Self::Sqlite(p), _) => counts!(p),
                    (Self::Postgres(_), None) => unreachable!("connected above"),
                }
            };
            let result = tokio::time::timeout(BROWSE_TIMEOUT, run)
                .await
                .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))
                .and_then(|r| r.map_err(|e| e.to_string()))
                .map(|n| cols.iter().zip(n).filter(|(_, n)| *n > 0).map(|(c, n)| (c.name.clone(), n)).collect());
            found(i, result);
        }
        if let Some(conn) = pg {
            let _ = conn.close().await;
        }
        Ok(())
    }

    /// Every table and view of `database` with its columns, for autocomplete.
    pub async fn columns(&self, database: &str) -> Result<Vec<SchemaTable>, String> {
        tokio::time::timeout(BROWSE_TIMEOUT, self.columns_inner(database))
            .await
            .map_err(|_| format!("Timed out after {}s", BROWSE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())
    }

    async fn columns_inner(&self, db: &str) -> Result<Vec<SchemaTable>, sqlx::Error> {
        let rows: Vec<ColumnRow> = match self {
            Self::MySql(p) => {
                sqlx::query_as(
                    "SELECT NULL, CAST(TABLE_NAME AS CHAR), CAST(COLUMN_NAME AS CHAR), CAST(COLUMN_TYPE AS CHAR) \
                     FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME, ORDINAL_POSITION",
                )
                .bind(db)
                .fetch_all(p)
                .await?
            }
            Self::Postgres(p) => {
                let mut conn = p.conn(db).await?;
                let rows = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT n.nspname::text, c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod) \
                     FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE c.relkind IN ('r', 'v', 'm', 'p', 'f') AND a.attnum > 0 AND NOT a.attisdropped \
                     AND {PG_SYSTEM} ORDER BY n.nspname, c.relname, a.attnum"
                )))
                .fetch_all(&mut *conn)
                .await;
                let _ = conn.close().await;
                rows?
            }
            Self::Sqlite(p) => {
                sqlx::query_as(sqlx::AssertSqlSafe(format!(
                    "SELECT NULL, m.name, p.name, p.type FROM {}.sqlite_master m, pragma_table_info(m.name, ?1) p \
                     WHERE m.type IN ('table', 'view') ORDER BY m.name, p.cid",
                    quote_ident(db)
                )))
                .bind(db)
                .fetch_all(p)
                .await?
            }
        };
        let mut out: Vec<SchemaTable> = Vec::new();
        for (schema, table, name, data_type) in rows {
            if !out.last().is_some_and(|t| t.name == table && t.schema == schema) {
                out.push(SchemaTable { schema, name: table, columns: Vec::new() });
            }
            out.last_mut().expect("pushed above").columns.push(Column { name, data_type });
        }
        Ok(out)
    }
}

/// 0-based line of `sql` an error points at: Postgres reports a character position;
/// MySQL and SQLite quote the text "near" the error, which is looked up in `sql`.
fn error_line(e: &sqlx::Error, sql: &str) -> Option<usize> {
    let db = e.as_database_error()?;
    let line_at = |byte: usize| sql[..byte].matches('\n').count();
    if let Some(pg) = db.try_downcast_ref::<sqlx::postgres::PgDatabaseError>() {
        let sqlx::postgres::PgErrorPosition::Original(pos) = pg.position()? else { return None };
        let byte = sql.char_indices().nth(pos.saturating_sub(1)).map_or(sql.len(), |(b, _)| b);
        return Some(line_at(byte));
    }
    let msg = db.message();
    // MySQL: near 'text' at line 3 / SQLite: near "text": syntax error
    let near = msg
        .split_once("near '")
        .and_then(|(_, rest)| rest.rsplit_once("' at line").map(|(near, _)| near))
        .or_else(|| msg.split_once("near \"").and_then(|(_, rest)| rest.split_once('"').map(|(near, _)| near)));
    match near {
        Some("") => Some(line_at(sql.trim_end().len())),
        // The quoted text starts at a token, so skip matches inside a longer word
        // (`SELEC` in an earlier `SELECT`).
        Some(near) => {
            let word = |c: char| c.is_alphanumeric() || c == '_';
            sql.match_indices(near)
                .find(|(at, _)| {
                    let before = sql[..*at].chars().next_back();
                    let after = sql[at + near.len()..].chars().next();
                    !(before.is_some_and(word) && near.starts_with(word)) && !(after.is_some_and(word) && near.ends_with(word))
                })
                .map(|(at, _)| line_at(at))
        }
        None => None,
    }
}

/// Characters kept of a cell of this declared type.
fn cell_limit(data_type: &str) -> u32 {
    if data_type.to_ascii_lowercase().contains("json") { JSON_LIMIT } else { CELL_LIMIT }
}

/// Whether a raw-result value (see [`clip`]) may have been cut short.
pub fn maybe_clipped(s: &str) -> bool {
    let limit = if crate::json::looks_like_json(s) { JSON_LIMIT } else { CELL_LIMIT };
    s.chars().count() >= limit as usize
}

/// Cut a cell like table pages do in SQL. Raw results have no declared types,
/// so values that look like JSON get the JSON limit.
fn clip(s: &str) -> String {
    let limit = if crate::json::looks_like_json(s) { JSON_LIMIT } else { CELL_LIMIT };
    s.chars().take(limit as usize).collect()
}

fn hex_preview(bytes: &[u8]) -> String {
    let head = &bytes[..bytes.len().min(BINARY_PREVIEW as usize)];
    format!("0x{}", head.iter().map(|b| format!("{b:02X}")).collect::<String>())
}

// ---------------------------------------------------------------------------
// Row edits
// ---------------------------------------------------------------------------

/// A column value in an UPDATE: name, declared type (for Postgres casts), value (None = NULL).
#[derive(Clone, PartialEq, Debug)]
pub struct CellValue {
    pub column: String,
    pub data_type: String,
    pub value: Option<String>,
}

/// Change one row: `set` its columns where the primary key equals `key`.
#[derive(Clone, PartialEq, Debug)]
pub struct RowUpdate {
    pub key: Vec<CellValue>,
    pub set: Vec<CellValue>,
}

/// What a new row puts in one column.
#[derive(Clone, PartialEq, Debug)]
pub enum NewValue {
    /// Left out of the INSERT, so the column default applies.
    Default,
    /// Taken from the copied row, in SQL, so long and binary values copy exactly.
    Copy,
    /// Typed by the user (None = NULL).
    Value(Option<String>),
}

#[derive(Clone, PartialEq, Debug)]
pub struct InsertValue {
    pub column: String,
    pub data_type: String,
    pub value: NewValue,
}

/// A new row. With `copy_of` (the source row's primary key), `Copy` columns read from it.
#[derive(Clone, PartialEq, Debug)]
pub struct RowInsert {
    pub values: Vec<InsertValue>,
    pub copy_of: Option<Vec<CellValue>>,
}

/// Whether a grid cell holds the full value, so editing it can't save a cut-off copy.
pub fn editable(data_type: &str, value: Option<&str>) -> bool {
    let base = data_type.split('(').next().unwrap_or_default().trim();
    let complete = value.is_none_or(|v| v.chars().count() < cell_limit(data_type) as usize);
    !is_binary(base) && complete
}

/// Writes values into a statement: as placeholders collecting `params`, or as literals for a preview.
struct Binder {
    engine: Engine,
    literal: bool,
    params: Vec<String>,
}

impl Binder {
    fn value(&mut self, data_type: &str, value: &Option<String>) -> String {
        let Some(v) = value else { return "NULL".into() };
        if self.literal {
            return match self.engine {
                // MySQL also treats backslash as an escape inside strings.
                Engine::MySql => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
                _ => format!("'{}'", v.replace('\'', "''")),
            };
        }
        self.params.push(v.clone());
        match self.engine {
            // Postgres won't turn a text parameter into e.g. an integer by itself.
            Engine::Postgres => format!("CAST(${} AS {data_type})", self.params.len()),
            _ => "?".into(),
        }
    }

    fn name(&self, column: &str) -> String {
        if self.engine == Engine::MySql { quote_mysql(column) } else { quote_ident(column) }
    }

    /// `pk = value AND …`
    fn key(&mut self, key: &[CellValue]) -> String {
        key.iter()
            .map(|c| match c.value {
                None => format!("{} IS NULL", self.name(&c.column)),
                Some(_) => format!("{} = {}", self.name(&c.column), self.value(&c.data_type, &c.value)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    fn update(&mut self, table: &TableRef, u: &RowUpdate) -> String {
        let set: Vec<String> =
            u.set.iter().map(|c| format!("{} = {}", self.name(&c.column), self.value(&c.data_type, &c.value))).collect();
        let sep = if self.literal { ",\n    " } else { ", " };
        let nl = if self.literal { "\n" } else { " " };
        format!("UPDATE {}{nl}SET {}{nl}WHERE {}", relation(self.engine, table), set.join(sep), self.key(&u.key))
    }

    fn delete(&mut self, table: &TableRef, key: &[CellValue]) -> String {
        let nl = if self.literal { "\n" } else { " " };
        format!("DELETE FROM {}{nl}WHERE {}", relation(self.engine, table), self.key(key))
    }

    fn insert(&mut self, table: &TableRef, row: &RowInsert) -> String {
        let rel = relation(self.engine, table);
        let nl = if self.literal { "\n" } else { " " };
        let chosen: Vec<&InsertValue> = row.values.iter().filter(|v| v.value != NewValue::Default).collect();
        if chosen.is_empty() {
            return match self.engine {
                Engine::MySql => format!("INSERT INTO {rel} () VALUES ()"),
                _ => format!("INSERT INTO {rel} DEFAULT VALUES"),
            };
        }
        let columns: Vec<String> = chosen.iter().map(|v| self.name(&v.column)).collect();
        let values: Vec<String> = chosen
            .iter()
            .map(|v| match &v.value {
                NewValue::Value(x) => self.value(&v.data_type, x),
                _ => self.name(&v.column),
            })
            .collect();
        match &row.copy_of {
            Some(key) => format!(
                "INSERT INTO {rel} ({}){nl}SELECT {}{nl}FROM {rel}{nl}WHERE {}",
                columns.join(", "),
                values.join(", "),
                self.key(key)
            ),
            None => format!("INSERT INTO {rel} ({}){nl}VALUES ({})", columns.join(", "), values.join(", ")),
        }
    }
}

/// Everything a save does to one table, run in this order. `deletes` are primary keys.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct RowChanges {
    pub updates: Vec<RowUpdate>,
    pub inserts: Vec<RowInsert>,
    pub deletes: Vec<Vec<CellValue>>,
}

/// The statements a save will run, with values written in, for showing first.
pub fn save_preview(engine: Engine, table: &TableRef, changes: &RowChanges) -> String {
    let mut b = Binder { engine, literal: true, params: Vec::new() };
    let mut out: Vec<String> = changes.updates.iter().map(|u| b.update(table, u) + ";").collect();
    out.extend(changes.inserts.iter().map(|r| b.insert(table, r) + ";"));
    out.extend(changes.deletes.iter().map(|k| b.delete(table, k) + ";"));
    out.join("\n\n")
}

/// Each statement of `changes`, values written in (updates, inserts, then deletes).
pub fn literal_statements(engine: Engine, table: &TableRef, changes: &RowChanges) -> Vec<String> {
    let mut b = Binder { engine, literal: true, params: Vec::new() };
    let mut out: Vec<String> = changes.updates.iter().map(|u| b.update(table, u)).collect();
    out.extend(changes.inserts.iter().map(|r| b.insert(table, r)));
    out.extend(changes.deletes.iter().map(|k| b.delete(table, k)));
    out
}

/// `table` as table pages read it.
pub(crate) fn relation(engine: Engine, t: &TableRef) -> String {
    match (engine, &t.schema) {
        (Engine::Postgres, Some(schema)) => format!("{}.{}", quote_ident(schema), quote_ident(&t.name)),
        (Engine::Postgres, None) => quote_ident(&t.name),
        (Engine::MySql, _) => format!("{}.{}", quote_mysql(&t.database), quote_mysql(&t.name)),
        (Engine::Sqlite | Engine::Redis | Engine::Mongo, _) => format!("{}.{}", quote_ident(&t.database), quote_ident(&t.name)),
    }
}

/// How a statement's row key is learnt, for inserts (see [`Pool::save_rows`]).
enum KeyFrom {
    /// Not an insert.
    None,
    /// An insert whose key can't be learnt.
    Unknown,
    /// Given in the statement.
    Known(Vec<Option<String>>),
    /// `RETURNING` it (Postgres, SQLite): that many columns, as text.
    Returning(usize),
    /// MySQL's last auto-increment id (single-column keys).
    LastId,
}

/// The last auto-increment id a statement produced, where the engine reports one.
trait LastId {
    fn last_id(&self) -> Option<u64>;
}
impl LastId for sqlx::postgres::PgQueryResult {
    fn last_id(&self) -> Option<u64> {
        None
    }
}
impl LastId for sqlx::mysql::MySqlQueryResult {
    fn last_id(&self) -> Option<u64> {
        Some(self.last_insert_id()).filter(|id| *id > 0)
    }
}
impl LastId for sqlx::sqlite::SqliteQueryResult {
    fn last_id(&self) -> Option<u64> {
        u64::try_from(self.last_insert_rowid()).ok().filter(|id| *id > 0)
    }
}

/// Run every statement in one transaction. Each must hit exactly one row, else nothing is
/// saved. Evaluates to the key of each insert (in order) where it could be learnt.
macro_rules! apply_statements {
    ($conn:expr, $statements:expr) => {{
        use sqlx::Row as _;
        let mut tx = $conn.begin().await?;
        let mut keys: Vec<Option<Vec<Option<String>>>> = Vec::new();
        for (sql, params, what, key_from) in $statements {
            let mut query = sqlx::query(sqlx::AssertSqlSafe(sql));
            for p in params {
                query = query.bind(p);
            }
            let (hit, key) = match key_from {
                KeyFrom::Returning(n) => {
                    let rows = query.fetch_all(&mut *tx).await?;
                    let key = match rows.first() {
                        Some(r) => Some((0..n).map(|i| r.try_get::<Option<String>, _>(i)).collect::<Result<Vec<_>, _>>()?),
                        None => None,
                    };
                    (rows.len() as u64, Some(key))
                }
                other => {
                    let done = query.execute(&mut *tx).await?;
                    let key = match other {
                        KeyFrom::None => None,
                        KeyFrom::Known(k) => Some(Some(k)),
                        KeyFrom::LastId => Some(LastId::last_id(&done).map(|id| vec![Some(id.to_string())])),
                        _ => Some(None),
                    };
                    (done.rows_affected(), key)
                }
            };
            // sqlx asks MySQL for matched rows (CLIENT_FOUND_ROWS), so an unchanged value still counts.
            if hit != 1 {
                return Err(sqlx::Error::Protocol(format!(
                    "Expected to {what}, but {hit} rows matched. Nothing was saved."
                )));
            }
            if let Some(key) = key {
                keys.push(key);
            }
        }
        tx.commit().await?;
        Ok::<_, sqlx::Error>(keys)
    }};
}

impl Pool {
    pub fn engine(&self) -> Engine {
        match self {
            Self::Postgres(_) => Engine::Postgres,
            Self::MySql(_) => Engine::MySql,
            Self::Sqlite(_) => Engine::Sqlite,
        }
    }

    /// Save row edits to `table` in one transaction.
    #[cfg(test)]
    pub async fn update_rows(&self, table: &TableRef, updates: &[RowUpdate]) -> Result<(), String> {
        self.save_rows(table, &RowChanges { updates: updates.to_vec(), ..Default::default() }, &[]).await.map(drop)
    }

    /// Run updates, inserts, then deletes against `table` in one transaction. With the
    /// table's primary key columns `key`, returns each new row's key where it can be learnt
    /// (given, returned by the database, or MySQL's auto-increment id), so the save can be
    /// undone.
    pub async fn save_rows(&self, table: &TableRef, changes: &RowChanges, key: &[String]) -> Result<Vec<Option<Vec<Option<String>>>>, String> {
        let engine = self.engine();
        let describe = |key: &[CellValue]| {
            key.iter().map(|k| format!("{} = {}", k.column, k.value.as_deref().unwrap_or("NULL"))).collect::<Vec<_>>().join(", ")
        };
        let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
        // (sql, params, what it should do, how its key is learnt) per statement.
        let mut statements: Vec<(String, Vec<String>, String, KeyFrom)> = Vec::new();
        for u in &changes.updates {
            let mut b = Binder { engine, literal: false, params: Vec::new() };
            let sql = b.update(table, u);
            statements.push((sql, b.params, format!("update 1 row where {}", describe(&u.key)), KeyFrom::None));
        }
        for r in &changes.inserts {
            let mut b = Binder { engine, literal: false, params: Vec::new() };
            let mut sql = b.insert(table, r);
            let given: Option<Vec<Option<String>>> = key
                .iter()
                .map(|k| match r.values.iter().find(|v| &v.column == k).map(|v| &v.value) {
                    Some(NewValue::Value(v)) => Some(v.clone()),
                    _ => None,
                })
                .collect();
            let key_from = match given {
                _ if key.is_empty() => KeyFrom::Unknown,
                Some(k) => KeyFrom::Known(k),
                None if engine == Engine::MySql && key.len() == 1 => KeyFrom::LastId,
                None if engine == Engine::MySql => KeyFrom::Unknown,
                None => {
                    let text = if engine == Engine::Postgres { "text" } else { "TEXT" };
                    let cols: Vec<String> = key.iter().map(|k| format!("CAST({} AS {text})", quote(k))).collect();
                    sql.push_str(&format!(" RETURNING {}", cols.join(", ")));
                    KeyFrom::Returning(key.len())
                }
            };
            let what = match &r.copy_of {
                Some(key) => format!("copy 1 row where {}", describe(key)),
                None => "insert 1 row".into(),
            };
            statements.push((sql, b.params, what, key_from));
        }
        for k in &changes.deletes {
            let mut b = Binder { engine, literal: false, params: Vec::new() };
            let sql = b.delete(table, k);
            statements.push((sql, b.params, format!("delete 1 row where {}", describe(k)), KeyFrom::None));
        }
        self.apply(&table.database, statements).await
    }

    /// Run SQL statements (values written in) in `database` in one transaction, each
    /// expected to change exactly one row, e.g. undoing a save.
    pub async fn apply_sql(&self, database: &str, statements: &[String]) -> Result<(), String> {
        let statements = statements
            .iter()
            .enumerate()
            .map(|(i, sql)| (sql.clone(), Vec::new(), format!("change 1 row with statement {}", i + 1), KeyFrom::None))
            .collect();
        self.apply(database, statements).await.map(drop)
    }

    async fn apply(
        &self,
        database: &str,
        statements: Vec<(String, Vec<String>, String, KeyFrom)>,
    ) -> Result<Vec<Option<Vec<Option<String>>>>, String> {
        let result = match self {
            Self::Postgres(p) => {
                let opts = (*p.connect_options()).clone().database(database);
                match PgConnection::connect_with(&opts).await {
                    Ok(mut conn) => {
                        let result = async { apply_statements!(conn, statements) }.await;
                        let _ = conn.close().await;
                        result
                    }
                    Err(e) => Err(e),
                }
            }
            Self::MySql(p) => async { apply_statements!(p, statements) }.await,
            Self::Sqlite(p) => async { apply_statements!(p, statements) }.await,
        };
        result.map_err(|e| e.to_string())
    }
}

// ---------------------------------------------------------------------------
// Column filters
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FilterOp {
    /// Plain input: value appears anywhere (LIKE '%v%'); equals on numeric columns.
    Contains,
    /// `!v`: value appears nowhere; not equal on numeric columns.
    NotContains,
    /// `^v`
    StartsWith,
    /// `$v`
    EndsWith,
    /// `~pattern`: a raw LIKE pattern with the user's own `%` and `_`.
    Like,
    /// `!~pattern`
    NotLike,
    /// `=v`
    Eq,
    /// `!=v` or `<>v`
    NotEq,
    Gt,
    Ge,
    Lt,
    Le,
    /// `NULL`
    IsNull,
    /// `!NULL`
    NotNull,
    /// `a..b`, `a..` or `..b`: within the bounds, both included. A plain `YYYY-MM-DD`
    /// end includes that whole day. `values` is `[from, to]`, either possibly empty.
    Between,
}

/// One column's filter, parsed from what was typed under its header.
#[derive(Clone, PartialEq, Debug)]
pub struct Filter {
    pub column: String,
    pub op: FilterOp,
    /// Comma-separated input gives several values: matching any of them for
    /// positive operators, none of them for negative ones.
    pub values: Vec<String>,
}

/// Help text for the filter inputs.
pub const FILTER_HELP: &str = "Press Enter to apply\n\
    Plain text: contains (LIKE); equals on numeric columns\n\
    !text: does not contain; not equal on numeric columns\n\
    ^text: starts with    $text: ends with\n\
    =v  !=v  >v  >=v  <v  <=v: compare\n\
    ~pattern  !~pattern: LIKE pattern with % and _\n\
    NULL  !NULL: is / is not null\n\
    a..b  a..  ..b: between (a date end includes the whole day)\n\
    Commas give several values, e.g. =GET,POST or !=200,204";

/// Parse a filter input. `None` while empty or still incomplete (an operator alone).
pub fn parse_filter(column: &str, input: &str) -> Option<Filter> {
    use FilterOp::*;
    let s = input.trim();
    match s.to_ascii_uppercase().as_str() {
        "" => return None,
        "NULL" => return Some(Filter { column: column.into(), op: IsNull, values: Vec::new() }),
        "!NULL" | "NOT NULL" => return Some(Filter { column: column.into(), op: NotNull, values: Vec::new() }),
        _ => {}
    }
    // A range of numbers or dates; other text with `..` in it is searched for as is.
    if let Some((from, to)) = s.split_once("..") {
        let (from, to) = (from.trim(), to.trim());
        let bound = |v: &str| v.is_empty() || v.starts_with(|c: char| c.is_ascii_digit() || c == '-');
        if !(from.is_empty() && to.is_empty()) && bound(from) && bound(to) {
            return Some(Filter { column: column.into(), op: Between, values: vec![from.into(), to.into()] });
        }
    }
    // Longest prefixes first, so "!=" isn't read as "!" and ">=" as ">".
    const PREFIXES: [(&str, FilterOp); 12] = [
        ("!=", NotEq),
        ("<>", NotEq),
        (">=", Ge),
        ("<=", Le),
        ("!~", NotLike),
        ("=", Eq),
        (">", Gt),
        ("<", Lt),
        ("!", NotContains),
        ("^", StartsWith),
        ("$", EndsWith),
        ("~", Like),
    ];
    let (op, rest) = PREFIXES
        .iter()
        .find_map(|(prefix, op)| s.strip_prefix(prefix).map(|rest| (*op, rest)))
        .unwrap_or((Contains, s));
    let values: Vec<String> = match op {
        // A comparison takes one value; commas may be part of it (e.g. a decimal).
        Gt | Ge | Lt | Le => vec![rest.trim().to_string()],
        _ => rest.split(',').map(|v| v.trim().to_string()).collect(),
    };
    let values: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
    (!values.is_empty()).then(|| Filter { column: column.into(), op, values })
}

/// SQL ` WHERE …` (or empty) for `filters`, with every value as a bound parameter.
/// `types` maps column name to its type; filters on unknown columns are skipped.
/// Numeric columns match exactly: plain input means `=`, `!` means `!=`, and every value
/// must be a number (MySQL would otherwise quietly compare "abc" as 0).
fn where_clause(
    engine: Engine,
    filters: &[Filter],
    types: &HashMap<&str, &str>,
) -> Result<(String, Vec<String>), sqlx::Error> {
    use FilterOp::*;
    let mut params: Vec<String> = Vec::new();
    let mut placeholder = |value: String| {
        params.push(value);
        match engine {
            Engine::Postgres => format!("${}", params.len()),
            _ => "?".to_string(),
        }
    };
    let mut clauses = Vec::new();
    for f in filters {
        let Some(data_type) = types.get(f.column.as_str()) else { continue };
        let numeric = is_numeric(engine, data_type);
        let op = match (numeric, f.op) {
            (true, Contains) => Eq,
            (true, NotContains) => NotEq,
            (_, op) => op,
        };
        if numeric && matches!(op, Eq | NotEq | Gt | Ge | Lt | Le | Between) {
            if let Some(bad) = f.values.iter().find(|v| !(op == Between && v.is_empty()) && v.parse::<f64>().is_err()) {
                return Err(sqlx::Error::InvalidArgument(format!(
                    "\"{}\" is a numeric column; \"{bad}\" is not a number",
                    f.column
                )));
            }
        }
        let col = match engine {
            Engine::MySql => quote_mysql(&f.column),
            _ => quote_ident(&f.column),
        };
        // Text matching works on any type once it is cast to text.
        let text = match engine {
            Engine::Postgres => format!("{col}::text"),
            Engine::MySql => format!("CAST({col} AS CHAR)"),
            // Redis and MongoDB never get here (no SQL pool).
            Engine::Sqlite | Engine::Redis | Engine::Mongo => format!("CAST({col} AS TEXT)"),
        };
        // ILIKE: Postgres LIKE is case-sensitive, MySQL's and SQLite's usually aren't.
        let like = if engine == Engine::Postgres { "ILIKE" } else { "LIKE" };
        // Backslash is the default LIKE escape in Postgres and MySQL; SQLite has none.
        let escape = if engine == Engine::Sqlite { " ESCAPE '\\'" } else { "" };
        // Postgres won't compare a text parameter with e.g. an integer; cast it to the column type.
        let typed = |p: String| match engine {
            Engine::Postgres => format!("CAST({p} AS {data_type})"),
            _ => p,
        };
        let values = f.values.iter().cloned();
        let clause = match op {
            Contains | StartsWith | EndsWith | Like => values
                .map(|v| {
                    let pattern = match op {
                        Contains => format!("%{}%", like_escape(&v)),
                        StartsWith => format!("{}%", like_escape(&v)),
                        EndsWith => format!("%{}", like_escape(&v)),
                        _ => v,
                    };
                    format!("{text} {like} {}{escape}", placeholder(pattern))
                })
                .collect::<Vec<_>>()
                .join(" OR "),
            // Negative filters keep NULL rows: a NULL doesn't contain or equal the value.
            NotContains | NotLike => {
                let tests: Vec<String> = values
                    .map(|v| {
                        let pattern = if op == NotContains { format!("%{}%", like_escape(&v)) } else { v };
                        format!("{text} NOT {like} {}{escape}", placeholder(pattern))
                    })
                    .collect();
                format!("{col} IS NULL OR ({})", tests.join(" AND "))
            }
            Eq => {
                let list: Vec<String> = values.map(|v| typed(placeholder(v))).collect();
                format!("{col} IN ({})", list.join(", "))
            }
            NotEq => {
                let list: Vec<String> = values.map(|v| typed(placeholder(v))).collect();
                format!("{col} IS NULL OR {col} NOT IN ({})", list.join(", "))
            }
            Gt | Ge | Lt | Le => {
                let op = match op {
                    Gt => ">",
                    Ge => ">=",
                    Lt => "<",
                    _ => "<=",
                };
                let value = f.values[0].clone();
                format!("{col} {op} {}", typed(placeholder(value)))
            }
            Between => {
                let mut bounds = Vec::new();
                if !f.values[0].is_empty() {
                    bounds.push(format!("{col} >= {}", typed(placeholder(f.values[0].clone()))));
                }
                let end = f.values[1].clone();
                if !end.is_empty() {
                    // Before the next day, so every time on the last day is included.
                    bounds.push(match crate::datepicker::next_day(&end).filter(|_| !numeric) {
                        Some(next) => format!("{col} < {}", typed(placeholder(next))),
                        None => format!("{col} <= {}", typed(placeholder(end))),
                    });
                }
                bounds.join(" AND ")
            }
            IsNull => format!("{col} IS NULL"),
            NotNull => format!("{col} IS NOT NULL"),
        };
        clauses.push(format!("({clause})"));
    }
    let sql = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };
    Ok((sql, params))
}

/// Whether a column holds numbers, judged from its declared type.
pub(crate) fn is_numeric(engine: Engine, data_type: &str) -> bool {
    let ty = data_type.to_ascii_lowercase();
    if engine == Engine::Sqlite {
        // SQLite's type affinity rules: any type naming INT, REAL, FLOA, DOUB, NUM or DEC.
        return ["int", "real", "floa", "doub", "num", "dec"].iter().any(|k| ty.contains(k));
    }
    let base = ty.split(['(', ' ']).next().unwrap_or("");
    matches!(
        base,
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "decimal" | "numeric"
            | "real" | "float" | "double" | "int2" | "int4" | "int8" | "float4" | "float8" | "serial"
            | "bigserial" | "smallserial"
    )
}

/// Make `%`, `_` and `\` match themselves inside a LIKE pattern.
fn like_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// MySQL types whose values are bytes, shown as a hex preview instead of text.
pub(crate) fn is_binary(data_type: &str) -> bool {
    matches!(
        data_type.to_ascii_lowercase().as_str(),
        "binary" | "varbinary" | "blob" | "tinyblob" | "mediumblob" | "longblob" | "bit" | "geometry"
            | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon"
            | "geometrycollection"
    )
}

/// Quote a MySQL identifier with backticks, doubling any inside it.
pub(crate) fn quote_mysql(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// Postgres objects outside `public` are shown schema-qualified.
pub(crate) fn qualify(schema: &str, name: String) -> String {
    if schema == "public" {
        name
    } else {
        format!("{schema}.{name}")
    }
}

/// Quote an SQL identifier with double quotes, doubling any inside it.
pub(crate) fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// "10,183 rows, 76.6 MB, InnoDB", skipping parts that are unknown.
fn table_detail(rows: Option<i64>, bytes: Option<i64>, engine: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(rows) = rows {
        parts.push(format!("{} {}", group_digits(rows), if rows == 1 { "row" } else { "rows" }));
    }
    if let Some(bytes) = bytes {
        parts.push(format_bytes(bytes));
    }
    parts.extend(engine.filter(|e| !e.is_empty()).map(String::from));
    parts.join(", ")
}

fn group_digits(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

/// Decimal units, as DbGate and most database tools show sizes.
fn format_bytes(bytes: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_engine_swaps_only_untouched_defaults() {
        let mut c = ConnConfig::default();
        c.set_engine(Engine::MySql);
        assert_eq!((c.port.as_str(), c.user.as_str()), ("3306", "root"));

        c.port = "3307".into();
        c.set_engine(Engine::Postgres);
        assert_eq!((c.port.as_str(), c.user.as_str()), ("3307", "postgres"));
    }

    #[test]
    fn parses_urls_and_hides_passwords() {
        for (url, engine, address) in [
            ("postgres://u:p%40ss@db.x:5432/app?sslmode=require", Engine::Postgres, "db.x:5432"),
            ("postgresql://db.x/app", Engine::Postgres, "db.x"),
            ("mysql://root:secret@127.0.0.1:3306/shop", Engine::MySql, "127.0.0.1:3306"),
            ("mariadb://root@maria:3306", Engine::MySql, "maria:3306"),
            ("sqlite:///abs/data.db?mode=ro", Engine::Sqlite, "/abs/data.db"),
            ("sqlite:rel.db", Engine::Sqlite, "rel.db"),
        ] {
            let mut c = ConnConfig { use_url: true, ..Default::default() };
            c.set_url(url.into());
            assert_eq!(c.engine, engine, "{url}");
            assert_eq!(c.address(), address, "{url}");
            assert!(!c.display_name().contains("p%40ss") && !c.display_name().contains("secret"));
            assert!(c.options().is_ok(), "{url}");
        }

        let mut c = ConnConfig { use_url: true, ..Default::default() };
        c.set_url("mssql://x".into());
        assert!(c.options().err().unwrap().starts_with("Unsupported URL"));
        for (url, engine) in [
            ("redis://h:6380/2", Engine::Redis),
            ("rediss://h", Engine::Redis),
            ("mongodb://h/app", Engine::Mongo),
            ("mongodb+srv://cluster.example/app", Engine::Mongo),
        ] {
            assert_eq!(Engine::from_url(url), Some(engine), "{url}");
            assert!(!engine.is_sql());
        }
        c.set_url("  ".into());
        assert_eq!(c.options().err().as_deref(), Some("Connection URL is required"));
    }

    #[test]
    fn search_matches_visible_fields_only() {
        let c = ConnConfig { name: "Prod Orders".into(), host: "db.example.com".into(), database: "shop".into(), password: "hunter2".into(), ..Default::default() };
        for q in ["prod", "orders", "example", "5432", "postgresql", "shop"] {
            assert!(c.matches(q), "{q}");
        }
        assert!(!c.matches("hunter2"), "password must not be searchable");
        let u = ConnConfig { use_url: true, url: "postgres://u:hunter2@db.x/app".into(), ..Default::default() };
        assert!(u.matches("db.x") && !u.matches("hunter2"));
    }

    #[test]
    fn formats_table_details() {
        assert_eq!(table_detail(Some(10_183), Some(76_600_000), Some("InnoDB")), "10,183 rows, 76.6 MB, InnoDB");
        assert_eq!(table_detail(Some(1), Some(512), None), "1 row, 512 B");
        assert_eq!(table_detail(None, Some(32_768), Some("")), "32.8 KB");
        assert_eq!(table_detail(None, None, None), "");
        assert_eq!(group_digits(1_234_567), "1,234,567");
        assert_eq!(group_digits(999), "999");
        assert_eq!(quote_ident(r#"we"ird"#), r#""we""ird""#);
    }

    #[test]
    fn parses_and_builds_ranges() {
        let f = parse_filter("at", "2025-01-01..2025-01-31").unwrap();
        assert_eq!((f.op, f.values.clone()), (FilterOp::Between, vec!["2025-01-01".to_string(), "2025-01-31".to_string()]));
        assert_eq!(parse_filter("at", "..2025-01-31").unwrap().values, ["", "2025-01-31"]);
        assert_eq!(parse_filter("n", "1..5").unwrap().op, FilterOp::Between);
        assert_eq!(parse_filter("s", "a..b").unwrap().op, FilterOp::Contains, "text with dots is a search");
        assert!(parse_filter("s", "..").is_some_and(|f| f.op == FilterOp::Contains));

        let types: HashMap<&str, &str> = [("at", "datetime"), ("n", "int")].into_iter().collect();
        let (sql, params) = where_clause(Engine::MySql, &[f], &types).unwrap();
        assert_eq!(sql, " WHERE (`at` >= ? AND `at` < ?)");
        assert_eq!(params, ["2025-01-01", "2025-02-01"]);
        let (sql, params) = where_clause(Engine::Postgres, &[parse_filter("n", "1..5").unwrap()], &types).unwrap();
        assert_eq!(sql, " WHERE (\"n\" >= CAST($1 AS int) AND \"n\" <= CAST($2 AS int))");
        assert_eq!(params, ["1", "5"]);
        assert!(where_clause(Engine::MySql, &[parse_filter("n", "1..x5").unwrap_or_else(|| parse_filter("n", "1..9x").unwrap())], &types).is_err());
    }

    #[test]
    fn parses_filter_syntax() {
        use FilterOp::*;
        let f = |s: &str| parse_filter("c", s).map(|f| (f.op, f.values));
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(f("  "), None);
        assert_eq!(f("abc"), Some((Contains, v(&["abc"]))));
        assert_eq!(f("a, b ,"), Some((Contains, v(&["a", "b"]))));
        assert_eq!(f("=GET,POST"), Some((Eq, v(&["GET", "POST"]))));
        assert_eq!(f("!=200, 204"), Some((NotEq, v(&["200", "204"]))));
        assert_eq!(f("<>x"), Some((NotEq, v(&["x"]))));
        assert_eq!(f("!foo"), Some((NotContains, v(&["foo"]))));
        assert_eq!(f("!~a%b"), Some((NotLike, v(&["a%b"]))));
        assert_eq!(f("~a_c"), Some((Like, v(&["a_c"]))));
        assert_eq!(f("^api"), Some((StartsWith, v(&["api"]))));
        assert_eq!(f("$.woff"), Some((EndsWith, v(&[".woff"]))));
        assert_eq!(f(">=1,5"), Some((Ge, v(&["1,5"]))), "comparisons keep commas");
        assert_eq!(f("< 10"), Some((Lt, v(&["10"]))));
        assert_eq!(f("null"), Some((IsNull, vec![])));
        assert_eq!(f("!NULL"), Some((NotNull, vec![])));
        assert_eq!(f("!="), None, "operator alone is incomplete");
        assert_eq!(f(">"), None);
    }

    #[test]
    fn builds_parameterised_where_clauses() {
        let types = HashMap::from([("ms", "integer"), ("path", "text")]);
        let filters = [
            parse_filter("path", "50%_off").unwrap(),
            parse_filter("ms", ">5").unwrap(),
            parse_filter("ms", "!=1,2").unwrap(),
            parse_filter("missing", "x").unwrap(),
        ];
        let (sql, params) = where_clause(Engine::Postgres, &filters, &types).unwrap();
        assert_eq!(
            sql,
            r#" WHERE ("path"::text ILIKE $1) AND ("ms" > CAST($2 AS integer)) AND ("ms" IS NULL OR "ms" NOT IN (CAST($3 AS integer), CAST($4 AS integer)))"#
        );
        assert_eq!(params, [r"%50\%\_off%", "5", "1", "2"]);

        let (sql, _) = where_clause(Engine::MySql, &filters[..1], &types).unwrap();
        assert_eq!(sql, " WHERE (CAST(`path` AS CHAR) LIKE ?)");
        let (sql, _) = where_clause(Engine::Sqlite, &filters[..1], &types).unwrap();
        assert_eq!(sql, r#" WHERE (CAST("path" AS TEXT) LIKE ? ESCAPE '\')"#);
        assert_eq!(where_clause(Engine::Sqlite, &[], &types).unwrap().0, "");

        // Numeric columns: plain input is exact, ! is not-equal, LIKE only when asked for.
        let mysql = HashMap::from([("status", "int unsigned"), ("price", "decimal(10,2)")]);
        let (sql, params) = where_clause(
            Engine::MySql,
            &[parse_filter("status", "404,500").unwrap(), parse_filter("price", "!9.5").unwrap()],
            &mysql,
        )
        .unwrap();
        assert_eq!(sql, " WHERE (`status` IN (?, ?)) AND (`price` IS NULL OR `price` NOT IN (?))");
        assert_eq!(params, ["404", "500", "9.5"]);
        let (sql, _) = where_clause(Engine::MySql, &[parse_filter("status", "^40").unwrap()], &mysql).unwrap();
        assert_eq!(sql, " WHERE (CAST(`status` AS CHAR) LIKE ?)");
        let err = where_clause(Engine::MySql, &[parse_filter("status", "abc").unwrap()], &mysql).unwrap_err();
        assert_eq!(err.to_string(), r#""status" is a numeric column; "abc" is not a number"#);

        assert!(is_numeric(Engine::Postgres, "double precision") && is_numeric(Engine::Postgres, "numeric(12,2)"));
        assert!(!is_numeric(Engine::Postgres, "character varying(255)") && !is_numeric(Engine::MySql, "datetime(6)"));
        assert!(is_numeric(Engine::Sqlite, "UNSIGNED BIG INT") && !is_numeric(Engine::Sqlite, "TEXT"));
    }

    #[test]
    fn wide_tables_page_fewer_rows() {
        assert_eq!(page_rows(4), PAGE_SIZE);
        assert_eq!(page_rows(90), 66);
        assert_eq!(page_rows(500), 50);
    }

    #[tokio::test]
    async fn reads_sqlite_trigger_definition() {
        let path = std::env::temp_dir().join(format!("nidoran-def-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE t (a INT); CREATE TRIGGER t_ins AFTER INSERT ON t BEGIN SELECT 1; END;").await.unwrap();
        let trigger = pool.objects("main").await.unwrap().into_iter().find(|o| o.kind == ObjectKind::Trigger).unwrap();
        let def = pool.definition("main", &trigger).await.unwrap();
        assert!(def.starts_with("CREATE TRIGGER t_ins AFTER INSERT ON t") && def.ends_with("END;"), "{def}");
        let table = DbObject::new(ObjectKind::Table, "t".into(), "");
        assert!(pool.definition("main", &table).await.is_err());
        drop(pool);
        let _ = std::fs::remove_file(&path);
    }

    /// Creates its own objects; run with the servers from `browses_real_servers`.
    #[tokio::test]
    #[ignore]
    async fn reads_definitions_on_real_servers() {
        use ObjectKind::*;
        let check = |objects: &[DbObject], kind: ObjectKind, name: &str| {
            objects.iter().find(|o| o.kind == kind && o.table == name).cloned().unwrap_or_else(|| panic!("{name} not listed"))
        };
        if let Ok(url) = std::env::var("NIDORAN_TEST_PG") {
            let (pool, _, _) = connect(&ConnConfig { use_url: true, url, ..Default::default() }).await.unwrap();
            // Raw driver calls: the app's statement splitter breaks on `;` inside bodies.
            let Pool::Postgres(p) = &pool else { unreachable!() };
            sqlx::raw_sql("DROP TABLE IF EXISTS def_t CASCADE; CREATE TABLE def_t (a int); \
                CREATE OR REPLACE FUNCTION def_add(x int) RETURNS int LANGUAGE sql AS 'SELECT x + 1'; \
                CREATE OR REPLACE FUNCTION def_add(x int, y int) RETURNS int LANGUAGE sql AS 'SELECT x + y'; \
                CREATE OR REPLACE FUNCTION def_touch() RETURNS trigger LANGUAGE plpgsql AS $$BEGIN RETURN NEW; END$$; \
                CREATE TRIGGER def_trg BEFORE INSERT ON def_t FOR EACH ROW EXECUTE FUNCTION def_touch();").execute(&**p).await.unwrap();
            let objects = pool.objects("postgres").await.unwrap();
            let def = pool.definition("postgres", &check(&objects, Function, "def_add")).await.unwrap();
            // Both overloads.
            assert_eq!(def.matches("CREATE OR REPLACE FUNCTION public.def_add").count(), 2, "{def}");
            let def = pool.definition("postgres", &check(&objects, Trigger, "def_trg")).await.unwrap();
            assert!(def.starts_with("CREATE TRIGGER def_trg BEFORE INSERT ON def_t") && def.ends_with(';'), "{def}");
            sqlx::raw_sql("DROP TABLE def_t CASCADE; DROP FUNCTION def_add(int); DROP FUNCTION def_add(int, int); DROP FUNCTION def_touch();")
                .execute(&**p)
                .await
                .unwrap();
        }
        if let Ok(url) = std::env::var("NIDORAN_TEST_MYSQL") {
            let (pool, _, _) = connect(&ConnConfig { use_url: true, url, ..Default::default() }).await.unwrap();
            for sql in [
                "DROP TABLE IF EXISTS def_t",
                "CREATE TABLE def_t (a INT)",
                "DROP PROCEDURE IF EXISTS def_proc",
                "CREATE PROCEDURE def_proc(IN n INT) BEGIN SELECT n; SELECT n + 1; END",
                "CREATE TRIGGER def_trg AFTER INSERT ON def_t FOR EACH ROW BEGIN SET @x = NEW.a; END",
                "DROP EVENT IF EXISTS def_evt",
                "CREATE EVENT def_evt ON SCHEDULE EVERY 1 DAY DISABLE DO SELECT 1",
            ] {
                let Pool::MySql(p) = &pool else { unreachable!() };
                sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(p).await.unwrap();
            }
            let objects = pool.objects("shop").await.unwrap();
            let def = pool.definition("shop", &check(&objects, Procedure, "def_proc")).await.unwrap();
            assert!(def.contains("PROCEDURE `def_proc`(IN n INT)") && def.contains("SELECT n + 1"), "{def}");
            let def = pool.definition("shop", &check(&objects, Trigger, "def_trg")).await.unwrap();
            assert!(def.contains("TRIGGER `def_trg` AFTER INSERT ON `def_t`"), "{def}");
            let def = pool.definition("shop", &check(&objects, Event, "def_evt")).await.unwrap();
            assert!(def.contains("EVENT `def_evt` ON SCHEDULE EVERY 1 DAY"), "{def}");
            for sql in ["DROP TABLE def_t", "DROP PROCEDURE def_proc", "DROP EVENT def_evt"] {
                pool.run("shop", sql).await.unwrap();
            }
        }
    }

    #[tokio::test]
    async fn aggregates_sqlite_rows() {
        let path = std::env::temp_dir().join(format!("nidoran-agg-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE o (k TEXT, n INTEGER, s TEXT); \
            INSERT INTO o VALUES ('a', 1, 'x'), ('a', 3, NULL), ('b', 5, 'y');").await.unwrap();
        let t = TableRef { database: "main".into(), schema: None, name: "o".into(), display: "o".into() };
        let aggs = [(Agg::Sum, "n".to_string()), (Agg::Count, "s".to_string()), (Agg::Avg, "s".to_string())];
        let out = pool.aggregate(&t, &[], &["k".into()], &aggs).await.unwrap();
        // Average of a text column is left out; biggest group first.
        assert_eq!(out.columns, ["k", "rows", "sum(n)", "count(s)"]);
        assert_eq!(out.rows[0], [Some("a".into()), Some("2".into()), Some("4".into()), Some("1".into())]);
        // No grouping: one row over the filtered table.
        let filters: Vec<Filter> = parse_filter("n", ">2").into_iter().collect();
        let out = pool.aggregate(&t, &filters, &[], &[(Agg::Max, "n".into())]).await.unwrap();
        assert_eq!(out.rows, [[Some("2".into()), Some("5".into())]]);
        drop(pool);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn searches_every_column_of_every_table() {
        let path = std::env::temp_dir().join(format!("nidoran-search-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE a (id INTEGER, name TEXT, note TEXT, raw BLOB); \
            INSERT INTO a VALUES (1, 'Abby', 'x', x'00'), (5, 'bob', 'tab', NULL), (7, NULL, NULL, NULL); \
            CREATE TABLE b (n INTEGER, label TEXT); INSERT INTO b VALUES (5, '5%')").await.unwrap();
        let tables = pool.columns("main").await.unwrap();
        let mut found = Vec::new();
        pool.search("main", &tables, "ab", |i, r| found.push((tables[i].name.clone(), r.unwrap()))).await.unwrap();
        assert_eq!(found, [("a".into(), vec![("name".into(), 1), ("note".into(), 1)]), ("b".into(), vec![])]);
        let mut found = Vec::new();
        pool.search("main", &tables, "5", |i, r| found.push((tables[i].name.clone(), r.unwrap()))).await.unwrap();
        assert_eq!(found, [("a".into(), vec![("id".into(), 1)]), ("b".into(), vec![("n".into(), 1), ("label".into(), 1)])]);
        let mut found = Vec::new();
        pool.search("main", &tables, "%", |i, r| found.push((tables[i].name.clone(), r.unwrap()))).await.unwrap();
        assert_eq!(found[1].1, [("label".to_string(), 1)], "% is literal");
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn read_only_connections_refuse_writes() {
        let path = std::env::temp_dir().join(format!("nidoran-ro-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let mut c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE t (a INTEGER)").await.unwrap();
        pool.close().await;
        c.safety = Safety::ReadOnly;
        let (pool, _, _) = connect(&c).await.unwrap();
        assert!(pool.run("main", "SELECT * FROM t").await.is_ok());
        assert!(pool.run("main", "INSERT INTO t VALUES (1)").await.is_err());
        let session = QuerySession::default();
        let id = RunId::default();
        assert!(pool.run_session(&session, "main", "INSERT INTO t VALUES (1)", &id, 10, true).await.is_err());
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn pages_sqlite_rows_as_text() {
        let path = std::env::temp_dir().join(format!("nidoran-page-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        if let Pool::Sqlite(p) = &pool {
            sqlx::query(r#"CREATE TABLE "odd ""name""" (id INTEGER, price REAL, note TEXT, raw BLOB)"#).execute(p).await.unwrap();
            sqlx::query(r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 250)
                INSERT INTO "odd ""name""" SELECT i, i * 1.5, NULL, x'00ff' FROM n"#)
                .execute(p).await.unwrap();
        }
        let objects = pool.objects("main").await.unwrap();
        let table = objects[0].table_ref("main");
        assert_eq!(table.name, r#"odd "name""#);

        let first = pool.page(&table, 0, &[], None, &[]).await.unwrap();
        let names: Vec<&str> = first.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "price", "note", "raw"]);
        assert_eq!(first.columns[1].data_type, "REAL");
        assert_eq!((first.rows.len(), first.has_more), (PAGE_SIZE, true));
        assert_eq!(first.rows[0], [Some("1".into()), Some("1.5".into()), None, Some("0x00FF".into())]);

        let filtered = |input: &str, col: &str| {
            let filter = parse_filter(col, input).unwrap();
            let (pool, table) = (pool.clone(), table.clone());
            async move { pool.page(&table, 0, &[filter], None, &[]).await.unwrap().rows }
        };
        assert_eq!(filtered("=7,9", "id").await.len(), 2);
        assert_eq!(filtered(">240", "id").await.len(), 10, "numeric compare, not text");
        assert_eq!(filtered("12", "id").await.len(), 1, "numeric column: exact match, not contains");
        assert_eq!(filtered("^12", "id").await.len(), 11, "starts-with still uses LIKE: 12, 120-129");
        assert_eq!(filtered("!=1", "id").await.len(), PAGE_SIZE);
        assert_eq!(filtered("NULL", "note").await.len(), PAGE_SIZE);
        assert!(filtered("!NULL", "note").await.is_empty());
        let not_a_number = pool.page(&table, 0, &[parse_filter("price", "%").unwrap()], None, &[]).await;
        assert_eq!(not_a_number.unwrap_err(), r#""price" is a numeric column; "%" is not a number"#);

        let rest = pool.page(&table, PAGE_SIZE, &[], None, &[]).await.unwrap();
        assert_eq!((rest.rows.len(), rest.has_more), (50, false));
        assert_eq!(rest.rows[49][0].as_deref(), Some("250"));

        // Sorted by the numeric value (250 first), not its text ("99" would win).
        let desc = Sort { column: "id".into(), descending: true };
        let sorted = pool.page(&table, 0, &[parse_filter("id", ">5").unwrap()], Some(&desc), &[]).await.unwrap();
        assert_eq!(sorted.rows[0][0].as_deref(), Some("250"));
        assert_eq!(sorted.rows[1][0].as_deref(), Some("249"));

        // Ties on the sort column are ordered by the tiebreak column.
        let by_note = Sort { column: "note".into(), descending: false };
        let tied = pool.page(&table, 0, &[], Some(&by_note), &["id".into()]).await.unwrap();
        let ids: Vec<_> = tied.rows.iter().take(3).map(|r| r[0].as_deref()).collect();
        assert_eq!(ids, [Some("1"), Some("2"), Some("3")]);
        let desc_ties = Sort { column: "note".into(), descending: true };
        let rest = pool.page(&table, PAGE_SIZE, &[], Some(&desc_ties), &["id".into()]).await.unwrap();
        assert_eq!(rest.rows[49][0].as_deref(), Some("250"));

        pool.close().await;
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn saves_row_edits_in_one_transaction() {
        let path = std::env::temp_dir().join(format!("nidoran-edit-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        pool.run("main", "create table t (id integer primary key, name text, note text); \
                          insert into t values (1, 'a', 'x'), (2, 'b', null)").await.unwrap();
        let table = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let cell = |column: &str, value: Option<&str>| CellValue {
            column: column.into(),
            data_type: "TEXT".into(),
            value: value.map(Into::into),
        };
        let update = |id: &str, set: Vec<CellValue>| RowUpdate { key: vec![cell("id", Some(id))], set };

        let edits = [
            update("1", vec![cell("name", Some("it's")), cell("note", None)]),
            update("2", vec![cell("note", Some("new"))]),
        ];
        assert_eq!(
            save_preview(Engine::Sqlite, &table, &RowChanges { updates: edits[..1].to_vec(), ..Default::default() }),
            "UPDATE \"main\".\"t\"\nSET \"name\" = 'it''s',\n    \"note\" = NULL\nWHERE \"id\" = '1';"
        );
        pool.update_rows(&table, &edits).await.unwrap();
        let rows = pool.run("main", "select name, note from t order by id").await.unwrap().rows;
        assert_eq!(rows, vec![vec![Some("it's".into()), None], vec![Some("b".into()), Some("new".into())]]);

        // A row that's gone fails the whole save; the first update is rolled back.
        let edits = [update("1", vec![cell("name", Some("changed"))]), update("99", vec![cell("name", Some("z"))])];
        let err = pool.update_rows(&table, &edits).await.unwrap_err();
        assert!(err.contains("Nothing was saved"), "{err}");
        let rows = pool.run("main", "select name from t where id = 1").await.unwrap().rows;
        assert_eq!(rows[0][0].as_deref(), Some("it's"));

        // New rows: one blank (all defaults), one typed, one copied with an override.
        let ins = |values: Vec<(&str, NewValue)>, copy_of: Option<&str>| RowInsert {
            values: values
                .into_iter()
                .map(|(c, v)| InsertValue { column: c.into(), data_type: "TEXT".into(), value: v })
                .collect(),
            copy_of: copy_of.map(|id| vec![cell("id", Some(id))]),
        };
        let rows = [
            ins(vec![("id", NewValue::Default), ("name", NewValue::Default), ("note", NewValue::Default)], None),
            ins(vec![("id", NewValue::Value(Some("10".into()))), ("name", NewValue::Value(Some("ten".into()))), ("note", NewValue::Default)], None),
            ins(vec![("id", NewValue::Default), ("name", NewValue::Copy), ("note", NewValue::Value(Some("copied".into())))], Some("1")),
        ];
        assert_eq!(
            save_preview(Engine::Sqlite, &table, &RowChanges { inserts: rows[2..].to_vec(), ..Default::default() }),
            "INSERT INTO \"main\".\"t\" (\"name\", \"note\")\nSELECT \"name\", 'copied'\nFROM \"main\".\"t\"\nWHERE \"id\" = '1';"
        );
        pool.save_rows(&table, &RowChanges { inserts: rows.to_vec(), ..Default::default() }, &[]).await.unwrap();
        let out = pool.run("main", "select id, name, note from t where id > 2 order by id").await.unwrap().rows;
        assert_eq!(
            out,
            vec![
                vec![Some("3".into()), None, None],
                vec![Some("10".into()), Some("ten".into()), None],
                vec![Some("11".into()), Some("it's".into()), Some("copied".into())],
            ]
        );
        // Copying a row that's gone saves nothing, updates included.
        let gone = [ins(vec![("name", NewValue::Copy)], Some("99"))];
        let upd = [update("2", vec![cell("name", Some("never"))])];
        assert!(pool
            .save_rows(&table, &RowChanges { updates: upd.to_vec(), inserts: gone.to_vec(), ..Default::default() }, &[])
            .await
            .is_err());
        let out = pool.run("main", "select name from t where id = 2").await.unwrap().rows;
        assert_eq!(out[0][0].as_deref(), Some("b"));

        // Deletes: run last, one row each; a missing row cancels the whole save.
        let key = |id: &str| vec![cell("id", Some(id))];
        assert_eq!(
            save_preview(Engine::Sqlite, &table, &RowChanges { deletes: vec![key("10")], ..Default::default() }),
            "DELETE FROM \"main\".\"t\"\nWHERE \"id\" = '10';"
        );
        let missing = RowChanges { deletes: vec![key("10"), key("99")], ..Default::default() };
        assert!(pool.save_rows(&table, &missing, &[]).await.is_err());
        pool.save_rows(&table, &RowChanges { deletes: vec![key("10"), key("11")], ..Default::default() }, &[]).await.unwrap();
        let ids = pool.run("main", "select id from t order by id").await.unwrap().rows;
        assert_eq!(ids, vec![vec![Some("1".into())], vec![Some("2".into())], vec![Some("3".into())]]);

        assert!(editable("text", Some("short")));
        assert!(!editable("text", Some(&"x".repeat(CELL_LIMIT as usize))), "may be cut off");
        assert!(editable("jsonb", Some(&"x".repeat(CELL_LIMIT as usize))));
        assert!(!editable("varbinary(16)", Some("0x00")));
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn runs_raw_sqlite_queries() {
        let path = std::env::temp_dir().join(format!("nidoran-run-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        let out = pool
            .run("main", "create table t (id integer, name text, data blob); insert into t values (1, 'a', x'0102'), (2, null, null)")
            .await
            .unwrap();
        assert_eq!((out.statements, out.affected), (2, 2));
        assert!(out.columns.is_empty());
        let out = pool.run("main", "select id, name, data, id * 1.5 as f from t order by id").await.unwrap();
        assert_eq!(out.columns, ["id", "name", "data", "f"]);
        assert_eq!(
            out.rows,
            vec![
                vec![Some("1".into()), Some("a".into()), Some("0x0102".into()), Some("1.5".into())],
                vec![Some("2".into()), None, None, Some("3".into())],
            ]
        );
        assert!(pool.run("main", "select * from missing").await.is_err());
        // JSON-looking values aren't cut at CELL_LIMIT, other text is.
        let json = format!("[{}]", vec!["1"; 400].join(","));
        let out = pool.run("main", &format!("select '{json}', '{}'", "x".repeat(800))).await.unwrap();
        assert_eq!(out.rows[0][0].as_deref(), Some(json.as_str()));
        assert_eq!(out.rows[0][1].as_ref().map(String::len), Some(CELL_LIMIT as usize));
        let tables = pool.columns("main").await.unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "name", "data"]);
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn lists_sqlite_databases_and_objects() {
        let path = std::env::temp_dir().join(format!("nidoran-browse-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        if let Pool::Sqlite(p) = &pool {
            for sql in [
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)",
                "CREATE VIEW names AS SELECT name FROM users",
                "CREATE TRIGGER touch AFTER INSERT ON users BEGIN SELECT 1; END",
            ] {
                sqlx::query(sql).execute(p).await.unwrap();
            }
        }

        assert_eq!(pool.databases().await.unwrap(), ["main"]);
        let objects = pool.objects("main").await.unwrap();
        let got: Vec<(ObjectKind, &str, &str)> =
            objects.iter().map(|o| (o.kind, o.name.as_str(), o.detail.as_str())).collect();
        assert_eq!(
            got,
            [
                (ObjectKind::View, "names", ""),
                (ObjectKind::Trigger, "touch", "on users"),
                (ObjectKind::Table, "users", ""),
            ]
        );
        assert!(pool.objects("nope").await.is_err(), "unknown database is an error, not empty");

        pool.close().await;
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn connects_to_sqlite_and_reports_errors() {
        let path = std::env::temp_dir().join(format!("nidoran-test-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig {
            engine: Engine::Sqlite,
            database: path.display().to_string(),
            ..Default::default()
        };
        let (pool, version, _) = connect(&c).await.unwrap();
        assert!(version.starts_with("SQLite 3"), "{version}");
        pool.close().await;

        let by_url = ConnConfig {
            use_url: true,
            url: format!("sqlite://{}", path.display()),
            ..Default::default()
        };
        let (pool, _, _) = connect(&by_url).await.unwrap();
        pool.close().await;
        std::fs::remove_file(&path).unwrap();

        // Missing file must fail, not silently create one.
        assert!(connect(&c).await.is_err());
        assert!(connect(&by_url).await.is_err());
        let bad_port = ConnConfig { port: "abc".into(), ..Default::default() };
        assert_eq!(connect(&bad_port).await.err().as_deref(), Some("Invalid port \"abc\""));
    }

    /// Query-tab sessions, transactions, result sets, EXPLAIN, activity, search and
    /// read-only connections on real servers (same env vars as `browses_real_servers`;
    /// creates and drops its own tables).
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL"]
    async fn runs_sessions_on_real_servers() {
        for (var, db) in [("NIDORAN_TEST_PG", "postgres"), ("NIDORAN_TEST_MYSQL", "shop")] {
            let Ok(url) = std::env::var(var) else { continue };
            let mut c = ConnConfig { use_url: true, url, ..Default::default() };
            let (pool, _, _) = connect(&c).await.unwrap();
            let engine = if var.ends_with("PG") { Engine::Postgres } else { Engine::MySql };
            pool.run(db, "DROP TABLE IF EXISTS nid_s").await.unwrap();
            pool.run(db, "CREATE TABLE nid_s (id INT PRIMARY KEY, name VARCHAR(20))").await.unwrap();
            pool.run(db, "INSERT INTO nid_s VALUES (1, 'alpha'), (2, 'beta'), (3, 'gamma')").await.unwrap();

            let session = QuerySession::default();
            let id = RunId::default();
            let run = |sql: &'static str| {
                let (pool, session, id) = (pool.clone(), session.clone(), id.clone());
                async move { pool.run_session(&session, db, sql, &id, 2, false).await }
            };
            // Session state carries over between runs.
            let set = if engine == Engine::Postgres { "SET application_name = 'nid'" } else { "SET @nid = 'kept'" };
            run(set).await.unwrap();
            let get = if engine == Engine::Postgres { "SELECT current_setting('application_name')" } else { "SELECT @nid" };
            let out = run(get).await.unwrap();
            assert_eq!(out.rows[0][0].as_deref(), Some(if engine == Engine::Postgres { "nid" } else { "kept" }), "{var}");
            assert!(id.load(std::sync::atomic::Ordering::Relaxed) > 0);

            // Transactions: open, visible only here, rolled back.
            run("BEGIN").await.unwrap();
            assert!(session.in_transaction(), "{var}");
            run("DELETE FROM nid_s WHERE id = 3").await.unwrap();
            assert!(session.in_transaction(), "{var}: still open after a statement");
            assert_eq!(pool.run(db, "SELECT COUNT(*) FROM nid_s").await.unwrap().rows[0][0].as_deref(), Some("3"));
            run("ROLLBACK").await.unwrap();
            assert!(!session.in_transaction(), "{var}");
            if engine == Engine::Postgres {
                // An error inside a transaction leaves it open (aborted) until rolled back.
                run("BEGIN").await.unwrap();
                assert!(run("SELECT * FROM missing_table").await.is_err());
                assert!(session.in_transaction());
                run("ROLLBACK").await.unwrap();
                assert!(!session.in_transaction());
            }

            // Every result set, each up to the limit (2), and later statements still run.
            let out = run("SELECT id FROM nid_s ORDER BY id; SELECT name FROM nid_s WHERE id = 1; UPDATE nid_s SET name = 'b' WHERE id = 2").await.unwrap();
            assert_eq!(out.sets.len(), 2, "{var}");
            assert!(out.sets[0].truncated && out.sets[0].rows.len() == 2);
            assert_eq!(out.rows, [[Some("alpha".to_string())]]);
            assert_eq!(pool.run(db, "SELECT name FROM nid_s WHERE id = 2").await.unwrap().rows[0][0].as_deref(), Some("b"));

            // EXPLAIN parses.
            let sql = crate::plan::explain_sql(engine, "SELECT * FROM nid_s WHERE name = 'x'", false);
            let out = pool.run_session(&session, db, &sql, &id, 100, false).await.unwrap();
            let plan = crate::plan::parse(engine, &out).unwrap();
            assert!(!plan.root.label.is_empty(), "{var}: {plan:?}");
            if engine == Engine::Postgres {
                let sql = crate::plan::explain_sql(engine, "SELECT * FROM nid_s", true);
                let out = pool.run_session(&session, db, &sql, &id, 100, false).await.unwrap();
                assert_eq!(crate::plan::parse(engine, &out).unwrap().unit, "ms");
            }

            // The session shows up in the activity list, and can be cancelled / ended.
            let (activity, idle) = pool.activity().await.unwrap();
            let me = id.load(std::sync::atomic::Ordering::Relaxed).to_string();
            assert!(activity.rows.iter().any(|r| r[0].as_deref() == Some(me.as_str())), "{var}: {:?}", activity.rows);
            assert_eq!(idle.len(), activity.rows.len());
            pool.kill(me.parse().unwrap(), true).await.unwrap();
            // Its connection is gone; the next run fails, then a fresh one opens.
            let _ = run("SELECT 1").await;

            // Search.
            let tables: Vec<SchemaTable> = pool.columns(db).await.unwrap().into_iter().filter(|t| t.name == "nid_s").collect();
            let mut found = Vec::new();
            pool.search(db, &tables, "AMM", |_, r| found.extend(r.unwrap())).await.unwrap();
            assert_eq!(found, [("name".to_string(), 1)], "{var}: case-insensitive contains");

            // Read-only connections refuse writes, on the server.
            c.safety = Safety::ReadOnly;
            let (ro, _, _) = connect(&c).await.unwrap();
            assert!(ro.run(db, "SELECT COUNT(*) FROM nid_s").await.is_ok());
            assert!(ro.run(db, "DELETE FROM nid_s").await.is_err(), "{var}");
            let ro_session = QuerySession::default();
            assert!(ro.run_session(&ro_session, db, "DELETE FROM nid_s", &id, 10, true).await.is_err(), "{var}");
            ro.close().await;

            pool.run(db, "DROP TABLE nid_s").await.unwrap();
            pool.close().await;
        }
    }

    /// Referencing keys, keys of inserted rows, undoing a save, the health dashboard and
    /// index suggestions on real servers (same env vars as `browses_real_servers`; creates
    /// and drops its own tables).
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL"]
    async fn runs_tools_on_real_servers() {
        for (var, db) in [("NIDORAN_TEST_PG", "postgres"), ("NIDORAN_TEST_MYSQL", "shop")] {
            let Ok(url) = std::env::var(var) else { continue };
            let c = ConnConfig { use_url: true, url, ..Default::default() };
            let (pool, version, _) = connect(&c).await.unwrap();
            let engine = if var.ends_with("PG") { Engine::Postgres } else { Engine::MySql };
            let serial = if engine == Engine::Postgres { "SERIAL" } else { "INT AUTO_INCREMENT" };
            pool.run(db, "DROP TABLE IF EXISTS nid_child").await.unwrap();
            pool.run(db, "DROP TABLE IF EXISTS nid_parent").await.unwrap();
            pool.run(db, &format!("CREATE TABLE nid_parent (id {serial} PRIMARY KEY, name VARCHAR(20), status VARCHAR(10))")).await.unwrap();
            pool.run(db, "CREATE TABLE nid_child (id INT PRIMARY KEY, parent_id INT REFERENCES nid_parent (id), \
                          FOREIGN KEY (parent_id) REFERENCES nid_parent (id))").await.unwrap();
            pool.run(db, "INSERT INTO nid_parent (name, status) VALUES ('a', 'open'), ('b', 'shut')").await.unwrap();
            pool.run(db, "INSERT INTO nid_child VALUES (1, 1), (2, 1)").await.unwrap();
            let schema = (engine == Engine::Postgres).then(|| "public".to_string());
            let parent = TableRef { database: db.into(), schema: schema.clone(), name: "nid_parent".into(), display: "nid_parent".into() };

            // Who refers to the parent table.
            let refs = pool.referencing(&parent).await.unwrap();
            assert!(!refs.is_empty() && refs.iter().all(|r| r.table.name == "nid_child" && r.columns == ["parent_id"] && r.ref_columns == ["id"]), "{var}: {refs:?}");

            // A new row's key comes back (RETURNING / last insert id); undo removes it,
            // puts a deleted row back and reverts an edit.
            let cell = |c: &str, v: &str| CellValue { column: c.into(), data_type: if c == "id" { "integer".into() } else { "character varying".into() }, value: Some(v.into()) };
            let changes = RowChanges {
                updates: vec![RowUpdate { key: vec![cell("id", "1")], set: vec![cell("name", "A")] }],
                inserts: vec![RowInsert {
                    values: vec![
                        InsertValue { column: "id".into(), data_type: "integer".into(), value: NewValue::Default },
                        InsertValue { column: "name".into(), data_type: "character varying".into(), value: NewValue::Value(Some("new".into())) },
                    ],
                    copy_of: None,
                }],
                deletes: vec![vec![cell("id", "2")]],
            };
            struct Rows(Vec<Column>, Vec<Vec<Option<String>>>);
            impl RowSink for Rows {
                fn columns(&mut self, c: &[Column]) -> Result<(), String> {
                    self.0 = c.to_vec();
                    Ok(())
                }
                fn row(&mut self, v: Vec<Option<String>>) -> Result<(), String> {
                    self.1.push(v);
                    Ok(())
                }
            }
            let mut before = Rows(Vec::new(), Vec::new());
            pool.export_rows(&parent, &[], None, None, &mut before).await.unwrap();
            let gone = before.1.iter().find(|r| r[0].as_deref() == Some("2")).unwrap().clone();
            let inserted = pool.save_rows(&parent, &changes, &["id".to_string()]).await.unwrap();
            assert_eq!(inserted, [Some(vec![Some("3".to_string())])], "{var}");
            let edits = [crate::rowedit::CellEdit { key: vec![Some("1".into())], column: "name".into(), old: Some("a".into()), new: Some("A".into()) }];
            let undo = crate::savelog::undo_statements(
                engine,
                &parent,
                crate::savelog::reverts(&edits, &[], &["id".to_string()], &before.0),
                &[(before.0.clone(), gone)],
                &inserted,
                &["id".to_string()],
            )
            .unwrap();
            pool.apply_sql(db, &undo).await.unwrap();
            let mut after = Rows(Vec::new(), Vec::new());
            pool.export_rows(&parent, &[], Some(&Sort { column: "id".into(), descending: false }), None, &mut after).await.unwrap();
            assert_eq!(after.1, before.1, "{var}: {undo:?}");

            // Health: every section answers, except pg_stat_statements, which isn't installed.
            for s in pool.health(engine, db).await {
                match (&s.result, s.title) {
                    (Err(e), "Slowest queries") if engine == Engine::Postgres => assert!(e.contains("pg_stat_statements"), "{e}"),
                    (Err(e), title) => panic!("{var}: {title}: {e}"),
                    (Ok(_), _) => {}
                }
            }
            let health = pool.health(engine, db).await;
            let largest = health[1].result.as_ref().unwrap();
            assert!(largest.rows.iter().any(|r| r[0].as_deref().is_some_and(|t| t.ends_with("nid_parent"))), "{var}: {largest:?}");

            // Index suggestion from a real plan.
            let sql = "SELECT * FROM nid_parent p WHERE p.status = 'open'";
            let session = QuerySession::default();
            let out = pool.run_session(&session, db, &crate::plan::explain_sql(engine, sql, false), &RunId::default(), 100, false).await.unwrap();
            let plan = crate::plan::parse(engine, &out).unwrap();
            let tables = pool.columns(db).await.unwrap();
            let s = crate::plan::suggest(engine, &plan, sql, db, &tables);
            assert_eq!(s.first().map(|s| s.columns.clone()), Some(vec!["status".to_string()]), "{var}: {plan:?}");
            pool.run(db, &s[0].sql).await.unwrap();

            pool.run(db, "DROP TABLE nid_child").await.unwrap();
            pool.run(db, "DROP TABLE nid_parent").await.unwrap();
            let _ = version;
            pool.close().await;
        }
    }

    /// Runs against real servers when NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL hold
    /// connection URLs to disposable databases seeded like the comments below.
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL"]
    async fn browses_real_servers() {
        let kinds = |objects: &[DbObject]| {
            let mut v: Vec<(ObjectKind, String)> = objects.iter().map(|o| (o.kind, o.name.clone())).collect();
            v.sort_by_key(|(k, n)| (ObjectKind::ALL.iter().position(|x| x == k), n.clone()));
            v
        };

        // users (1000 rows, trigger users_touch), view user_names, matview user_count,
        // function add, procedure noop, trigger fn touch, billing.invoices, database analytics
        if let Ok(url) = std::env::var("NIDORAN_TEST_PG") {
            let c = ConnConfig { use_url: true, url, ..Default::default() };
            let (pool, version, _) = connect(&c).await.unwrap();
            assert!(version.starts_with("PostgreSQL"), "{version}");
            let dbs = pool.databases().await.unwrap();
            assert!(dbs.contains(&"analytics".to_string()) && !dbs.contains(&"template0".to_string()), "{dbs:?}");
            let objects = pool.objects("postgres").await.unwrap();
            use ObjectKind::*;
            assert_eq!(
                kinds(&objects),
                [
                    (Table, "billing.invoices".into()),
                    (Table, "users".into()),
                    (View, "user_count".into()),
                    (View, "user_names".into()),
                    (Procedure, "noop".into()),
                    (Function, "add".into()),
                    (Function, "touch".into()),
                    (Trigger, "users_touch".into()),
                ]
            );
            let users = objects.iter().find(|o| o.name == "users").unwrap();
            assert!(users.detail.starts_with("1,000 rows, "), "{}", users.detail);
            assert!(pool.objects("analytics").await.unwrap().is_empty(), "other database browses separately");
            let filters = [parse_filter("id", ">=990").unwrap(), parse_filter("name", "U99").unwrap()];
            let page = pool.page(&users.table_ref("postgres"), 0, &filters, None, &[]).await.unwrap();
            assert_eq!(page.rows.len(), 10, "u990..u999, matched case-insensitively: {:?}", page.rows);
            let out = pool.run("postgres", "select id, now()::date > '2000-01-01' as recent, null as n from users order by id limit 2").await.unwrap();
            assert_eq!(out.columns, ["id", "recent", "n"]);
            assert_eq!(out.rows, vec![vec![Some("1".into()), Some("t".into()), None], vec![Some("2".into()), Some("t".into()), None]]);
            let all = pool.run("postgres", "select g from generate_series(1, 1500) g").await.unwrap();
            assert!(all.truncated && all.rows.len() == QUERY_ROW_LIMIT);
            assert!(pool.columns("postgres").await.unwrap().iter().any(|t| t.name == "users" && t.schema.as_deref() == Some("public")));
            // Typed columns take text values through a cast.
            let users_ref = users.table_ref("postgres");
            let cell = |column: &str, data_type: &str, value: &str| CellValue {
                column: column.into(),
                data_type: data_type.into(),
                value: Some(value.into()),
            };
            let edit = RowUpdate { key: vec![cell("id", "integer", "7")], set: vec![cell("name", "text", "seven")] };
            pool.update_rows(&users_ref, &[edit]).await.unwrap();
            let out = pool.run("postgres", "select name from users where id = 7").await.unwrap();
            assert_eq!(out.rows[0][0].as_deref(), Some("seven"));
            let bad = RowUpdate { key: vec![cell("id", "integer", "7")], set: vec![cell("id", "integer", "x")] };
            assert!(pool.update_rows(&users_ref, &[bad]).await.is_err());
            // Copy row 7 (key from its serial default), plus a blank row of defaults.
            let copy = RowInsert {
                values: vec![
                    InsertValue { column: "id".into(), data_type: "integer".into(), value: NewValue::Default },
                    InsertValue { column: "name".into(), data_type: "text".into(), value: NewValue::Copy },
                ],
                copy_of: Some(vec![cell("id", "integer", "7")]),
            };
            let blank = RowInsert { values: vec![], copy_of: None };
            pool.save_rows(&users_ref, &RowChanges { inserts: vec![copy, blank], ..Default::default() }, &[]).await.unwrap();
            let out = pool.run("postgres", "select name from users order by id desc limit 2").await.unwrap();
            assert_eq!(out.rows, vec![vec![None], vec![Some("seven".into())]]);
            pool.run("postgres", "delete from users where id > 1000").await.unwrap();
            // Import: typed columns through casts, into a new table, in one transaction.
            let imported = TableRef { database: "postgres".into(), schema: Some("public".into()), name: "imported".into(), display: "imported".into() };
            let plan = ImportPlan {
                table: imported.clone(),
                columns: vec![
                    Column { name: "n".into(), data_type: "bigint".into() },
                    Column { name: "ok".into(), data_type: "boolean".into() },
                    Column { name: "doc".into(), data_type: "jsonb".into() },
                ],
                create: true,
            };
            let rows = vec![vec![Some("1".into()), Some("true".into()), Some("{\"a\":1}".into())], vec![None, Some("false".into()), None]];
            assert_eq!(pool.import_rows(&plan, &rows, &mut |_| {}).await.unwrap(), 2);
            let bad = ImportPlan { create: false, ..plan.clone() };
            assert!(pool.import_rows(&bad, &[vec![Some("x".into()), None, None]], &mut |_| {}).await.is_err());
            let out = pool.run("postgres", "select count(*), sum(n), bool_or(ok) from imported").await.unwrap();
            assert_eq!(out.rows[0], [Some("2".into()), Some("1".into()), Some("t".into())]);
            pool.run("postgres", "drop table imported").await.unwrap();
            // Export streams every matching row in full.
            struct Collect(Vec<Column>, Vec<Vec<Option<String>>>);
            impl RowSink for Collect {
                fn columns(&mut self, c: &[Column]) -> Result<(), String> {
                    self.0 = c.to_vec();
                    Ok(())
                }
                fn row(&mut self, v: Vec<Option<String>>) -> Result<(), String> {
                    self.1.push(v);
                    Ok(())
                }
            }
            let mut all = Collect(Vec::new(), Vec::new());
            let n = pool.export_rows(&users_ref, &[], None, None, &mut all).await.unwrap();
            assert_eq!((n, all.1.len(), all.0.len()), (1000, 1000, 2));
            let mut some = Collect(Vec::new(), Vec::new());
            let filters = [parse_filter("id", "<=3").unwrap()];
            let desc = Sort { column: "id".into(), descending: true };
            pool.export_rows(&users_ref, &filters, Some(&desc), Some(&["name".into()]), &mut some).await.unwrap();
            assert_eq!(some.1, vec![vec![Some("u3".into())], vec![Some("u2".into())], vec![Some("u1".into())]]);
            let desc = Sort { column: "id".into(), descending: true };
            let sorted = pool.page(&users.table_ref("postgres"), 0, &[], Some(&desc), &[]).await.unwrap();
            assert_eq!(sorted.rows[0][0].as_deref(), Some("1000"));
            let page = pool.page(&users.table_ref("postgres"), 0, &[], None, &[]).await.unwrap();
            assert_eq!(page.columns[0].data_type, "integer");
            assert_eq!((page.rows.len(), page.has_more), (PAGE_SIZE, true));
            let invoices = objects.iter().find(|o| o.name == "billing.invoices").unwrap();
            assert!(pool.page(&invoices.table_ref("postgres"), 0, &[], None, &[]).await.unwrap().rows.is_empty());
            pool.close().await;
        }

        // shop: users (3 rows, trigger users_touch), view user_names, procedure noop,
        // function add2, event nightly
        if let Ok(url) = std::env::var("NIDORAN_TEST_MYSQL") {
            let c = ConnConfig { use_url: true, url, ..Default::default() };
            let (pool, version, _) = connect(&c).await.unwrap();
            assert!(version.starts_with("MySQL"), "{version}");
            let dbs = pool.databases().await.unwrap();
            assert!(dbs.contains(&"shop".to_string()) && dbs.contains(&"information_schema".to_string()), "{dbs:?}");
            let objects = pool.objects("shop").await.unwrap();
            use ObjectKind::*;
            assert_eq!(
                kinds(&objects),
                [
                    (Table, "users".into()),
                    (View, "user_names".into()),
                    (Procedure, "noop".into()),
                    (Function, "add2".into()),
                    (Trigger, "users_touch".into()),
                    (Event, "nightly".into()),
                ]
            );
            let users = objects.iter().find(|o| o.name == "users").unwrap();
            assert!(users.detail.starts_with("3 rows, ") && users.detail.ends_with("InnoDB"), "{}", users.detail);
            let trigger = objects.iter().find(|o| o.kind == Trigger).unwrap();
            assert_eq!(trigger.detail, "before insert on users");
            assert!(!pool.objects("information_schema").await.unwrap().is_empty());
            let filters = [parse_filter("name", "!=a,b").unwrap(), parse_filter("id", "<10").unwrap()];
            let page = pool.page(&users.table_ref("shop"), 0, &filters, None, &[]).await.unwrap();
            assert_eq!(page.rows.len(), 1);
            let out = pool.run("shop", "select id, 1.5 as x, x'00ff' as b from users order by id limit 1").await.unwrap();
            assert_eq!(out.rows, vec![vec![Some("1".into()), Some("1.5".into()), Some("0x00FF".into())]]);
            assert!(pool.columns("shop").await.unwrap().iter().any(|t| t.name == "users"));
            let cell = |column: &str, value: &str| CellValue {
                column: column.into(),
                data_type: String::new(),
                value: Some(value.into()),
            };
            // Same value again still matches one row (CLIENT_FOUND_ROWS).
            let edit = RowUpdate { key: vec![cell("id", "2")], set: vec![cell("name", "b")] };
            pool.update_rows(&users.table_ref("shop"), &[edit]).await.unwrap();
            let gone = RowUpdate { key: vec![cell("id", "99")], set: vec![cell("name", "x")] };
            assert!(pool.update_rows(&users.table_ref("shop"), &[gone]).await.is_err());
            let copy = RowInsert {
                values: vec![
                    InsertValue { column: "id".into(), data_type: String::new(), value: NewValue::Default },
                    InsertValue { column: "name".into(), data_type: "character varying".into(), value: NewValue::Copy },
                ],
                copy_of: Some(vec![cell("id", "1")]),
            };
            let blank = RowInsert { values: vec![], copy_of: None };
            pool.save_rows(&users.table_ref("shop"), &RowChanges { inserts: vec![copy, blank], ..Default::default() }, &[]).await.unwrap();
            let out = pool.run("shop", "select name from users order by id desc limit 2").await.unwrap();
            assert_eq!(out.rows, vec![vec![None], vec![Some("a".into())]]);
            pool.run("shop", "delete from users where id > 3").await.unwrap();
            // Import into MySQL: append works; a failing new table is dropped again.
            let users_t = users.table_ref("shop");
            let plan = ImportPlan { table: users_t.clone(), columns: vec![Column { name: "name".into(), data_type: "varchar(50)".into() }], create: false };
            assert_eq!(pool.import_rows(&plan, &[vec![Some("imp".into())]], &mut |_| {}).await.unwrap(), 1);
            pool.run("shop", "delete from users where name = 'imp'").await.unwrap();
            let fresh = TableRef { name: "fresh".into(), display: "fresh".into(), ..users_t.clone() };
            let bad = ImportPlan { table: fresh, columns: vec![Column { name: "n".into(), data_type: "INT NOT NULL".into() }], create: true };
            assert!(pool.import_rows(&bad, &[vec![None]], &mut |_| {}).await.is_err());
            let left = pool.run("shop", "select count(*) from information_schema.tables where table_schema = 'shop' and table_name = 'fresh'").await.unwrap();
            assert_eq!(left.rows[0][0].as_deref(), Some("0"));
            pool.run("shop", "create table blobs (id int primary key, b varbinary(600)); \
                              insert into blobs values (1, repeat(x'AB', 600))").await.unwrap();
            struct Rows(Vec<Vec<Option<String>>>);
            impl RowSink for Rows {
                fn columns(&mut self, _: &[Column]) -> Result<(), String> { Ok(()) }
                fn row(&mut self, v: Vec<Option<String>>) -> Result<(), String> { self.0.push(v); Ok(()) }
            }
            let blobs = TableRef { database: "shop".into(), schema: None, name: "blobs".into(), display: "blobs".into() };
            let mut rows = Rows(Vec::new());
            pool.export_rows(&blobs, &[], None, None, &mut rows).await.unwrap();
            // Full binary value, not the grid's 32-byte preview.
            assert_eq!(rows.0[0][1].as_ref().map(String::len), Some(2 + 1200));
            let desc = Sort { column: "name".into(), descending: true };
            let sorted = pool.page(&users.table_ref("shop"), 0, &[], Some(&desc), &[]).await.unwrap();
            assert_eq!(sorted.rows[0][1].as_deref(), Some("c"));
            let page = pool.page(&users.table_ref("shop"), 0, &[], None, &[]).await.unwrap();
            assert_eq!(page.columns[1].data_type, "varchar(50)");
            assert_eq!(page.rows.len(), 3);
            assert!(!page.has_more);
            pool.close().await;
        }
    }


    #[test]
    fn tunnels_and_tls_rewrite_connect_options() {
        let c = ConnConfig { host: "db.internal".into(), ..Default::default() };
        let opts = c.options().unwrap();
        assert_eq!(opts.target(), Some(("db.internal".to_string(), 5432)));
        let local = opts.via_local(40000).with_ssl(&SslConfig { enabled: true, verify: true, ..Default::default() }, true);
        let Options::Postgres(o) = local else { panic!("postgres") };
        assert_eq!((o.get_host(), o.get_port()), ("127.0.0.1", 40000));
        assert!(matches!(o.get_ssl_mode(), sqlx::postgres::PgSslMode::VerifyCa), "a tunnel can't match the host name");
        let lite = ConnConfig { engine: Engine::Sqlite, database: "/tmp/x.db".into(), ..Default::default() };
        assert_eq!(lite.options().unwrap().target(), None);
        // Older saved connections load without the new sections.
        let old: ConnConfig = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert!(!old.ssh.enabled && old.ssh.port == "22" && !old.ssl.enabled);
    }
}
