//! Importing connections and projects from a Nidoran config export (JSON) or a DbGate
//! export (a zip of `connections.jsonl` and `config.jsonl`, or `connections.jsonl` alone).
//! Imported items are added to the current config; nothing existing is changed.

use std::{collections::HashMap, io::Read, path::PathBuf};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdCircleCheck, LdTriangleAlert, LdX},
    Icon,
};
use serde_json::Value;

use crate::{
    app::{AppState, COLORS},
    db::{ConnConfig, Engine, SshAuth},
    importwizard::FilePickerButton,
    store::{self, Data, Project},
};

/// What a file holds: projects and the connections in them (`project` refers to these ids).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Incoming {
    pub source: &'static str,
    pub projects: Vec<Project>,
    pub connections: Vec<ConnConfig>,
    /// Things left out or not fully imported, one line each.
    pub notes: Vec<String>,
}

/// Read an export, telling the format from the contents.
pub fn parse(bytes: &[u8]) -> Result<Incoming, String> {
    if bytes.starts_with(b"PK") {
        return dbgate_zip(bytes);
    }
    if let Ok(data) = store::parse(bytes) {
        return Ok(Incoming { source: "Nidoran", projects: data.projects, connections: data.connections, notes: Vec::new() });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "Not a Nidoran or DbGate export".to_string())?;
    // connections.jsonl on its own: encrypted passwords can't be read without the zip's key.
    if text.lines().next().is_some_and(|l| l.trim_start().starts_with('{')) {
        return dbgate(text, None);
    }
    Err("Not a Nidoran config export or a DbGate export".into())
}

fn dbgate_zip(bytes: &[u8]) -> Result<Incoming, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("Unreadable zip: {e}"))?;
    let mut read = |name: &str| -> Option<String> {
        let mut file = zip.by_name(name).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some(text)
    };
    let connections = read("connections.jsonl").ok_or("The zip has no connections.jsonl; is it a DbGate export?")?;
    // DbGate encrypts saved passwords with its own key, which the export stores (itself
    // encrypted with DbGate's built-in key) in config.jsonl.
    let key = read("config.jsonl").and_then(|config| {
        config.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find_map(|o| {
            (o["group"] == "admin" && o["key"] == "encryptionKey")
                .then(|| decrypt(DBGATE_DEFAULT_KEY, o["value"].as_str()?))
                .flatten()?["encryptionKey"]
                .as_str()
                .map(String::from)
        })
    });
    dbgate(&connections, key.as_deref())
}

/// DbGate's built-in key (public, in its source); only used to unwrap the export's own key.
const DBGATE_DEFAULT_KEY: &str = "mQAUaXhavRGJDxDTXSCg7Ej0xMmGCrx6OKA07DIMBiDcYYkvkaXjTAzPUEHEHEf9";

/// Decrypt a value from the `simple-encryptor` package DbGate uses: hex HMAC-SHA256, hex IV,
/// then base64 AES-256-CBC of the JSON value, keyed by SHA-256 of `key`.
fn decrypt(key: &str, text: &str) -> Option<Value> {
    use base64::Engine as _;
    use cbc::cipher::{block_padding::Pkcs7, BlockModeDecrypt, KeyIvInit};
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::{Digest, Sha256};

    let key = Sha256::digest(key.as_bytes());
    let (mac, rest) = (text.get(..64)?, text.get(64..)?);
    let mut check = <Hmac<Sha256> as KeyInit>::new_from_slice(&key).ok()?;
    check.update(rest.as_bytes());
    check.verify_slice(&hex(mac)?).ok()?;
    let (iv, body) = (hex(rest.get(..32)?)?, rest.get(32..)?);
    let mut body = base64::engine::general_purpose::STANDARD.decode(body).ok()?;
    let plain = cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv).ok()?.decrypt_padded::<Pkcs7>(&mut body).ok()?;
    serde_json::from_slice(plain).ok()
}

