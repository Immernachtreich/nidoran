//! Redis: connecting (SSH tunnel and TLS as for SQL connections), browsing keys, reading
//! and writing each type, and the console's command parsing and output. The views are in
//! `redisview.rs`. Named so it doesn't shadow the `redis` crate.
//!
//! Every command goes through [`Redis::cmd`], which refuses writes on read-only
//! connections ([`is_write`]).

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use redis::{
    aio::{ConnectionManager, ConnectionManagerConfig},
    ConnectionAddr, ConnectionInfo, IntoConnectionInfo, RedisConnectionInfo, Value,
};

use crate::db::{ConnConfig, Safety};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Keys asked for per SCAN round, and entries per page of a hash, list, set, zset or stream.
pub const PAGE: usize = 200;

/// A Redis server. Cloning is cheap; each logical database gets its own multiplexed,
/// self-reconnecting connection, opened on first use.
#[derive(Clone)]
pub struct Redis {
    info: ConnectionInfo,
    tls: Option<redis::TlsCertificates>,
    conns: Arc<Mutex<HashMap<i64, ConnectionManager>>>,
    pub read_only: bool,
}

/// One key as listed by [`Redis::scan`].
#[derive(Clone, PartialEq, Debug)]
pub struct KeyInfo {
    pub name: String,
    /// `string`, `hash`, `list`, `set`, `zset`, `stream`, or a module type.
    pub kind: String,
    /// Milliseconds left, or -1 without expiry (-2: gone meanwhile).
    pub ttl_ms: i64,
    /// The name isn't valid UTF-8, so `name` is an approximation (with U+FFFD) that commands
    /// can't address: the key is listed but can't be opened.
    pub binary: bool,
}

/// A page of a key's entries, as a grid: columns depend on the type.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Page {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Entries in the whole key (string: bytes).
    pub total: u64,
    /// Where the next page starts (SCAN cursor, offset or stream id), if there is one.
    pub next: Option<String>,
    /// A string shown only in part or not as its exact bytes (over a megabyte, or not
    /// UTF-8), so it mustn't be edited and saved back.
    pub partial: bool,
}

/// Database of a `redis://host:port/3` URL: "3"; "0" if none.
pub fn url_db(url: &str) -> &str {
    let rest = url.trim().split_once("://").map_or("", |(_, r)| r);
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    let db = path.split(['?', '#']).next().unwrap_or("");
    if !db.is_empty() && db.bytes().all(|b| b.is_ascii_digit()) {
        db
    } else {
        "0"
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Read a PEM file named in the SSL tab; None if blank.
fn pem(path: &str) -> Result<Option<Vec<u8>>, String> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(None);
    }
    std::fs::read(path).map(Some).map_err(|e| format!("Couldn't read {path}: {e}"))
}

/// Connect and check the server answers; returns the server version and the SSH tunnel.
pub async fn connect(c: &ConnConfig) -> Result<(Redis, String, Option<crate::ssh::Tunnel>), String> {
    let attempt = async {
        let base: ConnectionInfo = if c.use_url {
            let url = c.url.trim();
            if url.is_empty() {
                return Err("Connection URL is required".to_string());
            }
            url.into_connection_info().map_err(|e| format!("Invalid URL: {e}"))?
        } else {
            let db: i64 = c.database().unwrap_or("0").parse().map_err(|_| "Database must be a number (0, 1, …)".to_string())?;
            let mut settings = RedisConnectionInfo::default().set_db(db);
            if !c.user.trim().is_empty() {
                settings = settings.set_username(c.user.trim());
            }
            if !c.password.is_empty() {
                settings = settings.set_password(&c.password);
            }
            ConnectionAddr::Tcp(c.host.trim().to_string(), c.port()?)
                .into_connection_info()
                .map_err(err)?
                .set_redis_settings(settings)
        };
        let (host, port, url_tls) = match base.addr() {
            ConnectionAddr::Tcp(h, p) => (h.clone(), *p, false),
            ConnectionAddr::TcpTls { host, port, .. } => (host.clone(), *port, true),
            _ => return Err("Only TCP connections are supported".to_string()),
        };
        let tls = url_tls || c.ssl.enabled;
        let tunneled = c.ssh.enabled;
        let (tunnel, target) = if tunneled {
            let t = crate::ssh::open(&c.ssh, &host, port).await?;
            let port = t.port;
            (Some(t), ("127.0.0.1".to_string(), port))
        } else if tls {
            // TLS checks the name, so connect by name.
            (None, (host.clone(), port))
        } else {
            // Race the host's addresses (see net.rs) and connect to the winner.
            let addr = crate::net::fastest_addr(&host, port).await.map_err(err)?;
            (None, (addr.ip().to_string(), port))
        };
        let addr = if tls {
            // Through a tunnel the name never matches 127.0.0.1, so only the chain is checked
            // there (as for SQL); "verify" off skips the checks altogether.
            ConnectionAddr::TcpTls { host: target.0, port: target.1, insecure: !c.ssl.verify || tunneled, tls_params: None }
        } else {
            ConnectionAddr::Tcp(target.0, target.1)
        };
        let info = base.set_addr(addr);
        let certs = if tls {
            let client = match (pem(&c.ssl.client_cert)?, pem(&c.ssl.client_key)?) {
                (Some(client_cert), Some(client_key)) => Some(redis::ClientTlsConfig { client_cert, client_key }),
                _ => None,
            };
            let root_cert = pem(&c.ssl.ca_cert)?;
            (client.is_some() || root_cert.is_some()).then_some(redis::TlsCertificates { client_tls: client, root_cert })
        } else {
            None
        };
        let redis = Redis { info, tls: certs, conns: Arc::default(), read_only: c.safety == Safety::ReadOnly };
        let db = redis.info.redis_settings().db();
        let info = redis.cmd(db, &["INFO".into(), "server".into()]).await?;
        let version = text(&info)
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:").or_else(|| l.strip_prefix("valkey_version:")))
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        Ok((redis, version, tunnel))
    };
    tokio::time::timeout(CONNECT_TIMEOUT, attempt)
        .await
        .map_err(|_| format!("Timed out after {}s", CONNECT_TIMEOUT.as_secs()))?
}

