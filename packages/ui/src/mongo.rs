//! MongoDB: connecting (SSH tunnel and TLS as for SQL connections), listing databases and
//! collections, reading and changing documents and indexes, and [`relaxed`] parsing of
//! what people type in mongosh (`{status: 'paid', _id: ObjectId("…")}`). The views are
//! in `mongoview.rs`.
//!
//! Read-only connections refuse every write here, not just in the UI.

use std::time::Duration;

use mongodb::{
    bson::{doc, Bson, Document},
    options::{ClientOptions, Credential, IndexOptions, ServerAddress, Tls, TlsOptions},
    results::CollectionType,
    Client, IndexModel,
};

use crate::db::{ConnConfig, Safety};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest a find, count or aggregate may run on the server.
const QUERY_TIMEOUT: Duration = Duration::from_secs(60);
/// Most documents a find or aggregate returns at once.
pub const MAX_DOCS: i64 = 1000;

/// A MongoDB deployment. Cloning is cheap (shared pool).
#[derive(Clone)]
pub struct Mongo {
    client: Client,
    /// Database named in the connection (or its URL), listed even without listDatabases.
    default_db: Option<String>,
    pub read_only: bool,
}

/// A collection, view or time series.
#[derive(Clone, PartialEq, Debug)]
pub struct CollInfo {
    pub name: String,
    pub view: bool,
}

/// What a collection tab asks for.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Find {
    pub filter: Document,
    pub sort: Option<Document>,
    pub projection: Option<Document>,
    pub skip: u64,
    pub limit: i64,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Mongo {
    /// Stop the driver's monitors and pools; a dropped client leaves them running a while.
    pub async fn shutdown(self) {
        self.client.shutdown().await;
    }
}

/// Connect and check the server answers; returns the server version and the SSH tunnel.
pub async fn connect(c: &ConnConfig) -> Result<(Mongo, String, Option<crate::ssh::Tunnel>), String> {
    let attempt = async {
        let mut opts = if c.use_url {
            let url = c.url.trim();
            if url.is_empty() {
                return Err("Connection URL is required".to_string());
            }
            if c.ssh.enabled && url.starts_with("mongodb+srv:") {
                return Err("mongodb+srv:// can't go through an SSH tunnel: use a mongodb://host:port URL".to_string());
            }
            ClientOptions::parse(url).await.map_err(|e| format!("Invalid URL: {e}"))?
        } else {
            let mut opts = ClientOptions::builder()
                .hosts(vec![ServerAddress::Tcp { host: c.host.trim().to_string(), port: Some(c.port()?) }])
                .build();
            if !c.user.trim().is_empty() {
                opts.credential = Some(
                    Credential::builder()
                        .username(c.user.trim().to_string())
                        .password(c.password.clone())
                        // The database field names where the user is defined (authSource).
                        .source(c.database().map(String::from))
                        .build(),
                );
            }
            opts.default_database = c.database().map(String::from);
            opts
        };
        let tunnel = if c.ssh.enabled {
            let (host, port) = match opts.hosts.first() {
                Some(ServerAddress::Tcp { host, port }) => (host.clone(), port.unwrap_or(27017)),
                _ => return Err("No host to tunnel to".to_string()),
            };
            let t = crate::ssh::open(&c.ssh, &host, port).await?;
            // One member through the tunnel, used directly: the others' addresses (from
            // the replica set config) aren't reachable from here.
            opts.hosts = vec![ServerAddress::Tcp { host: "127.0.0.1".into(), port: Some(t.port) }];
            opts.direct_connection = Some(true);
            Some(t)
        } else {
            None
        };
        if c.ssl.enabled || matches!(opts.tls, Some(Tls::Enabled(_))) {
            let file = |p: &str| Some(p.trim()).filter(|p| !p.is_empty()).map(std::path::PathBuf::from);
            let mut tls = match opts.tls.take() {
                Some(Tls::Enabled(t)) => t,
                _ => TlsOptions::default(),
            };
            if c.ssl.enabled {
                tls.ca_file_path = file(&c.ssl.ca_cert).or(tls.ca_file_path);
                // The driver wants certificate and key in one PEM file.
                tls.cert_key_file_path = match (file(&c.ssl.client_cert), file(&c.ssl.client_key)) {
                    (Some(cert), Some(key)) if cert != key => Some(combined_pem(&cert, &key)?),
                    (Some(cert), _) => Some(cert),
                    _ => tls.cert_key_file_path,
                };
                tls.allow_invalid_certificates = Some(!c.ssl.verify);
            }
            // Through a tunnel the name never matches 127.0.0.1; this driver (rustls) can only
            // skip all checks, so "verify" must be off there.
            if tunnel.is_some() && c.ssl.verify {
                return Err("With an SSH tunnel, turn off \"Verify server certificate\" for MongoDB".to_string());
            }
            opts.tls = Some(Tls::Enabled(tls));
        }
        opts.app_name = Some("Nidoran".into());
        opts.connect_timeout = Some(CONNECT_TIMEOUT);
        opts.server_selection_timeout = Some(CONNECT_TIMEOUT);
        let default_db = opts.default_database.clone();
        let client = Client::with_options(opts).map_err(err)?;
        let info = client.database("admin").run_command(doc! { "buildInfo": 1 }).await.map_err(err)?;
        let version = info.get_str("version").unwrap_or_default().to_string();
        Ok((Mongo { client, default_db, read_only: c.safety == Safety::ReadOnly }, version, tunnel))
    };
    tokio::time::timeout(CONNECT_TIMEOUT + Duration::from_secs(2), attempt)
        .await
        .map_err(|_| format!("Timed out after {}s", CONNECT_TIMEOUT.as_secs()))?
}

