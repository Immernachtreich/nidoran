//! "Preview changes" for an UPDATE or DELETE: run it inside a transaction on a connection
//! of its own, read the rows it touches before and after, then roll back. Nothing is kept:
//! the connection is closed afterwards too, which rolls back on the server even if the
//! ROLLBACK itself failed.
//!
//! Refused where rolling back can't be trusted or the rows can't be read back: MySQL
//! tables that aren't InnoDB, and multi-table forms (`UPDATE … FROM`, `DELETE … USING`,
//! joins, CTEs, `LIMIT`/`ORDER BY` on MySQL).

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    db::{quote_ident, quote_mysql, Engine, Pool, QuerySession, RunId, TableRef},
    sql::{tokenize_as, Kind},
};

/// Rows shown per preview; the counts are exact either way.
pub const PREVIEW_ROWS: usize = 200;
/// The whole preview (statement included) must finish in this time.
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum WriteKind {
    Update,
    Delete,
}

/// What a single-table UPDATE / DELETE writes to.
#[derive(Clone, PartialEq, Debug)]
pub struct WriteTarget {
    pub kind: WriteKind,
    pub table: TableRef,
    /// The statement's table text as written (with `ONLY` or an alias), reused in SELECTs
    /// so the WHERE clause reads the same.
    pub from_sql: String,
    /// The WHERE condition, without the keyword.
    pub where_sql: Option<String>,
}

fn unquote(text: &str) -> String {
    let inner = &text[1..text.len() - 1];
    match text.as_bytes()[0] {
        b'`' => inner.replace("``", "`"),
        _ => inner.replace("\"\"", "\""),
    }
}