fn hex(s: &str) -> Option<Vec<u8>> {
    s.len().is_multiple_of(2).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// `connections.jsonl`: one connection per line. `key` decrypts `crypt:` passwords.
fn dbgate(jsonl: &str, key: Option<&str>) -> Result<Incoming, String> {
    let mut out = Incoming { source: "DbGate", ..Default::default() };
    let mut projects: HashMap<String, u64> = HashMap::new();
    for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
        let o: Value = serde_json::from_str(line).map_err(|e| format!("Not a DbGate connections file: {e}"))?;
        let text = |k: &str| match &o[k] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        let flag = |k: &str| matches!(&o[k], Value::Bool(true)) || matches!(&o[k], Value::String(s) if s == "1" || s == "true");
        let name = Some(text("displayName")).filter(|n| !n.is_empty()).unwrap_or_else(|| text("server"));
        let engine = match text("engine").split('@').next().unwrap_or_default() {
            "mysql" | "mariadb" => Engine::MySql,
            "postgres" => Engine::Postgres,
            "sqlite" => Engine::Sqlite,
            "redis" => Engine::Redis,
            "mongo" => Engine::Mongo,
            other => {
                out.notes.push(format!("Skipped {name}: {other} isn't supported"));
                continue;
            }
        };
        // A `crypt:` secret, decrypted; plain text as is.
        let mut secret = |k: &str| {
            let v = text(k);
            match v.strip_prefix("crypt:") {
                None => v,
                Some(enc) => match key.and_then(|key| decrypt(key, enc)) {
                    Some(Value::String(s)) => s,
                    _ => {
                        out.notes.push(format!("{name}: the saved {k} couldn't be decrypted, enter it again"));
                        String::new()
                    }
                },
            }
        };
        let mut c = ConnConfig { name: name.clone(), ..ConnConfig::default() };
        c.set_engine(engine);
        c.password = secret("password");
        c.ssh.password = secret("sshPassword");
        c.ssh.passphrase = secret("sshKeyfilePassword");
        c.host = text("server");
        if !text("port").is_empty() {
            c.port = text("port");
        }
        c.user = text("user");
        // DbGate's SQLite connections name their file in `databaseFile`.
        let database = if engine == Engine::Sqlite { text("databaseFile") } else { text("defaultDatabase") };
        // e.g. "neondb?sslmode=require": the options belong to the URL, not the name.
        c.database = database.split('?').next().unwrap_or_default().to_string();
        if flag("useDatabaseUrl") {
            c.use_url = true;
            c.url = text("databaseUrl");
        }
        if flag("useSshTunnel") {
            c.ssh.enabled = true;
            c.ssh.host = text("sshHost");
            if !text("sshPort").is_empty() {
                c.ssh.port = text("sshPort");
            }
            c.ssh.user = text("sshLogin");
            c.ssh.key_file = text("sshKeyfile");
            c.ssh.bastion = text("sshBastionHost");
            c.ssh.auth = match text("sshMode").as_str() {
                "keyFile" => SshAuth::Key,
                "agent" => SshAuth::Agent,
                _ => SshAuth::Password,
            };
        }
        if flag("useSsl") {
            c.ssl.enabled = true;
            c.ssl.ca_cert = text("sslCaFile");
            c.ssl.client_cert = text("sslCertFile");
            c.ssl.client_key = text("sslKeyFile");
            c.ssl.verify = flag("sslRejectUnauthorized");
        }
        let color = text("connectionColor");
        c.color = COLORS.iter().find(|(n, _)| n.eq_ignore_ascii_case(&color)).map(|(_, hex)| hex.to_string());
        let folder = text("parent");
        if !folder.is_empty() {
            let next = projects.len() as u64 + 1;
            let id = *projects.entry(folder.clone()).or_insert(next);
            if id == next {
                out.projects.push(Project { id, name: folder, collapsed: false, color: None });
            }
            c.project = Some(id);
        }
        out.connections.push(c);
    }
    Ok(out)
}

/// Whether `c` is already saved: same name, engine and where it points.
fn already_saved(data: &Data, c: &ConnConfig) -> bool {
    data.connections.iter().any(|e| {
        e.name == c.name && e.engine == c.engine && e.host == c.host && e.port == c.port && e.database == c.database && e.url == c.url
    })
}