impl Redis {
    async fn conn(&self, db: i64) -> Result<ConnectionManager, String> {
        if let Some(c) = self.conns.lock().unwrap().get(&db) {
            return Ok(c.clone());
        }
        let settings = self.info.redis_settings().clone().set_db(db);
        let info = self.info.clone().set_redis_settings(settings);
        let client = match &self.tls {
            Some(certs) => redis::Client::build_with_tls(info, certs.clone()),
            None => redis::Client::open(info),
        }
        .map_err(err)?;
        let config = ConnectionManagerConfig::new()
            .set_connection_timeout(Some(CONNECT_TIMEOUT))
            .set_response_timeout(Some(Duration::from_secs(60)))
            .set_number_of_retries(3);
        let manager = ConnectionManager::new_with_config(client, config).await.map_err(err)?;
        self.conns.lock().unwrap().entry(db).or_insert(manager.clone());
        Ok(manager)
    }

    /// Run one command on database `db`. Read-only connections refuse writes; the console
    /// can't change database or block the shared connection with pub/sub.
    pub async fn cmd(&self, db: i64, args: &[String]) -> Result<Value, String> {
        let (name, rest) = args.split_first().ok_or("Empty command")?;
        let upper = name.to_ascii_uppercase();
        if let Some(why) = refused(&upper, rest) {
            return Err(why.into());
        }
        if self.read_only && is_write(&upper, rest.first().map(String::as_str)) {
            return Err(format!("Read-only connection: {upper} changes data"));
        }
        let mut conn = self.conn(db).await?;
        let mut cmd = redis::cmd(&upper);
        for a in rest {
            cmd.arg(a);
        }
        let value: Value = cmd.query_async(&mut conn).await.map_err(err)?;
        if let Value::ServerError(e) = &value {
            return Err(format!("{e:?}"));
        }
        Ok(value)
    }

    /// Writes run together in MULTI/EXEC, so a renamed field or member never ends up
    /// half done (old one removed, new one not written).
    async fn atomic(&self, db: i64, commands: &[&[&str]]) -> Result<(), String> {
        if self.read_only {
            return Err("Read-only connection".into());
        }
        let mut conn = self.conn(db).await?;
        let mut pipe = redis::pipe();
        pipe.atomic();
        for args in commands {
            let (name, rest) = args.split_first().ok_or("Empty command")?;
            let cmd = pipe.cmd(name);
            for a in rest {
                cmd.arg(*a);
            }
        }
        let _: Value = pipe.query_async(&mut conn).await.map_err(err)?;
        Ok(())
    }

    /// Change list slot `index` only if it still holds `expected` (lists are edited by
    /// index, which shifts when someone else pushes or pops meanwhile). `new` None
    /// removes the slot.
    async fn list_slot(&self, db: i64, key: &str, index: &str, expected: &str, new: Option<&str>) -> Result<(), String> {
        if self.read_only {
            return Err("Read-only connection".into());
        }
        const SCRIPT: &str = r#"
            if redis.call('LINDEX', KEYS[1], ARGV[1]) ~= ARGV[2] then
                return redis.error_reply('The list changed since it was loaded (index ' .. ARGV[1] .. ' holds something else now); reload and try again')
            end
            redis.call('LSET', KEYS[1], ARGV[1], ARGV[4])
            if ARGV[3] == '0' then
                redis.call('LREM', KEYS[1], 1, ARGV[4])
            end
            return 1
        "#;
        let mut conn = self.conn(db).await?;
        let mark = "\u{0}nidoran-removed\u{0}";
        let (set, value) = match new {
            Some(v) => ("1", v),
            None => ("0", mark),
        };
        let value: Value = redis::cmd("EVAL")
            .arg(SCRIPT)
            .arg(1)
            .arg(key)
            .arg(index)
            .arg(expected)
            .arg(set)
            .arg(value)
            .query_async(&mut conn)
            .await
            .map_err(err)?;
        if let Value::ServerError(e) = &value {
            return Err(format!("{e:?}"));
        }
        Ok(())
    }