/// Parse `sql` (one statement) into what it writes to, or say why it can't be previewed.
pub fn target(sql: &str, engine: Engine, database: &str) -> Result<WriteTarget, String> {
    let mysql = engine == Engine::MySql;
    let tokens: Vec<_> = tokenize_as(sql, mysql)
        .into_iter()
        .filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment))
        .collect();
    let text = |i: usize| &sql[tokens[i].start..tokens[i].end];
    let upper = |i: usize| text(i).to_ascii_uppercase();
    let word = |i: usize, w: &str| i < tokens.len() && matches!(tokens[i].kind, Kind::Keyword | Kind::Ident | Kind::Function | Kind::Type) && upper(i) == w;
    // Drop a trailing `;`.
    let end = match tokens.last() {
        Some(t) if &sql[t.start..t.end] == ";" => tokens.len() - 1,
        _ => tokens.len(),
    };
    if end == 0 {
        return Err("Nothing to preview".into());
    }
    let kind = match upper(0).as_str() {
        "UPDATE" => WriteKind::Update,
        "DELETE" => WriteKind::Delete,
        "WITH" => return Err("Statements starting with WITH can't be previewed".into()),
        _ => return Err("Only UPDATE and DELETE statements can be previewed".into()),
    };
    // Top-level keywords (outside brackets), by position.
    let mut depth = 0i32;
    let mut top: Vec<(usize, String)> = Vec::new();
    for (i, tok) in tokens.iter().enumerate().take(end) {
        let t = text(i);
        if t == "(" {
            depth += 1;
        } else if t == ")" {
            depth -= 1;
        } else if depth == 0 && matches!(tok.kind, Kind::Keyword | Kind::Ident | Kind::Function | Kind::Type) {
            top.push((i, upper(i)));
        }
    }
    let find = |w: &str, from: usize| top.iter().find(|(i, u)| *i >= from && u == w).map(|(i, _)| *i);

    // Where the table name starts.
    let mut i = 1;
    match kind {
        WriteKind::Update => {
            while word(i, "LOW_PRIORITY") || word(i, "IGNORE") || word(i, "ONLY") {
                i += 1;
            }
            if word(i, "OR") {
                return Err("UPDATE OR … can't be previewed".into());
            }
        }
        WriteKind::Delete => {
            while word(i, "LOW_PRIORITY") || word(i, "QUICK") || word(i, "IGNORE") {
                i += 1;
            }
            if !word(i, "FROM") {
                return Err("Multi-table DELETE can't be previewed".into());
            }
            i += 1;
            if word(i, "ONLY") {
                i += 1;
            }
        }
    }
    let from_start = match kind {
        // `ONLY` belongs with the table in a SELECT too.
        WriteKind::Update | WriteKind::Delete if i > 0 && word(i - 1, "ONLY") => tokens[i - 1].start,
        _ => tokens.get(i).map(|t| t.start).ok_or("No table found")?,
    };
    // The (possibly qualified) name.
    let mut parts = Vec::new();
    while let Some(t) = tokens.get(i) {
        match t.kind {
            Kind::Quoted => parts.push(unquote(text(i))),
            Kind::Ident | Kind::Keyword | Kind::Function | Kind::Type => parts.push(text(i).to_string()),
            _ => return Err("No table found".into()),
        }
        i += 1;
        if tokens.get(i).is_some_and(|_| text(i) == ".") {
            i += 1;
        } else {
            break;
        }
    }
    if parts.is_empty() || parts.len() > 3 {
        return Err("No table found".into());
    }
    let (set_at, where_at) = (find("SET", i), find("WHERE", i));
    // The table text runs to SET (UPDATE) or WHERE / the end (DELETE): name plus any alias.
    let from_end = match kind {
        WriteKind::Update => set_at.ok_or("UPDATE without SET")?,
        WriteKind::Delete => where_at.unwrap_or(end),
    };
    let alias_tokens = from_end - i;
    if alias_tokens > 2 || (alias_tokens == 2 && !word(i, "AS")) {
        return Err("Statements with joins can't be previewed".into());
    }
    if from_end > 0 && tokens[..from_end].iter().any(|t| &sql[t.start..t.end] == ",") {
        return Err("Multi-table statements can't be previewed".into());
    }
    let from_sql = sql[from_start..tokens[from_end - 1].end].to_string();
    for (w, why) in [
        ("FROM", "UPDATE … FROM can't be previewed"),
        ("USING", "DELETE … USING can't be previewed"),
        ("JOIN", "Statements with joins can't be previewed"),
    ] {
        let from = if w == "FROM" { set_at.unwrap_or(end) } else { i };
        if (kind == WriteKind::Update || w != "FROM") && find(w, from).is_some_and(|p| p < end) {
            return Err(why.into());
        }
    }
    // Where the condition ends.
    let mut cond_end = end;
    for w in ["RETURNING", "ORDER", "LIMIT"] {
        if let Some(p) = where_at.map_or(find(w, from_end), |wa| find(w, wa)) {
            if w != "RETURNING" {
                return Err(format!("Statements with {w} can't be previewed: it changes which rows are hit"));
            }
            cond_end = cond_end.min(p);
        }
    }
    let where_sql = where_at.map(|wa| {
        let (a, b) = (tokens[wa + 1..cond_end].first(), tokens[wa + 1..cond_end].last());
        match (a, b) {
            (Some(a), Some(b)) => sql[a.start..b.end].to_string(),
            _ => String::new(),
        }
    });
    if where_sql.as_deref() == Some("") {
        return Err("WHERE without a condition".into());
    }
    let name = parts.last().cloned().unwrap_or_default();
    let qualifier = (parts.len() >= 2).then(|| parts[parts.len() - 2].clone());
    let table = match engine {
        Engine::MySql => TableRef {
            database: qualifier.clone().unwrap_or_else(|| database.to_string()),
            schema: None,
            display: name.clone(),
            name,
        },
        _ => TableRef { database: database.to_string(), schema: qualifier, display: name.clone(), name },
    };
    Ok(WriteTarget { kind, table, from_sql, where_sql })
}

/// One row before and after (None: not there).
pub type RowPair = (Option<Vec<Option<String>>>, Option<Vec<Option<String>>>);

#[derive(Clone, PartialEq, Debug)]
pub struct WritePreview {
    pub kind: WriteKind,
    pub table: String,
    pub columns: Vec<String>,
    /// Rows the WHERE matches, and rows the statement reported changing.
    pub matched: u64,
    pub affected: u64,
    /// Up to [`PREVIEW_ROWS`] rows. For updates without a primary key, only before.
    pub rows: Vec<RowPair>,
    /// Whether rows were paired by primary key (updates show their after values).
    pub keyed: bool,
}

/// Run the preview for statement `sql` on `database`. Always rolled back.
pub async fn preview(pool: &Pool, database: &str, sql: &str) -> Result<WritePreview, String> {
    let engine = pool.engine();
    let t = target(sql, engine, database)?;
    let session = QuerySession::default();
    let result = tokio::time::timeout(TIMEOUT, run(pool, &session, database, sql, &t, engine)).await;
    // Rolled back explicitly when possible; dropping the session closes its connection,
    // which rolls back on the server in any case.
    let _ = tokio::time::timeout(Duration::from_secs(5), pool.run_session(&session, database, "ROLLBACK", &RunId::default(), 1, false)).await;
    drop(session);
    match result {
        Ok(r) => r,
        Err(_) => Err(format!("The preview took longer than {}s and was stopped (nothing was changed)", TIMEOUT.as_secs())),
    }
}

