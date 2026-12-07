//! Schema documentation: every table (and view) of a database with its columns, keys,
//! indexes, foreign keys, the tables that refer to it and comments, written as Markdown
//! or as one self-contained HTML page.

use std::path::PathBuf;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdBookOpen, LdCircleAlert, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    app::AppState,
    db::{ObjectKind, Pool},
    structure::Structure,
};

/// A table or view and what was read about it.
#[derive(Clone, PartialEq, Debug)]
pub struct DocTable {
    /// As the sidebar shows it (schema-qualified outside Postgres's `public`).
    pub name: String,
    pub view: bool,
    /// e.g. "1,000 rows, 16 kB"
    pub detail: String,
    pub structure: Result<Structure, String>,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Doc {
    pub database: String,
    /// Engine and version, e.g. "PostgreSQL 17.2 …"
    pub server: String,
    /// "2026-12-04 10:12:00 UTC"
    pub generated: String,
    pub tables: Vec<DocTable>,
    /// Routines, triggers and events: (kind label, name).
    pub others: Vec<(&'static str, String)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Markdown,
    Html,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Format::Markdown => "md",
            Format::Html => "html",
        }
    }
}

/// Read the structure of every table (and, with `views`, every view) of `database`.
/// `progress` gets (done, total) after each.
pub async fn collect(pool: &Pool, database: &str, server: &str, views: bool, mut progress: impl FnMut(usize, usize)) -> Result<Doc, String> {
    let objects = pool.objects(database).await?;
    let wanted: Vec<_> =
        objects.iter().filter(|o| o.kind == ObjectKind::Table || (views && o.kind == ObjectKind::View)).collect();
    let mut tables = Vec::new();
    for (i, o) in wanted.iter().enumerate() {
        let structure = pool.structure(&o.table_ref(database)).await;
        tables.push(DocTable { name: o.name.clone(), view: o.kind == ObjectKind::View, detail: o.detail.clone(), structure });
        progress(i + 1, wanted.len());
    }
    let others = objects
        .iter()
        .filter(|o| !matches!(o.kind, ObjectKind::Table | ObjectKind::View))
        .map(|o| (singular(o.kind), o.name.clone()))
        .collect();
    let generated = format!("{} UTC", crate::querylog::utc(crate::querylog::now()));
    Ok(Doc { database: database.into(), server: server.into(), generated, tables, others })
}

fn singular(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "Table",
        ObjectKind::View => "View",
        ObjectKind::Procedure => "Procedure",
        ObjectKind::Function => "Function",
        ObjectKind::Trigger => "Trigger",
        ObjectKind::Event => "Event",
    }
}

/// Anchor id for a table heading.
fn anchor(name: &str) -> String {
    let s: String = name.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    format!("t-{s}")
}

/// Tables whose foreign keys point at `name`: (table, its columns).
fn referenced_by<'a>(doc: &'a Doc, name: &str) -> Vec<(&'a str, String)> {
    let mut out = Vec::new();
    for t in &doc.tables {
        let Ok(s) = &t.structure else { continue };
        for fk in s.foreign_keys.iter().filter(|fk| fk.ref_table == name) {
            out.push((t.name.as_str(), fk.columns.join(", ")));
        }
    }
    out
}

/// One row of a column table: name, type, nullable, default, key, comment.
fn column_rows(s: &Structure) -> Vec<[String; 6]> {
    s.columns
        .iter()
        .map(|c| {
            let mut key = Vec::new();
            if s.primary_key.contains(&c.name) {
                key.push("PK".to_string());
            }
            for fk in s.foreign_keys.iter().filter(|fk| fk.columns.contains(&c.name)) {
                let i = fk.columns.iter().position(|x| x == &c.name).unwrap_or(0);
                key.push(format!("FK → {}.{}", fk.ref_table, fk.ref_columns.get(i).cloned().unwrap_or_default()));
            }
            if s.uniques.iter().any(|u| u.columns == [c.name.clone()]) {
                key.push("unique".into());
            }
            let default = if !c.computed.is_empty() {
                format!("generated: {}", c.computed)
            } else if c.auto_increment {
                "auto increment".into()
            } else {
                c.default.clone()
            };
            [c.name.clone(), c.data_type.clone(), if c.nullable { "yes".into() } else { "no".into() }, default, key.join(", "), c.comment.clone()]
        })
        .collect()
}

const HEADERS: [&str; 6] = ["Column", "Type", "Null", "Default", "Key", "Comment"];

fn md_cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