    async fn run(&self, db: i64, args: &[&str]) -> Result<Value, String> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        self.cmd(db, &args).await
    }

    /// Logical databases with their key counts. `CONFIG` is often disabled on hosted
    /// Redis; then 16, the default.
    pub async fn databases(&self) -> Result<Vec<(i64, u64)>, String> {
        let db = self.info.redis_settings().db();
        let count = match self.run(db, &["CONFIG", "GET", "databases"]).await {
            Ok(v) => strings(&v).get(1).and_then(|n| n.parse::<i64>().ok()).unwrap_or(16),
            Err(_) => 16,
        };
        let info = text(&self.run(db, &["INFO", "keyspace"]).await?);
        let keys = keyspace(&info);
        Ok((0..count.max(db + 1)).map(|i| (i, keys.get(&i).copied().unwrap_or(0))).collect())
    }

    /// One SCAN round from `cursor` ("0" to start): the next cursor ("0" when done) and
    /// the keys found, with their types and TTLs.
    pub async fn scan(&self, db: i64, pattern: &str, cursor: &str) -> Result<(String, Vec<KeyInfo>), String> {
        let pattern = if pattern.trim().is_empty() { "*" } else { pattern.trim() };
        let page = self.run(db, &["SCAN", cursor, "MATCH", pattern, "COUNT", &PAGE.to_string()]).await?;
        let Value::Array(parts) = page else { return Err("Unexpected SCAN reply".into()) };
        let next = parts.first().map(text).unwrap_or_else(|| "0".into());
        // Raw names: TYPE/PTTL must get the exact bytes, or a name that isn't UTF-8 would be
        // looked up under its lossy text, come back "none" and vanish from the list.
        let raw: Vec<Vec<u8>> = match parts.get(1) {
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| match v {
                    Value::BulkString(b) => b.clone(),
                    other => text(other).into_bytes(),
                })
                .collect(),
            _ => Vec::new(),
        };
        if raw.is_empty() {
            return Ok((next, Vec::new()));
        }
        let mut conn = self.conn(db).await?;
        let mut pipe = redis::pipe();
        for n in &raw {
            pipe.cmd("TYPE").arg(n.as_slice()).cmd("PTTL").arg(n.as_slice());
        }
        let meta: Vec<Value> = pipe.query_async(&mut conn).await.map_err(err)?;
        let keys = raw
            .into_iter()
            .zip(meta.chunks(2))
            .map(|(bytes, m)| KeyInfo {
                binary: std::str::from_utf8(&bytes).is_err(),
                name: String::from_utf8_lossy(&bytes).into_owned(),
                kind: m.first().map(text).unwrap_or_default(),
                ttl_ms: match m.get(1) {
                    Some(Value::Int(t)) => *t,
                    _ => -1,
                },
            })
            .filter(|k| k.kind != "none")
            .collect();
        Ok((next, keys))
    }

    /// The type and TTL of `key` (type `none` if it doesn't exist).
    pub async fn key_info(&self, db: i64, key: &str) -> Result<KeyInfo, String> {
        let kind = text(&self.run(db, &["TYPE", key]).await?);
        let ttl_ms = match self.run(db, &["PTTL", key]).await? {
            Value::Int(t) => t,
            _ => -1,
        };
        Ok(KeyInfo { name: key.to_string(), kind, ttl_ms, binary: false })
    }

    /// A page of `key`'s entries from `from` (None: the start).
    pub async fn page(&self, db: i64, key: &str, kind: &str, from: Option<&str>) -> Result<Page, String> {
        let n = PAGE.to_string();
        let int = |v: &Value| match v {
            Value::Int(i) => *i as u64,
            _ => 0,
        };
        Ok(match kind {
            "string" => {
                let total = int(&self.run(db, &["STRLEN", key]).await?);
                // A megabyte is plenty to look at; the full value is fetched for saving.
                let value = self.run(db, &["GETRANGE", key, "0", "1048575"]).await?;
                let exact = match &value {
                    Value::BulkString(b) => b.len() as u64 == total && std::str::from_utf8(b).is_ok(),
                    _ => total == 0,
                };
                Page { columns: vec!["value".into()], rows: vec![vec![text(&value)]], total, next: None, partial: !exact }
            }
            "hash" => {
                let total = int(&self.run(db, &["HLEN", key]).await?);
                let (next, items) = scan_reply(self.run(db, &["HSCAN", key, from.unwrap_or("0"), "COUNT", &n]).await?)?;
                let rows = items.chunks(2).map(|p| p.to_vec()).collect();
                Page { columns: vec!["field".into(), "value".into()], rows, total, next, partial: false }
            }
            "set" => {
                let total = int(&self.run(db, &["SCARD", key]).await?);
                let (next, items) = scan_reply(self.run(db, &["SSCAN", key, from.unwrap_or("0"), "COUNT", &n]).await?)?;
                Page { columns: vec!["member".into()], rows: items.into_iter().map(|m| vec![m]).collect(), total, next, partial: false }
            }
            "list" => {
                let total = int(&self.run(db, &["LLEN", key]).await?);
                let start: u64 = from.and_then(|f| f.parse().ok()).unwrap_or(0);
                let stop = start + PAGE as u64 - 1;
                let items = strings(&self.run(db, &["LRANGE", key, &start.to_string(), &stop.to_string()]).await?);
                let rows = items.into_iter().enumerate().map(|(i, v)| vec![(start + i as u64).to_string(), v]).collect();
                Page { columns: vec!["index".into(), "value".into()], rows, total, next: (stop + 1 < total).then(|| (stop + 1).to_string()), partial: false }
            }
            "zset" => {
                let total = int(&self.run(db, &["ZCARD", key]).await?);
                let start: u64 = from.and_then(|f| f.parse().ok()).unwrap_or(0);
                let stop = start + PAGE as u64 - 1;
                let items = strings(&self.run(db, &["ZRANGE", key, &start.to_string(), &stop.to_string(), "WITHSCORES"]).await?);
                let rows = items.chunks(2).map(|p| p.to_vec()).collect();
                Page { columns: vec!["member".into(), "score".into()], rows, total, next: (stop + 1 < total).then(|| (stop + 1).to_string()), partial: false }
            }
            "stream" => {
                let total = int(&self.run(db, &["XLEN", key]).await?);
                let start = from.map(|id| format!("({id}")).unwrap_or_else(|| "-".into());
                let entries = self.run(db, &["XRANGE", key, &start, "+", "COUNT", &n]).await?;
                let mut rows = Vec::new();
                if let Value::Array(entries) = entries {
                    for e in entries {
                        if let Value::Array(parts) = e {
                            let id = parts.first().map(text).unwrap_or_default();
                            let fields = parts.get(1).map(strings).unwrap_or_default();
                            let body = fields.chunks(2).map(|p| format!("{}={}", p[0], p.get(1).map(String::as_str).unwrap_or(""))).collect::<Vec<_>>().join("  ");
                            rows.push(vec![id, body]);
                        }
                    }
                }
                let next = (rows.len() == PAGE).then(|| rows.last().map(|r| r[0].clone())).flatten();
                Page { columns: vec!["id".into(), "fields".into()], rows, total, next, partial: false }
            }
            other => return Err(format!("Keys of type {other} can only be read in the console")),
        })
    }

    /// Set a string key, keeping its TTL.
    pub async fn set_string(&self, db: i64, key: &str, value: &str) -> Result<(), String> {
        self.run(db, &["SET", key, value, "KEEPTTL"]).await.map(drop)
    }

    /// Expire `key` after `secs` seconds; None removes the expiry.
    pub async fn set_ttl(&self, db: i64, key: &str, secs: Option<u64>) -> Result<(), String> {
        match secs {
            Some(s) => self.run(db, &["EXPIRE", key, &s.to_string()]).await,
            None => self.run(db, &["PERSIST", key]).await,
        }
        .map(drop)
    }

    /// Rename `key`, refusing to overwrite an existing `to`.
    pub async fn rename(&self, db: i64, key: &str, to: &str) -> Result<(), String> {
        match self.run(db, &["RENAMENX", key, to]).await? {
            Value::Int(1) => Ok(()),
            _ => Err(format!("A key named \"{to}\" already exists")),
        }
    }

    pub async fn delete(&self, db: i64, keys: &[String]) -> Result<u64, String> {
        let mut args = vec!["DEL".to_string()];
        args.extend(keys.iter().cloned());
        match self.cmd(db, &args).await? {
            Value::Int(n) => Ok(n as u64),
            _ => Ok(0),
        }
    }

    /// Add or change one entry: hash field, list index, set member, zset member's score,
    /// or a stream entry (`field=value` pairs, new id). `old` is the entry's current
    /// field/member/index when it's being changed. For a list `a` is the value the slot
    /// held when loaded: the change is refused if it holds something else now.
    pub async fn put(&self, db: i64, key: &str, kind: &str, old: Option<&str>, a: &str, b: &str) -> Result<(), String> {
        match kind {
            "hash" => match old.filter(|o| *o != a) {
                Some(old) => self.atomic(db, &[&["HDEL", key, old], &["HSET", key, a, b]]).await.map(|_| Value::Okay),
                None => self.run(db, &["HSET", key, a, b]).await,
            },
            "list" => match old {
                Some(index) => self.list_slot(db, key, index, a, Some(b)).await.map(|_| Value::Okay),
                None => self.run(db, &["RPUSH", key, b]).await,
            },
            "set" => match old.filter(|o| *o != a) {
                Some(old) => self.atomic(db, &[&["SREM", key, old], &["SADD", key, a]]).await.map(|_| Value::Okay),
                None => self.run(db, &["SADD", key, a]).await,
            },
            "zset" => {
                b.trim().parse::<f64>().map_err(|_| format!("Score \"{b}\" isn't a number"))?;
                match old.filter(|o| *o != a) {
                    Some(old) => self.atomic(db, &[&["ZREM", key, old], &["ZADD", key, b.trim(), a]]).await.map(|_| Value::Okay),
                    None => self.run(db, &["ZADD", key, b.trim(), a]).await,
                }
            }
            "stream" => {
                let mut args = vec!["XADD".to_string(), key.to_string(), "*".to_string()];
                for pair in split_args(b)? {
                    let (f, v) = pair.split_once('=').ok_or(format!("\"{pair}\" isn't field=value"))?;
                    args.push(f.to_string());
                    args.push(v.to_string());
                }
                if args.len() == 3 {
                    return Err("Give at least one field=value".into());
                }
                self.cmd(db, &args).await
            }
            other => Err(format!("Can't edit keys of type {other}")),
        }
        .map(drop)
    }

    /// Remove one entry (hash field, list index, set/zset member, stream id). For a list,
    /// `expected` is the value the slot held when loaded (see [`Self::put`]).
    pub async fn remove(&self, db: i64, key: &str, kind: &str, entry: &str, expected: &str) -> Result<(), String> {
        match kind {
            "hash" => self.run(db, &["HDEL", key, entry]).await,
            "set" => self.run(db, &["SREM", key, entry]).await,
            "zset" => self.run(db, &["ZREM", key, entry]).await,
            "stream" => self.run(db, &["XDEL", key, entry]).await,
            // Lists have no "remove at index": mark the slot, then remove the mark.
            "list" => self.list_slot(db, key, entry, expected, None).await.map(|_| Value::Okay),
            other => Err(format!("Can't edit keys of type {other}")),
        }
        .map(drop)
    }

    /// Create `key` of `kind` with a first entry (`a`/`b` as in [`Self::put`]; string: `b`).
    pub async fn create(&self, db: i64, key: &str, kind: &str, a: &str, b: &str) -> Result<(), String> {
        if let Value::Int(1) = self.run(db, &["EXISTS", key]).await? {
            return Err(format!("A key named \"{key}\" already exists"));
        }
        match kind {
            "string" => self.run(db, &["SET", key, b]).await.map(drop),
            _ => self.put(db, key, kind, None, a, b).await,
        }
    }
}