/// Certificate and key concatenated into a temp file, for the driver's single-file option.
fn combined_pem(cert: &std::path::Path, key: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let read = |p: &std::path::Path| std::fs::read(p).map_err(|e| format!("Couldn't read {}: {e}", p.display()));
    let mut pem = read(cert)?;
    pem.push(b'\n');
    pem.extend(read(key)?);
    // One file per certificate and key pair (the driver re-reads it for new pooled
    // connections, so connections with different certificates mustn't share one), created
    // readable by the owner only since it holds the private key.
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (cert, key).hash(&mut h);
    let path = std::env::temp_dir().join(format!("nidoran-mongo-{}-{:016x}.pem", std::process::id(), h.finish()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&path).map_err(err)?;
    std::io::Write::write_all(&mut file, &pem).map_err(err)?;
    Ok(path)
}

async fn collect(mut cursor: mongodb::Cursor<Document>, max: usize) -> Result<Vec<Document>, String> {
    let mut docs = Vec::new();
    while docs.len() < max && cursor.advance().await.map_err(err)? {
        docs.push(cursor.deserialize_current().map_err(err)?);
    }
    Ok(docs)
}

impl Mongo {
    fn writable(&self) -> Result<(), String> {
        if self.read_only {
            Err("Read-only connection: this would change data".into())
        } else {
            Ok(())
        }
    }

    fn coll(&self, db: &str, coll: &str) -> mongodb::Collection<Document> {
        self.client.database(db).collection(coll)
    }

    /// Database names. Users without listDatabases see only what they may read, or just
    /// the connection's own database.
    pub async fn databases(&self) -> Result<Vec<String>, String> {
        match self.client.list_database_names().authorized_databases(true).await {
            Ok(mut names) => {
                if let Some(d) = &self.default_db {
                    if !names.contains(d) {
                        names.push(d.clone());
                    }
                }
                names.sort();
                Ok(names)
            }
            Err(e) => self.default_db.clone().map(|d| vec![d]).ok_or_else(|| err(e)),
        }
    }

    pub async fn collections(&self, db: &str) -> Result<Vec<CollInfo>, String> {
        let mut cursor = self.client.database(db).list_collections().authorized_collections(true).await.map_err(err)?;
        let mut out = Vec::new();
        while cursor.advance().await.map_err(err)? {
            let spec = cursor.deserialize_current().map_err(err)?;
            out.push(CollInfo { name: spec.name, view: spec.collection_type == CollectionType::View });
        }
        out.sort_by(|a, b| a.view.cmp(&b.view).then_with(|| a.name.cmp(&b.name)));
        Ok(out)
    }

    /// Documents matching `filter`: a quick estimate without one.
    pub async fn count(&self, db: &str, coll: &str, filter: &Document) -> Result<u64, String> {
        let c = self.coll(db, coll);
        if filter.is_empty() {
            c.estimated_document_count().max_time(QUERY_TIMEOUT).await.map_err(err)
        } else {
            c.count_documents(filter.clone()).max_time(QUERY_TIMEOUT).await.map_err(err)
        }
    }

    pub async fn find(&self, db: &str, coll: &str, f: &Find) -> Result<Vec<Document>, String> {
        let limit = f.limit.clamp(1, MAX_DOCS);
        let c = self.coll(db, coll);
        let mut q = c.find(f.filter.clone()).skip(f.skip).limit(limit).max_time(QUERY_TIMEOUT);
        if let Some(s) = f.sort.clone().filter(|s| !s.is_empty()) {
            q = q.sort(s);
        }
        if let Some(p) = f.projection.clone().filter(|p| !p.is_empty()) {
            q = q.projection(p);
        }
        collect(q.await.map_err(err)?, limit as usize).await
    }

    /// Run a pipeline; read-only connections can't use `$out`/`$merge`. At most
    /// [`MAX_DOCS`] results come back.
    pub async fn aggregate(&self, db: &str, coll: &str, pipeline: Vec<Document>) -> Result<Vec<Document>, String> {
        if pipeline.iter().any(|s| s.contains_key("$out") || s.contains_key("$merge")) {
            self.writable()?;
        }
        let cursor = self.coll(db, coll).aggregate(pipeline).max_time(QUERY_TIMEOUT).await.map_err(err)?;
        collect(cursor, MAX_DOCS as usize).await
    }

    /// A database command; read-only connections may only run commands that read.
    pub async fn command(&self, db: &str, cmd: Document) -> Result<Document, String> {
        let name = cmd.keys().next().cloned().unwrap_or_default();
        if !read_command(&name, &cmd) {
            self.writable()?;
        }
        self.client.database(db).run_command(cmd).await.map_err(err)
    }

    pub async fn insert(&self, db: &str, coll: &str, doc: Document) -> Result<Bson, String> {
        self.writable()?;
        Ok(self.coll(db, coll).insert_one(doc).await.map_err(err)?.inserted_id)
    }

    /// Replace the document with `_id` by `doc` (which keeps that `_id`).
    pub async fn replace(&self, db: &str, coll: &str, id: Bson, mut doc: Document) -> Result<(), String> {
        self.writable()?;
        doc.insert("_id", id.clone());
        let r = self.coll(db, coll).replace_one(doc! { "_id": id }, doc).await.map_err(err)?;
        if r.matched_count == 0 {
            return Err("The document is gone (deleted by someone else?). Nothing was saved.".into());
        }
        Ok(())
    }

    pub async fn delete(&self, db: &str, coll: &str, ids: Vec<Bson>) -> Result<u64, String> {
        self.writable()?;
        let r = self.coll(db, coll).delete_many(doc! { "_id": { "$in": ids } }).await.map_err(err)?;
        Ok(r.deleted_count)
    }

    pub async fn indexes(&self, db: &str, coll: &str) -> Result<Vec<Document>, String> {
        let cursor = self.coll(db, coll).list_indexes().await.map_err(err)?;
        // IndexModel → the shell's shape: { name, key, unique, … }.
        let mut out = Vec::new();
        let mut cursor = cursor;
        while cursor.advance().await.map_err(err)? {
            let m: IndexModel = cursor.deserialize_current().map_err(err)?;
            let mut d = doc! { "key": m.keys };
            if let Some(o) = m.options {
                if let Some(n) = o.name {
                    d.insert("name", n);
                }
                if o.unique == Some(true) {
                    d.insert("unique", true);
                }
                if let Some(s) = o.expire_after {
                    d.insert("expireAfterSeconds", s.as_secs() as i64);
                }
                if o.sparse == Some(true) {
                    d.insert("sparse", true);
                }
            }
            out.push(d);
        }
        Ok(out)
    }

    pub async fn create_index(&self, db: &str, coll: &str, keys: Document, unique: bool, name: Option<String>) -> Result<String, String> {
        self.writable()?;
        let options = IndexOptions::builder().unique(unique.then_some(true)).name(name).build();
        let model = IndexModel::builder().keys(keys).options(options).build();
        Ok(self.coll(db, coll).create_index(model).await.map_err(err)?.index_name)
    }

    pub async fn drop_index(&self, db: &str, coll: &str, name: &str) -> Result<(), String> {
        self.writable()?;
        self.coll(db, coll).drop_index(name).await.map_err(err)
    }

    pub async fn create_collection(&self, db: &str, name: &str) -> Result<(), String> {
        self.writable()?;
        self.client.database(db).create_collection(name).await.map_err(err)
    }

    pub async fn drop_collection(&self, db: &str, name: &str) -> Result<(), String> {
        self.writable()?;
        self.coll(db, name).drop().await.map_err(err)
    }
}

/// Whether a database command only reads (allowed on read-only connections).
fn read_command(name: &str, cmd: &Document) -> bool {
    const READS: &[&str] = &[
        "find", "count", "distinct", "listCollections", "listIndexes", "listDatabases", "collStats", "dbStats",
        "dataSize", "serverStatus", "buildInfo", "hello", "isMaster", "ismaster", "ping", "explain", "currentOp",
        "connectionStatus", "hostInfo", "getParameter", "usersInfo", "rolesInfo", "top", "getLog", "getCmdLineOpts",
        "replSetGetStatus", "replSetGetConfig", "listCommands", "whatsmyuri", "getMore", "killCursors",
    ];
    match name {
        "aggregate" => !cmd
            .get_array("pipeline")
            .map(|p| p.iter().any(|s| s.as_document().is_some_and(|d| d.contains_key("$out") || d.contains_key("$merge"))))
            .unwrap_or(false),
        // `repair: true` changes data.
        "validate" => !cmd.get_bool("repair").unwrap_or(false),
        _ => READS.contains(&name),
    }
}

/// A value for a grid cell: strings bare, ids and dates the way mongosh shows them,
/// documents and arrays as compact relaxed Extended JSON.
pub fn cell(v: &Bson) -> Option<String> {
    Some(match v {
        Bson::Null | Bson::Undefined => return None,
        Bson::String(s) => s.clone(),
        Bson::ObjectId(id) => format!("ObjectId(\"{id}\")"),
        Bson::DateTime(d) => d.try_to_rfc3339_string().unwrap_or_else(|_| d.to_string()),
        Bson::Int32(i) => i.to_string(),
        Bson::Int64(i) => i.to_string(),
        Bson::Double(d) => d.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Decimal128(d) => d.to_string(),
        other => other.clone().into_relaxed_extjson().to_string(),
    })
}

/// Documents as grid rows: every top-level field any of them has, `_id` first, in the
/// order first seen.
pub fn rows(docs: &[Document]) -> (Vec<String>, Vec<Vec<Option<String>>>) {
    let mut columns: Vec<String> = Vec::new();
    for d in docs {
        for k in d.keys() {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
    }
    if let Some(i) = columns.iter().position(|c| c == "_id") {
        let id = columns.remove(i);
        columns.insert(0, id);
    }
    let rows = docs.iter().map(|d| columns.iter().map(|c| d.get(c).and_then(cell)).collect()).collect();
    (columns, rows)
}

/// A document as pretty relaxed Extended JSON, for viewing and editing.
pub fn pretty(d: &Document) -> String {
    serde_json::to_string_pretty(&Bson::Document(d.clone()).into_relaxed_extjson()).unwrap_or_default()
}

/// `edited` (parsed from [`pretty`] text) with the number types of `original` put back
/// where the value still fits: relaxed JSON writes an Int64 as a plain number, which
/// would come back as an Int32, and a whole Double such as `5.0` could come back as an
/// integer if retyped.
pub fn keep_types(original: &Document, edited: Document) -> Document {
    edited.into_iter().map(|(k, v)| {
        let v = match original.get(&k) {
            Some(o) => keep_type(o, v),
            None => v,
        };
        (k, v)
    }).collect()
}

fn keep_type(original: &Bson, edited: Bson) -> Bson {
    match (original, edited) {
        (Bson::Int64(_), Bson::Int32(n)) => Bson::Int64(n.into()),
        (Bson::Double(_), Bson::Int32(n)) => Bson::Double(n.into()),
        (Bson::Double(_), Bson::Int64(n)) if n.unsigned_abs() < (1 << 53) => Bson::Double(n as f64),
        (Bson::Document(o), Bson::Document(e)) => Bson::Document(keep_types(o, e)),
        (Bson::Array(o), Bson::Array(e)) => {
            Bson::Array(e.into_iter().enumerate().map(|(i, v)| match o.get(i) {
                Some(ov) => keep_type(ov, v),
                None => v,
            }).collect())
        }
        (_, e) => e,
    }
}

/// Mongosh-style input to BSON. See [`relaxed::to_json`].
pub mod relaxed {
    use super::*;

    /// A filter, sort or projection: `{}` when blank.
    pub fn document(text: &str) -> Result<Document, String> {
        if text.trim().is_empty() {
            return Ok(Document::new());
        }
        match value(text)? {
            Bson::Document(d) => Ok(d),
            _ => Err("Expected a document: { … }".into()),
        }
    }

    /// An aggregation pipeline: `[{ … }, …]` (a single stage may skip the brackets).
    pub fn pipeline(text: &str) -> Result<Vec<Document>, String> {
        match value(text)? {
            Bson::Array(stages) => stages
                .into_iter()
                .map(|s| match s {
                    Bson::Document(d) => Ok(d),
                    _ => Err("Each pipeline stage must be a document".to_string()),
                })
                .collect(),
            Bson::Document(d) => Ok(vec![d]),
            _ => Err("Expected a pipeline: [ { … }, … ]".into()),
        }
    }

    pub fn value(text: &str) -> Result<Bson, String> {
        let json = to_json(text)?;
        let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| format!("Invalid: {e}"))?;
        Bson::try_from(v).map_err(|e| format!("Invalid: {e}"))
    }

    /// Rewrite what mongosh accepts into strict Extended JSON: unquoted keys, single
    /// quotes, trailing commas, `//` comments, `/regex/flags`, `ObjectId("…")`,
    /// `ISODate("…")`/`new Date("…")`, `NumberLong`/`NumberInt`/`NumberDecimal`, `UUID("…")`.
    pub fn to_json(text: &str) -> Result<String, String> {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        // Whether a value (not a key or operator) may start here, for telling a regex from
        // a division sign.
        let value_next = |out: &str| matches!(out.trim_end().chars().last(), None | Some(':' | '[' | ',' | '('));
        while i < chars.len() {
            let c = chars[i];
            match c {
                '"' | '\'' => {
                    let (s, end) = string(&chars, i)?;
                    out.push_str(&serde_json::to_string(&s).unwrap());
                    i = end;
                }
                '/' if chars.get(i + 1) == Some(&'/') => {
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if value_next(&out) => {
                    let mut j = i + 1;
                    let mut pattern = String::new();
                    let mut class = false;
                    while j < chars.len() && (chars[j] != '/' || class) {
                        if chars[j] == '\\' && j + 1 < chars.len() {
                            pattern.push('\\');
                            j += 1;
                        } else if chars[j] == '[' {
                            class = true;
                        } else if chars[j] == ']' {
                            class = false;
                        }
                        pattern.push(chars[j]);
                        j += 1;
                    }
                    if j >= chars.len() {
                        return Err("Unclosed /regex/".into());
                    }
                    j += 1;
                    let mut flags = String::new();
                    while j < chars.len() && chars[j].is_ascii_alphabetic() {
                        flags.push(chars[j]);
                        j += 1;
                    }
                    let mut sorted: Vec<char> = flags.chars().collect();
                    sorted.sort_unstable();
                    let options: String = sorted.into_iter().collect();
                    out.push_str(&format!(
                        "{{\"$regularExpression\":{{\"pattern\":{},\"options\":{}}}}}",
                        serde_json::to_string(&pattern).unwrap(),
                        serde_json::to_string(&options).unwrap()
                    ));
                    i = j;
                }
                ',' => {
                    // Drop a trailing comma before } or ].
                    let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
                    if !matches!(next, Some('}' | ']') | None) {
                        out.push(',');
                    }
                    i += 1;
                }
                // A number, copied whole so an exponent (`1e-5`, as serde_json prints small
                // and large doubles) isn't read as a name.
                c if c.is_ascii_digit() || (c == '-' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit() || *n == '.')) => {
                    let start = i;
                    i += 1;
                    while i < chars.len()
                        && (chars[i].is_ascii_digit()
                            || matches!(chars[i], '.' | 'e' | 'E')
                            || (matches!(chars[i], '+' | '-') && matches!(chars[i - 1], 'e' | 'E')))
                    {
                        i += 1;
                    }
                    out.extend(&chars[start..i]);
                }
                c if c.is_alphabetic() || c == '_' || c == '$' => {
                    let start = i;
                    while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '$' | '.')) {
                        i += 1;
                    }
                    let word: String = chars[start..i].iter().collect();
                    let mut j = i;
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if word == "new" {
                        continue;
                    }
                    if chars.get(j) == Some(&'(') {
                        let (arg, end) = call_arg(&chars, j)?;
                        out.push_str(&helper(&word, arg)?);
                        i = end;
                    } else if chars.get(j) == Some(&':') {
                        out.push_str(&serde_json::to_string(&word).unwrap());
                    } else {
                        match word.as_str() {
                            "true" | "false" | "null" => out.push_str(&word),
                            "undefined" => out.push_str("null"),
                            "Infinity" => out.push_str("{\"$numberDouble\":\"Infinity\"}"),
                            "NaN" => out.push_str("{\"$numberDouble\":\"NaN\"}"),
                            _ => return Err(format!("Unknown name \"{word}\"")),
                        }
                    }
                }
                c => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        Ok(out)
    }

    /// The quoted string starting at `chars[i]` (either quote), unescaped, and where it ends.
    fn string(chars: &[char], i: usize) -> Result<(String, usize), String> {
        let quote = chars[i];
        let mut s = String::new();
        let mut j = i + 1;
        while j < chars.len() {
            match chars[j] {
                c if c == quote => return Ok((s, j + 1)),
                '\\' if j + 1 < chars.len() => {
                    j += 1;
                    match chars[j] {
                        'n' => s.push('\n'),
                        't' => s.push('\t'),
                        'r' => s.push('\r'),
                        'b' => s.push('\u{8}'),
                        'f' => s.push('\u{c}'),
                        'u' => {
                            let unit = |at: usize| -> Option<u32> {
                                let hex: String = chars.get(at..at + 4)?.iter().collect();
                                u32::from_str_radix(&hex, 16).ok()
                            };
                            let code = unit(j + 1).ok_or_else(|| "Bad \\u escape".to_string())?;
                            j += 4;
                            // A surrogate pair (how JSON writes characters past U+FFFF, e.g. emoji).
                            let low = (0xD800..0xDC00).contains(&code) && chars.get(j + 1) == Some(&'\\') && chars.get(j + 2) == Some(&'u');
                            match (low, unit(j + 3)) {
                                (true, Some(lo)) if (0xDC00..0xE000).contains(&lo) => {
                                    s.push(char::from_u32(0x10000 + ((code - 0xD800) << 10) + (lo - 0xDC00)).unwrap_or('\u{fffd}'));
                                    j += 6;
                                }
                                _ => s.push(char::from_u32(code).unwrap_or('\u{fffd}')),
                            }
                        }
                        other => s.push(other),
                    }
                }
                c => s.push(c),
            }
            j += 1;
        }
        Err("Unclosed string".into())
    }

    /// The single argument of `Name(…)` starting at the `(` at `chars[i]`: a string,
    /// a bare number, or nothing; and where the call ends.
    fn call_arg(chars: &[char], i: usize) -> Result<(Option<String>, usize), String> {
        let mut j = i + 1;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        let arg = match chars.get(j) {
            Some('"' | '\'') => {
                let (s, end) = string(chars, j)?;
                j = end;
                Some(s)
            }
            Some(')') => None,
            _ => {
                let start = j;
                while j < chars.len() && chars[j] != ')' {
                    j += 1;
                }
                Some(chars[start..j].iter().collect::<String>().trim().to_string())
            }
        };
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if chars.get(j) != Some(&')') {
            return Err("Expected ) after the argument".into());
        }
        Ok((arg, j + 1))
    }

    fn helper(name: &str, arg: Option<String>) -> Result<String, String> {
        let q = |s: &str| serde_json::to_string(s).unwrap();
        let need = |a: Option<String>| a.ok_or(format!("{name}() needs an argument"));
        Ok(match name {
            "ObjectId" => match arg {
                Some(a) => format!("{{\"$oid\":{}}}", q(&a)),
                None => format!("{{\"$oid\":{}}}", q(&mongodb::bson::oid::ObjectId::new().to_hex())),
            },
            "ISODate" | "Date" => match arg {
                // Milliseconds since the epoch.
                Some(a) if a.parse::<i64>().is_ok() => format!("{{\"$date\":{{\"$numberLong\":{}}}}}", q(&a)),
                Some(a) => {
                    // Mongosh takes dates without a zone or time; Extended JSON doesn't.
                    let zoned = a.ends_with('Z') || a.get(10..).is_some_and(|t| t.contains(['+', '-']));
                    let full = match a.len() {
                        10 => format!("{a}T00:00:00Z"),
                        n if n > 10 && !zoned => format!("{a}Z"),
                        _ => a,
                    };
                    format!("{{\"$date\":{}}}", q(&full))
                }
                None => format!("{{\"$date\":{}}}", q(&mongodb::bson::DateTime::now().try_to_rfc3339_string().map_err(|e| e.to_string())?)),
            },
            "NumberLong" => format!("{{\"$numberLong\":{}}}", q(&need(arg)?)),
            "NumberInt" => format!("{{\"$numberInt\":{}}}", q(&need(arg)?)),
            "NumberDecimal" => format!("{{\"$numberDecimal\":{}}}", q(&need(arg)?)),
            "UUID" => format!("{{\"$uuid\":{}}}", q(&need(arg)?)),
            other => return Err(format!("Unknown function {other}()")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Documents, counts, paging, replace, delete, indexes, aggregate, commands and
    /// read-only refusal against `NIDORAN_TEST_MONGO` (e.g. `mongodb://127.0.0.1:57017`).
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_MONGO"]
    async fn works_on_a_real_server() {
        let Ok(url) = std::env::var("NIDORAN_TEST_MONGO") else { return };
        let c = ConnConfig { engine: crate::db::Engine::Mongo, use_url: true, url, ..Default::default() };
        let (m, version, _) = connect(&c).await.unwrap();
        assert!(!version.is_empty());
        let (db, coll) = ("nidoran_test", "orders");
        let _ = m.drop_collection(db, coll).await;
        m.create_collection(db, coll).await.unwrap();
        for i in 0..30 {
            m.insert(db, coll, doc! { "n": i, "status": if i % 3 == 0 { "paid" } else { "open" }, "tags": ["a"] }).await.unwrap();
        }
        assert!(m.databases().await.unwrap().contains(&db.to_string()));
        assert_eq!(m.collections(db).await.unwrap(), [CollInfo { name: coll.into(), view: false }]);
        let paid = relaxed::document("{status: 'paid'}").unwrap();
        assert_eq!(m.count(db, coll, &paid).await.unwrap(), 10);
        assert_eq!(m.count(db, coll, &Document::new()).await.unwrap(), 30);
        let page = m
            .find(db, coll, &Find { filter: paid.clone(), sort: Some(doc! { "n": -1 }), projection: Some(doc! { "n": 1 }), skip: 2, limit: 3 })
            .await
            .unwrap();
        assert_eq!(page.iter().map(|d| d.get_i32("n").unwrap()).collect::<Vec<_>>(), [21, 18, 15]);
        assert!(!page[0].contains_key("status"), "projection applied");

        let id = page[0].get("_id").unwrap().clone();
        m.replace(db, coll, id.clone(), doc! { "n": 21, "status": "refunded" }).await.unwrap();
        let again = m.find(db, coll, &Find { filter: doc! { "_id": id.clone() }, limit: 1, ..Default::default() }).await.unwrap();
        assert_eq!(again[0].get_str("status").unwrap(), "refunded");
        assert_eq!(m.delete(db, coll, vec![id.clone()]).await.unwrap(), 1);
        assert!(m.replace(db, coll, id, doc! {}).await.is_err(), "gone");

        let name = m.create_index(db, coll, doc! { "status": 1, "n": -1 }, false, None).await.unwrap();
        assert!(m.indexes(db, coll).await.unwrap().iter().any(|i| i.get_str("name") == Ok(name.as_str())));
        m.drop_index(db, coll, &name).await.unwrap();

        let groups = m.aggregate(db, coll, relaxed::pipeline("[{$group: {_id: '$status', n: {$sum: 1}}}, {$sort: {_id: 1}}]").unwrap()).await.unwrap();
        assert_eq!(groups.iter().map(|g| g.get_str("_id").unwrap()).collect::<Vec<_>>(), ["open", "paid"]);
        let stats = m.command(db, doc! { "count": coll }).await.unwrap();
        assert_eq!(stats.get_i32("n").unwrap(), 29);

        let ro = Mongo { read_only: true, ..m.clone() };
        assert!(ro.insert(db, coll, doc! {}).await.is_err());
        assert!(ro.command(db, doc! { "drop": coll }).await.is_err());
        assert!(ro.aggregate(db, coll, vec![doc! { "$out": "x" }]).await.is_err());
        assert!(ro.find(db, coll, &Find { limit: 1, ..Default::default() }).await.is_ok());
        m.drop_collection(db, coll).await.unwrap();
    }

    #[test]
    fn edited_documents_round_trip() {
        let original = doc! { "n": 5i64, "small": 1e-5, "big": 1e20, "whole": 5.0, "s": "a\u{8}b\u{c}😀", "list": [7i64] };
        let text = pretty(&original);
        let back = keep_types(&original, relaxed::document(&text).unwrap());
        assert_eq!(back, original);
        assert_eq!(relaxed::document("{a: -2.5e-3, b: -4}").unwrap(), doc! { "a": -2.5e-3, "b": -4 });
    }

    #[test]
    fn parses_what_mongosh_accepts() {
        let d = relaxed::document(r#"{ status: 'paid', total: { $gt: 10, }, _id: ObjectId("64b7f0c2a1b2c3d4e5f60718"), // note
            at: ISODate("2026-01-02"), n: NumberLong(5), name: /^ada/i, tags: ['a', "b",], none: null }"#)
        .unwrap();
        assert_eq!(d.get_str("status").unwrap(), "paid");
        assert_eq!(d.get_document("total").unwrap().get_i32("$gt").unwrap(), 10);
        assert_eq!(d.get_object_id("_id").unwrap().to_hex(), "64b7f0c2a1b2c3d4e5f60718");
        assert_eq!(d.get_datetime("at").unwrap().try_to_rfc3339_string().unwrap(), "2026-01-02T00:00:00Z");
        assert_eq!(d.get_i64("n").unwrap(), 5);
        match d.get("name").unwrap() {
            Bson::RegularExpression(r) => assert_eq!((r.pattern.as_str(), r.options.as_str()), ("^ada", "i")),
            other => panic!("{other:?}"),
        }
        assert_eq!(d.get_array("tags").unwrap().len(), 2);
        assert!(relaxed::document("  ").unwrap().is_empty());
        // Short or odd dates must not panic (the library decides whether they're valid).
        let _ = relaxed::document("{at: ISODate('2026')}");
        let _ = relaxed::document("{at: ISODate('é')}");
        assert_eq!(relaxed::document("{at: ISODate('2026-01-02T03:04:05')}").unwrap().get_datetime("at").unwrap().timestamp_millis() % 1000, 0);
        assert!(relaxed::document("{a: nope}").is_err());
        assert!(relaxed::document("[1]").is_err());
        // Division-looking slashes inside strings are left alone.
        assert_eq!(relaxed::document(r#"{path: "/a/b"}"#).unwrap().get_str("path").unwrap(), "/a/b");
        let p = relaxed::pipeline("[{$match: {a: 1}}, {$group: {_id: '$b', n: {$sum: 1}}}]").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(relaxed::pipeline("{$limit: 3}").unwrap().len(), 1);
    }

    #[test]
    fn flattens_documents_into_rows() {
        let docs = [
            doc! { "name": "a", "_id": 1, "tags": ["x"] },
            doc! { "_id": 2, "extra": { "k": true }, "name": Bson::Null },
        ];
        let (columns, rows) = rows(&docs);
        assert_eq!(columns, ["_id", "name", "tags", "extra"]);
        assert_eq!(rows[0], [Some("1".into()), Some("a".into()), Some("[\"x\"]".into()), None]);
        assert_eq!(rows[1], [Some("2".into()), None, None, Some("{\"k\":true}".into())]);
        let oid = mongodb::bson::oid::ObjectId::parse_str("64b7f0c2a1b2c3d4e5f60718").unwrap();
        assert_eq!(cell(&Bson::ObjectId(oid)).unwrap(), "ObjectId(\"64b7f0c2a1b2c3d4e5f60718\")");
    }

    #[test]
    fn read_only_commands() {
        assert!(read_command("find", &doc! {}) && read_command("listCollections", &doc! {}));
        assert!(!read_command("insert", &doc! {}) && !read_command("dropDatabase", &doc! {}));
        assert!(read_command("aggregate", &doc! { "pipeline": [{ "$match": {} }] }));
        assert!(!read_command("aggregate", &doc! { "pipeline": [{ "$out": "x" }] }));
    }
}