pub fn markdown(doc: &Doc) -> String {
    let mut out = format!("# Database `{}`\n\n", doc.database);
    let views = doc.tables.iter().filter(|t| t.view).count();
    out += &format!(
        "{} · {} tables{} · generated by Nidoran on {}\n\n",
        doc.server,
        doc.tables.len() - views,
        if views > 0 { format!(", {views} views") } else { String::new() },
        doc.generated
    );
    out += "## Contents\n\n";
    for t in &doc.tables {
        out += &format!("- [{}](#{}){}\n", t.name, anchor(&t.name), if t.view { " (view)" } else { "" });
    }
    for t in &doc.tables {
        out += &format!("\n<a id=\"{}\"></a>\n\n## {}{}\n\n", anchor(&t.name), t.name, if t.view { " (view)" } else { "" });
        if !t.detail.is_empty() {
            out += &format!("_{}_\n\n", t.detail);
        }
        let s = match &t.structure {
            Ok(s) => s,
            Err(e) => {
                out += &format!("Couldn't read its structure: {e}\n");
                continue;
            }
        };
        if !s.comment.is_empty() {
            out += &format!("{}\n\n", s.comment);
        }
        out += &format!("| {} |\n|{}\n", HEADERS.join(" | "), "---|".repeat(HEADERS.len()));
        for row in column_rows(s) {
            let cells: Vec<String> = row.iter().enumerate().map(|(i, c)| if i == 0 && !c.is_empty() { format!("`{}`", md_cell(c)) } else { md_cell(c) }).collect();
            out += &format!("| {} |\n", cells.join(" | "));
        }
        if !s.indexes.is_empty() || !s.uniques.is_empty() {
            out += "\n**Indexes**\n\n";
            for ix in s.uniques.iter().chain(&s.indexes) {
                out += &format!("- `{}` ({}){}\n", ix.name, ix.columns.join(", "), if ix.unique { ", unique" } else { "" });
            }
        }
        if !s.foreign_keys.is_empty() {
            out += "\n**Foreign keys**\n\n";
            for fk in &s.foreign_keys {
                out += &format!(
                    "- ({}) → [{}](#{}) ({}), on update {}, on delete {}\n",
                    fk.columns.join(", "),
                    fk.ref_table,
                    anchor(&fk.ref_table),
                    fk.ref_columns.join(", "),
                    fk.on_update,
                    fk.on_delete
                );
            }
        }
        let refs = referenced_by(doc, &t.name);
        if !refs.is_empty() {
            out += "\n**Referenced by**\n\n";
            for (table, cols) in refs {
                out += &format!("- [{table}](#{}) ({cols})\n", anchor(table));
            }
        }
    }
    if !doc.others.is_empty() {
        out += "\n## Other objects\n\n";
        for (kind, name) in &doc.others {
            out += &format!("- {kind} `{name}`\n");
        }
    }
    out
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn html(doc: &Doc) -> String {
    let mut body = String::new();
    let views = doc.tables.iter().filter(|t| t.view).count();
    body += &format!("<h1>Database <code>{}</code></h1>\n", esc(&doc.database));
    body += &format!(
        "<p class=\"meta\">{} · {} tables{} · generated by Nidoran on {}</p>\n",
        esc(&doc.server),
        doc.tables.len() - views,
        if views > 0 { format!(", {views} views") } else { String::new() },
        esc(&doc.generated)
    );
    body += "<nav><h2>Contents</h2><ul>\n";
    for t in &doc.tables {
        body += &format!("<li><a href=\"#{}\">{}</a>{}</li>\n", anchor(&t.name), esc(&t.name), if t.view { " <span class=\"tag\">view</span>" } else { "" });
    }
    body += "</ul></nav>\n";
    for t in &doc.tables {
        body += &format!("<section id=\"{}\">\n<h2>{}{}</h2>\n", anchor(&t.name), esc(&t.name), if t.view { " <span class=\"tag\">view</span>" } else { "" });
        if !t.detail.is_empty() {
            body += &format!("<p class=\"meta\">{}</p>\n", esc(&t.detail));
        }
        let s = match &t.structure {
            Ok(s) => s,
            Err(e) => {
                body += &format!("<p class=\"err\">Couldn't read its structure: {}</p></section>\n", esc(e));
                continue;
            }
        };
        if !s.comment.is_empty() {
            body += &format!("<p>{}</p>\n", esc(&s.comment));
        }
        body += "<table><thead><tr>";
        for h in HEADERS {
            body += &format!("<th>{h}</th>");
        }
        body += "</tr></thead><tbody>\n";
        for row in column_rows(s) {
            body += "<tr>";
            for (i, c) in row.iter().enumerate() {
                if i == 0 {
                    body += &format!("<td><code>{}</code></td>", esc(c));
                } else {
                    body += &format!("<td>{}</td>", esc(c));
                }
            }
            body += "</tr>\n";
        }
        body += "</tbody></table>\n";
        if !s.indexes.is_empty() || !s.uniques.is_empty() {
            body += "<h3>Indexes</h3><ul>\n";
            for ix in s.uniques.iter().chain(&s.indexes) {
                body += &format!("<li><code>{}</code> ({}){}</li>\n", esc(&ix.name), esc(&ix.columns.join(", ")), if ix.unique { ", unique" } else { "" });
            }
            body += "</ul>\n";
        }
        if !s.foreign_keys.is_empty() {
            body += "<h3>Foreign keys</h3><ul>\n";
            for fk in &s.foreign_keys {
                body += &format!(
                    "<li>({}) → <a href=\"#{}\">{}</a> ({}), on update {}, on delete {}</li>\n",
                    esc(&fk.columns.join(", ")),
                    anchor(&fk.ref_table),
                    esc(&fk.ref_table),
                    esc(&fk.ref_columns.join(", ")),
                    esc(&fk.on_update),
                    esc(&fk.on_delete)
                );
            }
            body += "</ul>\n";
        }
        let refs = referenced_by(doc, &t.name);
        if !refs.is_empty() {
            body += "<h3>Referenced by</h3><ul>\n";
            for (table, cols) in refs {
                body += &format!("<li><a href=\"#{}\">{}</a> ({})</li>\n", anchor(table), esc(table), esc(&cols));
            }
            body += "</ul>\n";
        }
        body += "</section>\n";
    }
    if !doc.others.is_empty() {
        body += "<section><h2>Other objects</h2><ul>\n";
        for (kind, name) in &doc.others {
            body += &format!("<li>{kind} <code>{}</code></li>\n", esc(name));
        }
        body += "</ul></section>\n";
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{} · schema</title><style>{STYLE}</style></head>\n<body><main>\n{body}</main></body></html>\n",
        esc(&doc.database)
    )
}

/// Readable in light and dark, printable, no outside resources.
const STYLE: &str = "\
:root{color-scheme:light dark;--fg:#1d1d24;--muted:#6b6b78;--line:#d9d9e0;--head:#f3f3f6;--accent:#b5475a}\
@media (prefers-color-scheme:dark){:root{--fg:#e6e6ea;--muted:#9a9aa6;--line:#33333d;--head:#1c1c23;--accent:#e98a92}}\
body{margin:0;font:14px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif;color:var(--fg)}\
main{max-width:1100px;margin:0 auto;padding:32px 24px 64px}\
h1{font-size:24px;margin:0 0 4px}h2{font-size:18px;margin:36px 0 6px}h3{font-size:14px;margin:18px 0 4px}\
.meta{color:var(--muted);margin:0 0 12px}.err{color:var(--accent)}\
a{color:var(--accent);text-decoration:none}a:hover{text-decoration:underline}\
code{font:12.5px ui-monospace,'JetBrains Mono',monospace}\
table{border-collapse:collapse;width:100%;font-size:13px}th,td{border:1px solid var(--line);padding:5px 8px;text-align:left;vertical-align:top}\
th{background:var(--head);font-weight:600}\
.tag{font-size:11px;color:var(--muted);border:1px solid var(--line);border-radius:4px;padding:0 4px;font-weight:400}\
nav ul{columns:3 220px;padding-left:18px}section{break-inside:avoid-page}";

#[cfg(feature = "desktop")]
async fn save_path(name: &str, format: Format) -> Option<PathBuf> {
    let (label, ext) = match format {
        Format::Markdown => ("Markdown", "md"),
        Format::Html => ("HTML", "html"),
    };
    rfd::AsyncFileDialog::new()
        .set_title("Save schema docs")
        .set_file_name(name)
        .add_filter(label, &[ext])
        .save_file()
        .await
        .map(|f| f.path().to_path_buf())
}

#[cfg(not(feature = "desktop"))]
async fn save_path(name: &str, _: Format) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("nidoran-exports");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

#[component]
pub fn SchemaDocDialog(conn: u64, database: String, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut format = use_signal(|| Format::Html);
    let mut views = use_signal(|| true);
    let progress = use_signal(|| None::<(usize, usize)>);
    let result = use_signal(|| None::<Result<PathBuf, String>>);
    let running = progress().is_some();
    let db = use_signal(|| database.clone());

    let export = move |_| {
        let (mut progress, mut result) = (progress, result);
        let Some((pool, server)) = state.sessions.peek().get(&conn).and_then(|s| Some((s.sql()?, s.version.clone()))) else { return };
        let database = db.peek().clone();
        let (fmt, with_views) = (*format.peek(), *views.peek());
        result.set(None);
        spawn(async move {
            let name = format!("{database}-schema.{}", fmt.extension());
            let Some(path) = save_path(&name, fmt).await else { return };
            progress.set(Some((0, 0)));
            let doc = collect(&pool, &database, &server, with_views, |done, total| progress.set(Some((done, total)))).await;
            progress.set(None);
            result.set(Some(doc.and_then(|doc| {
                let text = if fmt == Format::Html { html(&doc) } else { markdown(&doc) };
                std::fs::write(&path, text).map_err(|e| e.to_string())?;
                Ok(path)
            })));
        });
    };

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| {
                if !running {
                    on_close.call(());
                }
            },
        }
        div {
            class: "modal schemadoc",
            role: "dialog",
            aria_label: "Schema docs",
            tabindex: -1,
            onkeydown: move |e| {
                if e.key() == Key::Escape && !running {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                Icon { icon: LdBookOpen }
                span { class: "modal-title", "Schema docs for {database}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    disabled: running,
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            p { class: "hint",
                "Every table with its columns, keys, indexes, foreign keys, the tables that refer to it, and comments."
            }
            div { class: "prefs-row",
                span { class: "section-label", "Format" }
                div { class: "segmented",
                    button {
                        class: if format() == Format::Html { "seg active" } else { "seg" },
                        onclick: move |_| format.set(Format::Html),
                        "HTML page"
                    }
                    button {
                        class: if format() == Format::Markdown { "seg active" } else { "seg" },
                        onclick: move |_| format.set(Format::Markdown),
                        "Markdown"
                    }
                }
            }
            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: views(),
                    onchange: move |e| views.set(e.checked()),
                }
                "Include views"
            }
            if let Some((done, total)) = progress() {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    if total == 0 {
                        "Listing tables…"
                    } else {
                        "Reading table {done} of {total}…"
                    }
                }
            }
            match result() {
                Some(Ok(path)) => rsx! {
                    div { class: "alert ok",
                        span { "Saved to {path.display()}" }
                        if format() == Format::Html {
                            button {
                                class: "btn",
                                onclick: move |_| {
                                    let _ = webbrowser::open(&path.display().to_string());
                                },
                                "Open"
                            }
                        }
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                None => rsx! {},
            }
            div { class: "actions",
                button {
                    class: "btn",
                    disabled: running,
                    onclick: move |_| on_close.call(()),
                    "Close"
                }
                button {
                    class: "btn btn-primary",
                    disabled: running,
                    onclick: export,
                    Icon { icon: LdBookOpen }
                    "Export…"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn documents_a_sqlite_schema() {
        let path = std::env::temp_dir().join(format!("nidoran-doc-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: crate::db::Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        pool.run(
            "main",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, note TEXT DEFAULT 'a|b'); \
             CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users (id) ON DELETE CASCADE); \
             CREATE INDEX orders_user ON orders (user_id); \
             CREATE VIEW emails AS SELECT email FROM users",
        )
        .await
        .unwrap();
        let mut steps = Vec::new();
        let doc = collect(&pool, "main", "SQLite 3", true, |d, t| steps.push((d, t))).await.unwrap();
        assert_eq!(steps.last(), Some(&(3, 3)));
        let md = markdown(&doc);
        assert!(md.contains("| `id` | INTEGER | yes |  | PK |  |"), "{md}");
        assert!(md.contains("| `user_id` | INTEGER | yes |  | FK → users.id |  |"), "{md}");
        assert!(md.contains("'a\\|b'"), "pipes are escaped");
        assert!(md.contains("- `orders_user` (user_id)"));
        assert!(md.contains("**Referenced by**\n\n- [orders](#t-orders) (user_id)"), "{md}");
        assert!(md.contains("## emails (view)"));
        let page = html(&doc);
        assert!(page.starts_with("<!DOCTYPE html>"));
        assert!(page.contains("<section id=\"t-users\">"));
        assert!(page.contains("on delete CASCADE"));
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