async fn run(pool: &Pool, session: &QuerySession, database: &str, sql: &str, t: &WriteTarget, engine: Engine) -> Result<WritePreview, String> {
    let id = RunId::default();
    let q = |text: String, limit: usize| {
        let id = id.clone();
        async move { pool.run_session(session, database, &text, &id, limit, false).await.map_err(|e| e.message) }
    };
    let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
    if engine == Engine::MySql {
        let lit = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"));
        let out = q(
            format!(
                "SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {}",
                lit(&t.table.database),
                lit(&t.table.name)
            ),
            1,
        )
        .await?;
        let storage = out.rows.first().and_then(|r| r.first().cloned().flatten()).unwrap_or_default();
        if !storage.eq_ignore_ascii_case("InnoDB") {
            return Err(format!(
                "Can't preview: {} uses the {} storage engine, which can't roll back, so a preview would really change it",
                t.table.name,
                if storage.is_empty() { "unknown" } else { &storage }
            ));
        }
    }
    let pk: Vec<String> = pool.structure(&t.table).await.map(|s| s.primary_key).unwrap_or_default();
    let filter = t.where_sql.as_ref().map_or(String::new(), |w| format!(" WHERE {w}"));

    q(if engine == Engine::MySql { "START TRANSACTION".into() } else { "BEGIN".into() }, 1).await?;
    let matched: u64 = q(format!("SELECT count(*) FROM {}{filter}", t.from_sql), 1)
        .await?
        .rows
        .first()
        .and_then(|r| r.first().cloned().flatten())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let before = q(format!("SELECT * FROM {}{filter}", t.from_sql), PREVIEW_ROWS).await?;
    let affected = q(sql.trim().trim_end_matches(';').to_string(), 1).await?.affected;

    let key_idx: Option<Vec<usize>> =
        (!pk.is_empty()).then(|| pk.iter().map(|k| before.columns.iter().position(|c| c == k)).collect::<Option<Vec<_>>>()).flatten();
    let mut rows: Vec<RowPair> = before.rows.iter().cloned().map(|r| (Some(r), None)).collect();
    if t.kind == WriteKind::Update {
        if let Some(idx) = &key_idx {
            // Read the same rows back by key, compared as text.
            let cast = |c: &str| match engine {
                Engine::Postgres => format!("CAST({} AS text)", quote(c)),
                Engine::MySql => format!("CAST({} AS CHAR)", quote(c)),
                _ => format!("CAST({} AS TEXT)", quote(c)),
            };
            let lit = |v: &str| match engine {
                Engine::MySql => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
                _ => format!("'{}'", v.replace('\'', "''")),
            };
            let conds: Vec<String> = before
                .rows
                .iter()
                .filter_map(|r| {
                    let parts: Option<Vec<String>> =
                        idx.iter().zip(&pk).map(|(&i, k)| r[i].as_deref().map(|v| format!("{} = {}", cast(k), lit(v)))).collect();
                    parts.map(|p| format!("({})", p.join(" AND ")))
                })
                .collect();
            if !conds.is_empty() {
                let after = q(format!("SELECT * FROM {} WHERE {}", t.from_sql, conds.join(" OR ")), PREVIEW_ROWS * 2).await?;
                let key = |r: &Vec<Option<String>>| idx.iter().map(|&i| r[i].clone()).collect::<Vec<_>>();
                for pair in rows.iter_mut() {
                    let k = pair.0.as_ref().map(key);
                    pair.1 = after.rows.iter().find(|r| Some(key(r)) == k).cloned();
                }
            }
        }
    }
    Ok(WritePreview {
        kind: t.kind,
        table: t.table.name.clone(),
        columns: before.columns,
        matched,
        affected,
        rows,
        keyed: key_idx.is_some(),
    })
}