/// `[cursor, [items…]]` from HSCAN/SSCAN: the next cursor (None when done) and the items.
fn scan_reply(v: Value) -> Result<(Option<String>, Vec<String>), String> {
    let Value::Array(parts) = v else { return Err("Unexpected reply".into()) };
    let cursor = parts.first().map(text).unwrap_or_else(|| "0".into());
    let items = parts.get(1).map(strings).unwrap_or_default();
    Ok(((cursor != "0").then_some(cursor), items))
}

/// `db0:keys=12,expires=0,avg_ttl=0` lines of `INFO keyspace`: database → keys.
fn keyspace(info: &str) -> HashMap<i64, u64> {
    info.lines()
        .filter_map(|l| {
            let (db, rest) = l.trim().strip_prefix("db")?.split_once(':')?;
            let keys = rest.split(',').find_map(|kv| kv.strip_prefix("keys="))?;
            Some((db.parse().ok()?, keys.parse().ok()?))
        })
        .collect()
}

/// A reply as plain text: bulk strings decoded (lossy), numbers printed.
pub fn text(v: &Value) -> String {
    match v {
        Value::Nil => String::new(),
        Value::Int(i) => i.to_string(),
        Value::BulkString(b) => String::from_utf8_lossy(b).into_owned(),
        Value::SimpleString(s) => s.clone(),
        Value::Okay => "OK".into(),
        Value::Double(d) => d.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::VerbatimString { text, .. } => text.clone(),
        other => render(other),
    }
}