/// Add `incoming` to `data`: projects merge with same-named ones, connections already saved
/// are skipped. Returns (connections added, connections skipped).
pub fn merge(data: &mut Data, incoming: &Incoming) -> (usize, usize) {
    let mut project_ids: HashMap<u64, u64> = HashMap::new();
    let (mut added, mut skipped) = (0, 0);
    for c in &incoming.connections {
        if already_saved(data, c) {
            skipped += 1;
            continue;
        }
        let project = c.project.and_then(|from| {
            if let Some(id) = project_ids.get(&from) {
                return Some(*id);
            }
            let p = incoming.projects.iter().find(|p| p.id == from)?;
            let id = match data.projects.iter().find(|e| e.name.eq_ignore_ascii_case(&p.name)) {
                Some(e) => e.id,
                None => {
                    let id = data.add_project(&p.name);
                    data.set_color(id, p.color.clone());
                    id
                }
            };
            project_ids.insert(from, id);
            Some(id)
        });
        data.upsert(ConnConfig { id: 0, project, ..c.clone() });
        added += 1;
    }
    (added, skipped)
}

/// Choose a file, see what it holds, then add it.
#[component]
pub fn ImportConfigDialog(open: Signal<bool>) -> Element {
    let state = use_context::<AppState>();
    let mut open = open;
    let mut incoming = use_signal(|| None::<Result<Incoming, String>>);
    let mut done = use_signal(|| None::<String>);
    let pick = move |path: PathBuf| {
        done.set(None);
        incoming.set(Some(std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| parse(&b))));
    };
    let fresh = incoming.read().as_ref().and_then(|r| r.as_ref().ok()).map(|inc| {
        let data = state.data.read();
        inc.connections.iter().filter(|c| !already_saved(&data, c)).count()
    });

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| open.set(false) }
        div {
            class: "modal confirm",
            role: "dialog",
            aria_label: "Import connections",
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
                span { class: "modal-title", "Import connections" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| open.set(false),
                    Icon { icon: LdX }
                }
            }
            p { class: "muted modal-hint",
                "Adds connections and projects from a Nidoran config export (.json) or a DbGate export (.zip). Connections you already have are skipped."
            }
            div { class: "actions",
                FilePickerButton {
                    label: "Choose file…",
                    title: Some("Import connections".to_string()),
                    extensions: Some(vec!["json".to_string(), "zip".to_string(), "jsonl".to_string()]),
                    input_id: Some("config-import-file".to_string()),
                    on_pick: pick,
                    on_error: move |e: String| incoming.set(Some(Err(e))),
                }
            }
            match incoming() {
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok(inc)) => rsx! {
                    p {
                        "{inc.source} export: {inc.connections.len()} connection(s) in {inc.projects.len()} project(s)"
                        if let Some(n) = fresh {
                            if n < inc.connections.len() {
                                ", {inc.connections.len() - n} already saved"
                            }
                        }
                        "."
                    }
                    ul { class: "import-list",
                        for (i, c) in inc.connections.iter().enumerate() {
                            li { key: "{i}",
                                "{c.name} "
                                span { class: "muted", "{c.engine.label()}" }
                            }
                        }
                    }
                    for (i, note) in inc.notes.iter().enumerate() {
                        div { key: "{i}", class: "alert warn",
                            Icon { icon: LdTriangleAlert }
                            span { "{note}" }
                        }
                    }
                    if let Some(msg) = done() {
                        div { class: "alert ok",
                            Icon { icon: LdCircleCheck }
                            span { "{msg}" }
                        }
                    } else {
                        div { class: "actions",
                            button {
                                class: "btn btn-primary",
                                disabled: fresh == Some(0),
                                onclick: move |_| {
                                    let Some(Ok(inc)) = incoming() else { return };
                                    let mut counts = (0, 0);
                                    state.update(|d| counts = merge(d, &inc));
                                    done.set(
                                        Some(
                                            match counts {
                                                (a, 0) => format!("Added {a} connection(s)."),
                                                (a, s) => {
                                                    format!("Added {a} connection(s), skipped {s} already saved.")
                                                }
                                            },
                                        ),
                                    );
                                },
                                if fresh == Some(0) {
                                    "Nothing new to import"
                                } else {
                                    "Import {fresh.unwrap_or_default()} connection(s)"
                                }
                            }
                        }
                    }
                },
                None => rsx! {},
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made with the same scheme from a known key and password (not real credentials).
    const ADMIN: &str = "896cdae780c2c44e7f3df06020e984f874b22f5fcb56888af1958e08e43b60a4000102030405060708090a0b0c0d0e0fdUoohjQAj0WHE8laZW8tA5SZQN/VMqxrfjcnuDtxMWOLZc4Vltigh0NyneXI0AIMu1ZpiT6qSur/+FhYJKj6aNd58lU+PrUriwQF1KtkjHFa7qe8fHXi9RbpiXi9nSXh";
    const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    const PASSWORD: &str = "crypt:5a60705dc0bff412eccd78fc85605f006eb6d10d317e3fa01eb39bff4b82148f101112131415161718191a1b1c1d1e1fIWgMWvOS3D2zy5rGSbdtrg==";

    fn dbgate_zip_bytes(connections: &str, config: &str) -> Vec<u8> {
        use std::io::Write;
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("connections.jsonl", opts).unwrap();
        zip.write_all(connections.as_bytes()).unwrap();
        zip.start_file("config.jsonl", opts).unwrap();
        zip.write_all(config.as_bytes()).unwrap();
        zip.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn decrypts_dbgate_secrets() {
        assert_eq!(decrypt(DBGATE_DEFAULT_KEY, ADMIN).unwrap()["encryptionKey"], KEY);
        assert_eq!(decrypt(KEY, &PASSWORD[6..]), Some(Value::String("s3cret \"pw\"".into())));
        // A wrong key fails the HMAC check instead of producing garbage.
        assert_eq!(decrypt("wrong", &PASSWORD[6..]), None);
    }

    #[test]
    fn reads_a_dbgate_export() {
        let connections = [
            format!(r#"{{"engine":"mysql@dbgate-plugin-mysql","server":"db.example","port":"3307","user":"app","password":"{PASSWORD}","displayName":"Staging","connectionColor":"yellow","parent":"Work","useSshTunnel":true,"sshHost":"bastion","sshMode":"keyFile","sshLogin":"ec2","sshKeyfile":"/k.pem"}}"#),
            r#"{"engine":"postgres@dbgate-plugin-postgres","useDatabaseUrl":"1","databaseUrl":"postgres://u@h/neondb","defaultDatabase":"neondb?sslmode=require","displayName":"Neon","parent":"Work"}"#.into(),
            r#"{"engine":"mssql@dbgate-plugin-mssql","displayName":"Legacy"}"#.into(),
        ]
        .join("\n");
        let config = format!(r#"{{"group":"admin","key":"encryptionKey","value":"{ADMIN}"}}"#);
        let inc = parse(&dbgate_zip_bytes(&connections, &config)).unwrap();
        assert_eq!(inc.source, "DbGate");
        assert_eq!(inc.projects.len(), 1);
        let [mysql, pg] = &inc.connections[..] else { panic!("{:?}", inc.connections) };
        assert_eq!((mysql.engine, mysql.host.as_str(), mysql.port.as_str(), mysql.password.as_str()), (Engine::MySql, "db.example", "3307", "s3cret \"pw\""));
        assert!(mysql.ssh.enabled && mysql.ssh.auth == SshAuth::Key && mysql.ssh.key_file == "/k.pem");
        assert_eq!(mysql.color.as_deref(), Some("#e3c567"));
        assert!(pg.use_url && pg.database == "neondb" && pg.project == mysql.project);
        assert!(inc.notes.iter().any(|n| n.contains("Legacy")), "{:?}", inc.notes);

        // Without the zip's key, passwords are left out with a note.
        let inc = parse(connections.as_bytes()).unwrap();
        assert!(inc.connections[0].password.is_empty() && !inc.notes.is_empty());
    }

    #[test]
    fn merges_without_duplicates() {
        let mut data = Data::default();
        let ours = Data {
            projects: vec![Project { id: 7, name: "Work".into(), collapsed: false, color: None }],
            connections: vec![ConnConfig { id: 3, project: Some(7), name: "a".into(), ..Default::default() }],
            ..Default::default()
        };
        let inc = parse(&serde_json::to_vec(&ours).unwrap()).unwrap();
        assert_eq!(inc.source, "Nidoran");
        assert_eq!(merge(&mut data, &inc), (1, 0));
        assert_eq!(merge(&mut data, &inc), (0, 1));
        assert_eq!(data.projects.len(), 1);
        assert_eq!(data.connections[0].project, Some(data.projects[0].id));
        assert!(parse(b"hello").is_err());
    }
}