/// The preview, as a dialog: counts, then the rows (changed cells marked), then Run / Cancel.
#[component]
pub fn PreviewDialog(
    preview: Option<Result<WritePreview, String>>,
    on_run: EventHandler<()>,
    on_close: EventHandler<()>,
) -> Element {
    let ready = matches!(preview, Some(Ok(_)));
    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal write-preview",
            role: "dialog",
            aria_label: "Preview changes",
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Preview changes" }
                button { class: "icon-btn", title: "Close", onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            match preview {
                None => rsx! {
                    div { class: "table-note",
                        Icon { class: "spin", icon: LdLoaderCircle }
                        "Running it in a transaction that will be rolled back…"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { class: "pre-wrap", "{e}" }
                    }
                },
                Some(Ok(p)) => {
                    let verb = if p.kind == WriteKind::Update { "change" } else { "delete" };
                    let shown = p.rows.len();
                    let rows_word = if p.affected == 1 { "row" } else { "rows" };
                    let changed_cols = |b: &Option<Vec<Option<String>>>, a: &Option<Vec<Option<String>>>, i: usize| match (b, a) {
                        (Some(b), Some(a)) => b.get(i) != a.get(i),
                        _ => false,
                    };
                    rsx! {
                        p { class: "preview-summary",
                            "This would {verb} "
                            strong { "{p.affected}" }
                            " {rows_word} in "
                            strong { "{p.table}" }
                            " ({p.matched} matched). Nothing has been changed yet."
                        }
                        if p.kind == WriteKind::Update && !p.keyed {
                            p { class: "hint", "The table has no primary key, so only the rows as they are now are shown." }
                        }
                        if (shown as u64) < p.matched {
                            p { class: "hint", "Showing the first {shown}." }
                        }
                        div { class: "grid-wrap preview-grid",
                            table { class: "grid",
                                thead {
                                    tr {
                                        for c in p.columns.iter() {
                                            th { "{c}" }
                                        }
                                    }
                                }
                                tbody {
                                    for (n, (before, after)) in p.rows.iter().enumerate() {
                                        tr {
                                            key: "{n}",
                                            class: if p.kind == WriteKind::Delete { "deleted" },
                                            for i in 0..p.columns.len() {
                                                {
                                                    let old = before.as_ref().and_then(|r| r.get(i).cloned().flatten());
                                                    let new = after.as_ref().and_then(|r| r.get(i).cloned().flatten());
                                                    let changed = changed_cols(before, after, i);
                                                    rsx! {
                                                        td { class: if changed { "preview-changed" },
                                                            if changed {
                                                                span { class: "preview-old", {old.clone().unwrap_or_else(|| "NULL".into())} }
                                                                span { class: "preview-new", {new.unwrap_or_else(|| "NULL".into())} }
                                                            } else {
                                                                {old.unwrap_or_else(|| "NULL".into())}
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "actions",
                button { class: "btn", onclick: move |_| on_close.call(()), "Cancel" }
                button {
                    class: "btn btn-danger",
                    disabled: !ready,
                    onclick: move |_| on_run.call(()),
                    "Run it for real"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(sql: &str, engine: Engine) -> Result<WriteTarget, String> {
        target(sql, engine, "app")
    }

    #[test]
    fn finds_the_table_and_condition() {
        let u = t("UPDATE public.users SET name = 'x' WHERE id = 3;", Engine::Postgres).unwrap();
        assert_eq!(u.kind, WriteKind::Update);
        assert_eq!((u.table.schema.as_deref(), u.table.name.as_str()), (Some("public"), "users"));
        assert_eq!(u.from_sql, "public.users");
        assert_eq!(u.where_sql.as_deref(), Some("id = 3"));

        let d = t("delete from `shop`.`order` where total > (select 1) returning id", Engine::MySql).unwrap();
        assert_eq!((d.table.database.as_str(), d.table.name.as_str()), ("shop", "order"));
        assert_eq!(d.where_sql.as_deref(), Some("total > (select 1)"));

        let a = t("UPDATE users u SET name = 'x' WHERE u.id = 1", Engine::Postgres).unwrap();
        assert_eq!(a.from_sql, "users u");
        let o = t("UPDATE ONLY users SET a = 1", Engine::Postgres).unwrap();
        assert_eq!((o.from_sql.as_str(), o.where_sql), ("ONLY users", None));
        assert_eq!(t(r#"DELETE FROM "My ""T""""#, Engine::Postgres).unwrap().table.name, r#"My "T""#);
    }

    #[test]
    fn refuses_what_it_cannot_read_back() {
        for sql in [
            "UPDATE a SET x = b.y FROM b WHERE a.id = b.id",
            "DELETE FROM a USING b WHERE a.id = b.id",
            "UPDATE a JOIN b ON a.id = b.id SET a.x = 1",
            "UPDATE a, b SET a.x = 1",
            "DELETE a FROM a JOIN b ON a.id = b.id",
            "UPDATE t SET x = 1 ORDER BY id LIMIT 3",
            "WITH c AS (SELECT 1) UPDATE t SET x = 1",
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET x = 1 WHERE",
        ] {
            assert!(t(sql, Engine::MySql).is_err(), "{sql}");
        }
        // A subquery's FROM / ORDER BY doesn't count.
        assert!(t("UPDATE t SET x = (SELECT max(y) FROM s ORDER BY 1) WHERE id IN (SELECT id FROM s)", Engine::Postgres).is_ok());
    }

    #[tokio::test]
    async fn previews_on_sqlite_and_changes_nothing() {
        // A file, not :memory:: the preview runs on a connection of its own.
        let path = std::env::temp_dir().join(format!("nidoran-preview-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c');")
            .await
            .unwrap();
        let p = preview(&pool, "main", "UPDATE t SET name = upper(name) WHERE id >= 2").await.unwrap();
        assert_eq!((p.matched, p.affected, p.keyed), (2, 2, true));
        assert_eq!(p.rows[0].0.as_ref().unwrap()[1].as_deref(), Some("b"));
        assert_eq!(p.rows[0].1.as_ref().unwrap()[1].as_deref(), Some("B"));
        let d = preview(&pool, "main", "DELETE FROM t WHERE id = 1").await.unwrap();
        assert_eq!((d.matched, d.affected, d.rows.len()), (1, 1, 1));
        let out = pool.run("main", "SELECT group_concat(name) FROM t").await.unwrap();
        assert_eq!(out.rows[0][0].as_deref(), Some("a,b,c"), "rolled back");
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    /// Runs against the servers in CLAUDE.md (NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL).
    #[tokio::test]
    #[ignore = "needs NIDORAN_TEST_PG / NIDORAN_TEST_MYSQL"]
    async fn previews_on_real_servers() {
        for (var, db) in [("NIDORAN_TEST_PG", "postgres"), ("NIDORAN_TEST_MYSQL", "shop")] {
            let Ok(url) = std::env::var(var) else { continue };
            let c = crate::db::ConnConfig { use_url: true, url, ..Default::default() };
            let (pool, _, _) = crate::db::connect(&c).await.unwrap();
            let _ = pool.run(db, "DROP TABLE IF EXISTS preview_t").await;
            pool.run(db, "CREATE TABLE preview_t (id INT PRIMARY KEY, name VARCHAR(20))").await.unwrap();
            pool.run(db, "INSERT INTO preview_t VALUES (1, 'a'), (2, 'b'), (3, 'c')").await.unwrap();
            let p = preview(&pool, db, "UPDATE preview_t SET name = 'z' WHERE id <> 2").await.unwrap();
            assert_eq!((p.matched, p.affected, p.keyed), (2, 2, true), "{var}");
            assert!(p.rows.iter().all(|(_, a)| a.as_ref().unwrap()[1].as_deref() == Some("z")), "{var}: {:?}", p.rows);
            let d = preview(&pool, db, "DELETE FROM preview_t").await.unwrap();
            assert_eq!(d.affected, 3, "{var}");
            let out = pool.run(db, "SELECT name FROM preview_t ORDER BY id").await.unwrap();
            assert_eq!(out.rows, vec![vec![Some("a".into())], vec![Some("b".into())], vec![Some("c".into())]], "{var}: rolled back");
            pool.run(db, "DROP TABLE preview_t").await.unwrap();
            if var == "NIDORAN_TEST_MYSQL" {
                // MyISAM can't roll back: refused, and untouched.
                pool.run(db, "CREATE TABLE preview_m (id INT PRIMARY KEY, n INT) ENGINE=MyISAM").await.unwrap();
                pool.run(db, "INSERT INTO preview_m VALUES (1, 1)").await.unwrap();
                let e = preview(&pool, db, "UPDATE preview_m SET n = 2").await.unwrap_err();
                assert!(e.contains("MyISAM"), "{e}");
                let out = pool.run(db, "SELECT n FROM preview_m").await.unwrap();
                assert_eq!(out.rows[0][0].as_deref(), Some("1"));
                pool.run(db, "DROP TABLE preview_m").await.unwrap();
            }
            pool.close().await;
        }
    }
}