/// The items of an array (or set) reply as text.
fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Array(items) | Value::Set(items) => items.iter().map(text).collect(),
        Value::Map(pairs) => pairs.iter().flat_map(|(k, v)| [text(k), text(v)]).collect(),
        Value::Nil => Vec::new(),
        other => vec![text(other)],
    }
}

/// A reply the way redis-cli prints it: `(integer) 3`, `"text"`, numbered nested lists.
pub fn render(v: &Value) -> String {
    let mut out = String::new();
    render_into(v, 0, &mut out);
    out
}

fn render_into(v: &Value, indent: usize, out: &mut String) {
    let list = |items: Vec<&Value>, out: &mut String| {
        if items.is_empty() {
            out.push_str("(empty array)");
        }
        let width = items.len().to_string().len();
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.push('\n');
                out.push_str(&" ".repeat(indent));
            }
            let label = format!("{:>width$}) ", i + 1);
            out.push_str(&label);
            render_into(item, indent + label.len(), out);
        }
    };
    match v {
        Value::Nil => out.push_str("(nil)"),
        Value::Int(i) => out.push_str(&format!("(integer) {i}")),
        Value::Double(d) => out.push_str(&format!("(double) {d}")),
        Value::Boolean(b) => out.push_str(&format!("({b})")),
        Value::Okay => out.push_str("OK"),
        Value::SimpleString(s) => out.push_str(s),
        Value::VerbatimString { text, .. } => out.push_str(text),
        Value::BulkString(b) => out.push_str(&quote(&String::from_utf8_lossy(b))),
        Value::Array(items) | Value::Set(items) => list(items.iter().collect(), out),
        Value::Push { data, .. } => list(data.iter().collect(), out),
        Value::Map(pairs) => list(pairs.iter().flat_map(|(k, v)| [k, v]).collect(), out),
        Value::Attribute { data, .. } => render_into(data, indent, out),
        Value::ServerError(e) => out.push_str(&format!("(error) {e:?}")),
        other => out.push_str(&format!("{other:?}")),
    }
}

/// `"…"` with quotes, backslashes and control characters escaped.
fn quote(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Split a console line into arguments as redis-cli does: spaces separate, `"…"` takes
/// escapes (`\n`, `\t`, `\"`, `\\`, `\xHH`), `'…'` is literal but for `\'`.
pub fn split_args(line: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
        }
        let Some(&first) = chars.peek() else { break };
        let mut arg = String::new();
        if first == '"' || first == '\'' {
            chars.next();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == first {
                    closed = true;
                    break;
                }
                if c != '\\' {
                    arg.push(c);
                    continue;
                }
                let Some(e) = chars.next() else { break };
                if first == '\'' {
                    if e != '\'' {
                        arg.push('\\');
                    }
                    arg.push(e);
                    continue;
                }
                match e {
                    'n' => arg.push('\n'),
                    'r' => arg.push('\r'),
                    't' => arg.push('\t'),
                    'a' => arg.push('\u{7}'),
                    'b' => arg.push('\u{8}'),
                    'x' => {
                        let hex: String = chars.by_ref().take(2).collect();
                        let byte = u8::from_str_radix(&hex, 16).map_err(|_| format!("Bad escape \\x{hex}"))?;
                        arg.push(byte as char);
                    }
                    other => arg.push(other),
                }
            }
            if !closed {
                return Err("Unbalanced quotes".into());
            }
            if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                return Err("Closing quote must be followed by a space".into());
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                arg.push(c);
                chars.next();
            }
        }
        args.push(arg);
    }
    Ok(args)
}

/// Commands the console won't send: they'd switch, hold or reconfigure the connection all
/// views of the database share. `args` are the arguments after the command.
fn refused(cmd: &str, args: &[String]) -> Option<&'static str> {
    let sub = args.first().map(|a| a.to_ascii_uppercase());
    let blocking_read = matches!(cmd, "XREAD" | "XREADGROUP") && args.iter().any(|a| a.eq_ignore_ascii_case("BLOCK"));
    match cmd {
        "SELECT" => Some("Pick the database in the sidebar instead of SELECT"),
        "SUBSCRIBE" | "PSUBSCRIBE" | "SSUBSCRIBE" | "MONITOR" | "SYNC" | "PSYNC" | "RESET" | "QUIT" => {
            Some("This command would take over the connection and isn't supported here")
        }
        "MULTI" | "EXEC" | "DISCARD" | "WATCH" | "UNWATCH" => {
            Some("Transactions aren't supported in the console: it shares its connection with the other views")
        }
        "AUTH" | "HELLO" => Some("This would change the connection every view shares; edit the connection instead"),
        "CLIENT" if matches!(sub.as_deref(), Some("REPLY" | "TRACKING" | "CACHING")) => {
            Some("This would change the connection every view shares")
        }
        "BLPOP" | "BRPOP" | "BLMOVE" | "BLMPOP" | "BRPOPLPUSH" | "BZPOPMIN" | "BZPOPMAX" | "BZMPOP" | "WAIT" | "WAITAOF" => {
            Some("Blocking commands would hold the connection every view shares; use the non-blocking form")
        }
        _ if blocking_read => Some("XREAD BLOCK would hold the connection every view shares; leave out BLOCK"),
        _ => None,
    }
}

/// Whether `cmd` (upper case; `sub` its first argument) can change data or the server.
pub fn is_write(cmd: &str, sub: Option<&str>) -> bool {
    const WRITES: &[&str] = &[
        "APPEND", "BITFIELD", "BITOP", "BLMOVE", "BLMPOP", "BLPOP", "BRPOP", "BRPOPLPUSH", "BZMPOP", "BZPOPMAX",
        "BZPOPMIN", "COPY", "DECR", "DECRBY", "DEL", "EVAL", "EVALSHA", "EXPIRE", "EXPIREAT", "FCALL", "FLUSHALL",
        "FLUSHDB", "FUNCTION", "GEOADD", "GEORADIUS", "GEORADIUSBYMEMBER", "GEOSEARCHSTORE", "GETDEL", "GETEX",
        "GETSET", "HDEL", "HEXPIRE", "HGETDEL", "HGETEX", "HINCRBY", "HINCRBYFLOAT", "HMSET", "HPERSIST", "HPEXPIRE",
        "HSET", "HSETEX", "HSETNX", "INCR", "INCRBY", "INCRBYFLOAT", "LINSERT", "LMOVE", "LMPOP", "LPOP", "LPUSH",
        "LPUSHX", "LREM", "LSET", "LTRIM", "MIGRATE", "MOVE", "MSET", "MSETNX", "PERSIST", "PEXPIRE", "PEXPIREAT",
        "PFADD", "PFMERGE", "PSETEX", "RENAME", "RENAMENX", "RESTORE", "RPOP", "RPOPLPUSH", "RPUSH", "RPUSHX", "SADD",
        "SCRIPT", "SDIFFSTORE", "SET", "SETBIT", "SETEX", "SETNX", "SETRANGE", "SHUTDOWN", "SINTERSTORE", "SMOVE",
        "SORT", "SPOP", "SREM", "SUNIONSTORE", "SWAPDB", "UNLINK", "XACK", "XADD", "XAUTOCLAIM", "XCLAIM", "XDEL",
        "XGROUP", "XSETID", "XTRIM", "ZADD", "ZDIFFSTORE", "ZINCRBY", "ZINTERSTORE", "ZMPOP", "ZPOPMAX", "ZPOPMIN",
        "ZRANGESTORE", "ZREM", "ZREMRANGEBYLEX", "ZREMRANGEBYRANK", "ZREMRANGEBYSCORE", "ZUNIONSTORE",
        "BGREWRITEAOF", "BGSAVE", "SAVE", "REPLICAOF", "SLAVEOF", "FAILOVER", "DEBUG", "MODULE", "ACL",
        "PUBLISH", "SPUBLISH", "XREADGROUP", "HEXPIREAT", "HPEXPIREAT", "RESTORE-ASKING", "VADD", "VREM", "VSETATTR",
        "XACKDEL", "XDELEX", "DELEX", "MSETEX",
    ];
    // Module commands (RedisJSON, Search, TimeSeries, Bloom…): writes unless a known read.
    const MODULE_READS: &[&str] = &[
        "GET", "MGET", "TYPE", "STRLEN", "OBJKEYS", "OBJLEN", "ARRLEN", "ARRINDEX", "RESP", "DEBUG", "SEARCH",
        "AGGREGATE", "INFO", "_LIST", "EXPLAIN", "EXPLAINCLI", "PROFILE", "SPELLCHECK", "TAGVALS", "SYNDUMP",
        "DICTDUMP", "RANGE", "REVRANGE", "MRANGE", "MREVRANGE", "QUERYINDEX", "EXISTS", "MEXISTS", "CARD", "COUNT",
        "QUERY", "LIST", "QUANTILE", "CDF", "MIN", "MAX", "RANK", "REVRANK", "BYRANK", "BYREVRANK", "TRIMMED_MEAN",
    ];
    if let Some((_, op)) = cmd.split_once('.') {
        return !MODULE_READS.contains(&op);
    }
    let sub = sub.map(str::to_ascii_uppercase);
    match cmd {
        "CONFIG" => !matches!(sub.as_deref(), Some("GET" | "HELP")),
        "CLIENT" => matches!(sub.as_deref(), Some("KILL" | "PAUSE" | "UNPAUSE" | "NO-EVICT" | "NO-TOUCH")),
        "SLOWLOG" | "LATENCY" | "MEMORY" => matches!(sub.as_deref(), Some("RESET" | "PURGE")),
        "CLUSTER" => !matches!(sub.as_deref(), Some("INFO" | "NODES" | "SLOTS" | "SHARDS" | "MYID" | "KEYSLOT" | "COUNTKEYSINSLOT" | "HELP")),
        "SENTINEL" => matches!(sub.as_deref(), Some("SET" | "REMOVE" | "FAILOVER" | "MONITOR" | "RESET" | "FLUSHCONFIG" | "CONFIG")),
        _ => WRITES.contains(&cmd),
    }
}

/// Keys directly under `prefix` (which ends with `sep` or is empty): sub-folders with how
/// many keys each holds, then the keys at this level. Sorted by name.
pub fn level<'a>(keys: &'a [KeyInfo], prefix: &str, sep: char) -> (Vec<(String, usize)>, Vec<&'a KeyInfo>) {
    let mut folders: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut leaves = Vec::new();
    for k in keys {
        let Some(rest) = k.name.strip_prefix(prefix) else { continue };
        match rest.find(sep) {
            // A key that is exactly a folder name plus `sep` (e.g. "a:") is a leaf.
            Some(i) if i + sep.len_utf8() < rest.len() => *folders.entry(rest[..i].to_string()).or_default() += 1,
            _ => leaves.push(k),
        }
    }
    leaves.sort_by(|a, b| a.name.cmp(&b.name));
    (folders.into_iter().collect(), leaves)
}

/// A TTL for the key list: `∞`-free short form like `45s`, `12m`, `3h`, `2d`.
pub fn ttl_label(ms: i64) -> Option<String> {
    if ms < 0 {
        return None;
    }
    let s = ms / 1000;
    Some(match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every type's read/write round trip, TTL, rename, delete, the console and read-only
    /// refusal, against `NIDORAN_TEST_REDIS` (e.g. `redis://127.0.0.1:56379`). Uses db 9.
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_REDIS"]
    async fn works_on_a_real_server() {
        let Ok(url) = std::env::var("NIDORAN_TEST_REDIS") else { return };
        let c = ConnConfig { engine: crate::db::Engine::Redis, use_url: true, url: format!("{url}/9"), ..Default::default() };
        let (r, version, _) = connect(&c).await.unwrap();
        assert!(!version.is_empty());
        let db = 9;
        r.run(db, &["FLUSHDB"]).await.unwrap();
        assert!(r.databases().await.unwrap().len() >= 16);
        r.create(db, "nid:str", "string", "", "hello").await.unwrap();
        r.create(db, "nid:hash", "hash", "f1", "v1").await.unwrap();
        r.put(db, "nid:hash", "hash", Some("f1"), "f2", "v2").await.unwrap();
        r.create(db, "nid:list", "list", "", "a").await.unwrap();
        r.put(db, "nid:list", "list", None, "", "b").await.unwrap();
        r.put(db, "nid:list", "list", None, "", "c").await.unwrap();
        assert!(r.remove(db, "nid:list", "list", "1", "not there").await.is_err());
        r.remove(db, "nid:list", "list", "1", "b").await.unwrap();
        r.create(db, "nid:set", "set", "m1", "").await.unwrap();
        r.create(db, "nid:zset", "zset", "m", "2.5").await.unwrap();
        assert!(r.create(db, "nid:zset2", "zset", "m", "high").await.is_err());
        r.create(db, "nid:stream", "stream", "", "a=1 b=2").await.unwrap();
        assert!(r.create(db, "nid:str", "string", "", "again").await.is_err(), "existing key");

        let (cursor, keys) = r.scan(db, "nid:*", "0").await.unwrap();
        assert_eq!(cursor, "0");
        let mut kinds: Vec<(String, String)> = keys.iter().map(|k| (k.name.clone(), k.kind.clone())).collect();
        kinds.sort();
        let kinds: Vec<&str> = kinds.iter().map(|k| k.1.as_str()).collect();
        assert_eq!(kinds, ["hash", "list", "set", "string", "stream", "zset"], "sorted by key name");
        assert!(keys.iter().all(|k| !k.binary));

        // A name that isn't UTF-8 is still listed (not looked up under its lossy text and
        // dropped as "none"), marked so it isn't opened.
        {
            let mut conn = r.conn(db).await.unwrap();
            let _: () = redis::cmd("SET").arg(&b"bin:\xff\xfe"[..]).arg("x").query_async(&mut conn).await.unwrap();
        }
        let (_, bin) = r.scan(db, "bin:*", "0").await.unwrap();
        assert_eq!(bin.len(), 1);
        assert!(bin[0].binary && bin[0].kind == "string", "{:?}", bin[0]);

        assert_eq!(r.page(db, "nid:str", "string", None).await.unwrap().rows, [["hello"]]);
        assert_eq!(r.page(db, "nid:hash", "hash", None).await.unwrap().rows, [["f2", "v2"]]);
        let list = r.page(db, "nid:list", "list", None).await.unwrap();
        assert_eq!((list.total, list.rows.clone()), (2, vec![vec!["0".to_string(), "a".into()], vec!["1".into(), "c".into()]]));
        assert_eq!(r.page(db, "nid:zset", "zset", None).await.unwrap().rows, [["m", "2.5"]]);
        let stream = r.page(db, "nid:stream", "stream", None).await.unwrap();
        assert_eq!(stream.rows[0][1], "a=1  b=2");

        r.set_ttl(db, "nid:str", Some(100)).await.unwrap();
        r.set_string(db, "nid:str", "changed").await.unwrap();
        let info = r.key_info(db, "nid:str").await.unwrap();
        assert!(info.ttl_ms > 90_000, "SET kept the TTL: {info:?}");
        r.set_ttl(db, "nid:str", None).await.unwrap();
        assert_eq!(r.key_info(db, "nid:str").await.unwrap().ttl_ms, -1);
        r.rename(db, "nid:str", "nid:str2").await.unwrap();
        assert!(r.rename(db, "nid:str2", "nid:hash").await.is_err(), "won't overwrite");
        assert_eq!(r.delete(db, &["nid:str2".into(), "nid:set".into()]).await.unwrap(), 2);

        let out = r.cmd(db, &split_args("HGETALL nid:hash").unwrap()).await.unwrap();
        assert_eq!(render(&out), "1) \"f2\"\n2) \"v2\"");
        assert!(r.cmd(db, &["SELECT".into(), "1".into()]).await.is_err());

        let ro = Redis { read_only: true, ..r.clone() };
        assert!(ro.cmd(db, &["SET".into(), "x".into(), "y".into()]).await.unwrap_err().contains("Read-only"));
        assert!(ro.page(db, "nid:hash", "hash", None).await.is_ok());
        r.run(db, &["FLUSHDB"]).await.unwrap();
    }

    #[test]
    fn splits_like_redis_cli() {
        assert_eq!(split_args(r#"SET  key "a b\n\"c\"" 'it\'s'"#).unwrap(), ["SET", "key", "a b\n\"c\"", "it's"]);
        assert_eq!(split_args(r#"SET k "\x41\x62""#).unwrap(), ["SET", "k", "Ab"]);
        assert_eq!(split_args(r"GET 'a\nb'").unwrap(), ["GET", r"a\nb"]);
        assert_eq!(split_args("   ").unwrap(), Vec::<String>::new());
        assert!(split_args(r#"SET k "open"#).is_err());
        assert!(split_args(r#"SET k "a"b"#).is_err());
    }

    #[test]
    fn knows_which_commands_write() {
        assert!(is_write("SET", None) && is_write("DEL", None) && is_write("FLUSHALL", None));
        assert!(!is_write("GET", None) && !is_write("HGETALL", None) && !is_write("SCAN", None));
        assert!(!is_write("CONFIG", Some("get")) && is_write("CONFIG", Some("SET")));
        assert!(is_write("CLIENT", Some("kill")) && !is_write("CLIENT", Some("LIST")));
        let none: [String; 0] = [];
        assert!(refused("SELECT", &none).is_some() && refused("MONITOR", &none).is_some() && refused("GET", &none).is_none());
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(refused("MULTI", &none).is_some() && refused("HELLO", &args(&["3"])).is_some());
        assert!(refused("CLIENT", &args(&["REPLY", "OFF"])).is_some() && refused("CLIENT", &args(&["LIST"])).is_none());
        assert!(refused("XREAD", &args(&["BLOCK", "0", "STREAMS", "s", "$"])).is_some());
        assert!(refused("XREAD", &args(&["STREAMS", "s", "0"])).is_none());
    }

    #[test]
    fn groups_keys_by_namespace() {
        let k = |n: &str| KeyInfo { name: n.into(), kind: "string".into(), ttl_ms: -1, binary: false };
        let keys = [k("user:1"), k("user:2"), k("user:1:cart"), k("session:x"), k("plain"), k("odd:")];
        let (folders, leaves) = level(&keys, "", ':');
        assert_eq!(folders, [("session".to_string(), 1), ("user".to_string(), 3)]);
        assert_eq!(leaves.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["odd:", "plain"]);
        let (folders, leaves) = level(&keys, "user:", ':');
        assert_eq!(folders, [("1".to_string(), 1)]);
        assert_eq!(leaves.iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["user:1", "user:2"]);
    }

    #[test]
    fn reads_urls_keyspace_and_replies() {
        assert_eq!(url_db("redis://:pw@h:6379/3"), "3");
        assert_eq!(url_db("rediss://h"), "0");
        assert_eq!(url_db("redis://h/x"), "0");
        let ks = keyspace("# Keyspace\r\ndb0:keys=12,expires=1,avg_ttl=0\r\ndb3:keys=4,expires=0,avg_ttl=0\r\n");
        assert_eq!((ks[&0], ks[&3]), (12, 4));
        let reply = Value::Array(vec![Value::BulkString(b"a\"b".to_vec()), Value::Int(3), Value::Array(vec![Value::Nil])]);
        assert_eq!(render(&reply), "1) \"a\\\"b\"\n2) (integer) 3\n3) 1) (nil)");
        assert_eq!(render(&Value::Array(vec![])), "(empty array)");
        assert_eq!(ttl_label(-1), None);
        assert_eq!(ttl_label(90_000).as_deref(), Some("1m"));
    }
}
