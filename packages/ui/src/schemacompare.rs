//! Comparing tables between two databases (possibly on different connections) of the same
//! engine, and the statements that make the target's tables match the source's: CREATE for
//! tables only in the source, ALTER for tables that differ, DROP for tables only in the target.

use std::collections::HashSet;

use crate::{
    db::{quote_ident, quote_mysql, Engine, Pool, TableRef},
    structure::{column_sql, pg_relation, q, relation, string_literal, ColumnDef, ForeignKey, Index, Structure},
};

/// When a statement runs: phases run in this order across all tables, so foreign keys
/// are dropped before what they point at changes, and added once it all exists.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Phase {
    DropForeignKeys,
    DropIndexes,
    Create,
    Alter,
    AddIndexes,
    AddForeignKeys,
    Drop,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Create,
    Alter,
    Drop,
    Same,
}

impl Change {
    pub fn label(self) -> &'static str {
        match self {
            Self::Create => "Create",
            Self::Alter => "Alter",
            Self::Drop => "Drop",
            Self::Same => "Identical",
        }
    }
}

/// What to do to one table in the target.
#[derive(Clone, PartialEq, Debug)]
pub struct TablePlan {
    /// As the sidebar shows it, e.g. `billing.invoices`.
    pub name: String,
    pub change: Change,
    /// Short descriptions of the differences, e.g. "+2 columns".
    pub summary: Vec<String>,
    pub statements: Vec<(Phase, String)>,
    /// Differences that aren't changed automatically.
    pub notes: Vec<String>,
    /// Why the table can't be synced (e.g. SQLite can't alter a column).
    pub error: Option<String>,
    /// Tables this one's foreign keys point at, so new tables are created after them.
    pub depends: Vec<String>,
}

impl TablePlan {
    fn new(name: &str, change: Change) -> Self {
        Self { name: name.into(), change, summary: Vec::new(), statements: Vec::new(), notes: Vec::new(), error: None, depends: Vec::new() }
    }
}

fn same_name(engine: Engine, a: &str, b: &str) -> bool {
    // Postgres names are case-sensitive; MySQL's and SQLite's column names aren't.
    if engine == Engine::Postgres { a == b } else { a.eq_ignore_ascii_case(b) }
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// A table only in the source. `ddl`: the source server's own CREATE statements (MySQL,
/// SQLite); Postgres has none, so its CREATE is built from `source`.
pub fn plan_create(engine: Engine, target: &TableRef, source: &Structure, ddl: Option<Vec<String>>) -> TablePlan {
    let mut plan = TablePlan::new(&target.display, Change::Create);
    plan.summary.push(plural(source.columns.len(), "column"));
    plan.depends = source.foreign_keys.iter().map(|fk| fk.ref_table.clone()).filter(|t| *t != target.display).collect();
    match ddl {
        Some(statements) => plan.statements.extend(statements.into_iter().map(|s| (Phase::Create, s))),
        None => {
            let t = relation(target, engine);
            let mut parts: Vec<String> = source.columns.iter().map(|c| format!("  {}", pg_column(c))).collect();
            if !source.primary_key.is_empty() {
                parts.push(format!("  PRIMARY KEY ({})", cols(engine, &source.primary_key)));
            }
            for u in &source.uniques {
                parts.push(format!("  CONSTRAINT {} UNIQUE ({})", q(&u.name, engine), cols(engine, &u.columns)));
            }
            plan.statements.push((Phase::Create, format!("CREATE TABLE {t} (\n{}\n);", parts.join(",\n"))));
            for c in source.columns.iter().filter(|c| !c.comment.is_empty()) {
                let comment = string_literal(&c.comment, engine);
                plan.statements.push((Phase::Create, format!("COMMENT ON COLUMN {t}.{} IS {comment};", q(&c.name, engine))));
            }
            if !source.comment.is_empty() {
                plan.statements.push((Phase::Create, format!("COMMENT ON TABLE {t} IS {};", string_literal(&source.comment, engine))));
            }
            for ix in &source.indexes {
                plan.statements.push((Phase::AddIndexes, add_index(engine, target, ix, false)));
            }
            for fk in &source.foreign_keys {
                plan.statements.push((Phase::AddForeignKeys, add_foreign_key(engine, target, fk)));
            }
        }
    }
    if !source.indexes.is_empty() {
        plan.summary.push(plural(source.indexes.len(), "index"));
    }
    plan
}

/// A Postgres column for CREATE TABLE: a `nextval(...)` default becomes `serial`, since
/// the sequence it names doesn't exist in the target.
fn pg_column(c: &ColumnDef) -> String {
    if c.default.starts_with("nextval(") {
        let serial = match c.data_type.as_str() {
            "bigint" => Some("bigserial"),
            "smallint" => Some("smallserial"),
            "integer" => Some("serial"),
            _ => None,
        };
        if let Some(serial) = serial {
            let c = ColumnDef { data_type: serial.into(), default: String::new(), ..c.clone() };
            return column_sql(&c, Engine::Postgres);
        }
    }
    column_sql(c, Engine::Postgres)
}

pub fn plan_drop(engine: Engine, target: &TableRef) -> TablePlan {
    let mut plan = TablePlan::new(&target.display, Change::Drop);
    plan.statements.push((Phase::Drop, format!("DROP TABLE {};", relation(target, engine))));
    plan
}

/// A table in both: statements turning `old` (the target's) into `new` (the source's).
pub fn plan_alter(engine: Engine, target: &TableRef, old: &Structure, new: &Structure) -> TablePlan {
    let mut plan = TablePlan::new(&target.display, Change::Alter);

    // Columns: matched by name and handed to the structure editor's ALTER generator, which
    // matches by id. Renames show as a drop plus an add.
    let mut old = old.clone();
    for (i, c) in old.columns.iter_mut().enumerate() {
        c.id = i as u64 + 1;
    }
    let mut new = new.clone();
    for (i, c) in new.columns.iter_mut().enumerate() {
        c.id = old.columns.iter().find(|o| same_name(engine, &o.name, &c.name)).map_or(10_000 + i as u64, |o| o.id);
        if let Some(o) = old.columns.iter().find(|o| o.id == c.id) {
            // Same column: keep the target's spelling so a case difference isn't a rename.
            c.name = o.name.clone();
        }
    }
    if engine != Engine::MySql {
        // Only MySQL can move columns; elsewhere order isn't compared.
        let rank = |c: &ColumnDef| old.columns.iter().position(|o| o.id == c.id).unwrap_or(usize::MAX);
        new.columns.sort_by_key(rank);
    }
    let added = new.columns.iter().filter(|c| c.id >= 10_000).count();
    let dropped = old.columns.iter().filter(|o| !new.columns.iter().any(|c| c.id == o.id)).count();
    let changed = new.columns.iter().filter(|c| old.columns.iter().any(|o| o.id == c.id && o != *c)).count();
    for (n, what) in [(added, "added"), (changed, "changed"), (dropped, "dropped")] {
        if n > 0 {
            plan.summary.push(format!("{} {what}", plural(n, "column")));
        }
    }
    match crate::structure::alter_sql(engine, target, &old, &new) {
        Ok(statements) => plan.statements.extend(statements.into_iter().map(|s| (Phase::Alter, s))),
        Err(e) => plan.error = Some(e),
    }
    if engine == Engine::MySql && old.engine != new.engine && !new.engine.is_empty() {
        plan.summary.push(format!("engine {} → {}", old.engine, new.engine));
    }
    if old.comment != new.comment {
        plan.summary.push("comment".into());
    }

    if old.primary_key != new.primary_key {
        plan.notes.push(format!(
            "Primary key differs ({} here, {} in the source); change it by hand",
            describe(&old.primary_key),
            describe(&new.primary_key)
        ));
    }

    // Indexes, and Postgres's unique constraints, by name.
    let index_sets: [(&[Index], &[Index], bool); 2] =
        [(&old.indexes, &new.indexes, false), (&old.uniques, &new.uniques, engine == Engine::Postgres)];
    let mut index_changes = 0;
    for (have, want, constraint) in index_sets {
        for ix in have.iter().filter(|ix| !want.contains(ix)) {
            if engine == Engine::Sqlite && ix.name.starts_with("sqlite_autoindex") {
                plan.notes.push(format!("Unique constraint {} differs; SQLite can't change it in place", ix.name));
                continue;
            }
            plan.statements.push((Phase::DropIndexes, drop_index(engine, target, ix, constraint)));
            index_changes += 1;
        }
        for ix in want.iter().filter(|ix| !have.contains(ix)) {
            if (engine == Engine::Sqlite && ix.name.starts_with("sqlite_autoindex")) || ix.columns.iter().any(|c| c == "(expression)") {
                plan.notes.push(format!("Index {} differs and can't be recreated automatically", ix.name));
                continue;
            }
            plan.statements.push((Phase::AddIndexes, add_index(engine, target, ix, constraint)));
            index_changes += 1;
        }
    }
    if index_changes > 0 {
        plan.summary.push(plural(index_changes, "index change"));
    }

    // Foreign keys: SQLite's have no names and can't be altered.
    let same_fk = |a: &ForeignKey, b: &ForeignKey| {
        a.columns == b.columns && a.ref_table == b.ref_table && a.ref_columns == b.ref_columns && a.on_update == b.on_update && a.on_delete == b.on_delete
    };
    let gone: Vec<&ForeignKey> = old.foreign_keys.iter().filter(|o| !new.foreign_keys.iter().any(|n| n.name == o.name && same_fk(o, n))).collect();
    let fresh: Vec<&ForeignKey> = new.foreign_keys.iter().filter(|n| !old.foreign_keys.iter().any(|o| o.name == n.name && same_fk(o, n))).collect();
    if engine == Engine::Sqlite {
        let differ = old.foreign_keys.len() != new.foreign_keys.len()
            || new.foreign_keys.iter().any(|n| !old.foreign_keys.iter().any(|o| same_fk(o, n)));
        if differ {
            plan.notes.push("Foreign keys differ; SQLite can't change them without rebuilding the table".into());
        }
    } else {
        for fk in &gone {
            let sql = match engine {
                Engine::MySql => format!("ALTER TABLE {} DROP FOREIGN KEY {};", relation(target, engine), q(&fk.name, engine)),
                _ => format!("ALTER TABLE {} DROP CONSTRAINT {};", relation(target, engine), q(&fk.name, engine)),
            };
            plan.statements.push((Phase::DropForeignKeys, sql));
        }
        for fk in &fresh {
            plan.statements.push((Phase::AddForeignKeys, add_foreign_key(engine, target, fk)));
        }
        if !gone.is_empty() || !fresh.is_empty() {
            plan.summary.push(plural(gone.len().max(fresh.len()), "foreign key change"));
        }
    }

    if plan.statements.is_empty() && plan.notes.is_empty() && plan.error.is_none() {
        plan.change = Change::Same;
    }
    plan
}

fn describe(columns: &[String]) -> String {
    if columns.is_empty() { "none".into() } else { columns.join(", ") }
}

fn cols(engine: Engine, columns: &[String]) -> String {
    columns.iter().map(|c| q(c, engine)).collect::<Vec<_>>().join(", ")
}

fn add_index(engine: Engine, t: &TableRef, ix: &Index, constraint: bool) -> String {
    let unique = if ix.unique { "UNIQUE " } else { "" };
    match engine {
        Engine::MySql => format!("ALTER TABLE {} ADD {unique}INDEX {} ({});", relation(t, engine), q(&ix.name, engine), cols(engine, &ix.columns)),
        Engine::Postgres if constraint => {
            format!("ALTER TABLE {} ADD CONSTRAINT {} UNIQUE ({});", pg_relation(t), q(&ix.name, engine), cols(engine, &ix.columns))
        }
        // Postgres index keys are SQL expressions from pg_get_indexdef, used as they are.
        Engine::Postgres => format!("CREATE {unique}INDEX {} ON {} ({});", q(&ix.name, engine), pg_relation(t), ix.columns.join(", ")),
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => format!("CREATE {unique}INDEX {} ON {} ({});", sqlite_name(t, &ix.name), quote_ident(&t.name), cols(engine, &ix.columns)),
    }
}

fn drop_index(engine: Engine, t: &TableRef, ix: &Index, constraint: bool) -> String {
    match engine {
        Engine::MySql => format!("ALTER TABLE {} DROP INDEX {};", relation(t, engine), q(&ix.name, engine)),
        Engine::Postgres if constraint => format!("ALTER TABLE {} DROP CONSTRAINT {};", pg_relation(t), q(&ix.name, engine)),
        Engine::Postgres => match &t.schema {
            Some(schema) => format!("DROP INDEX {}.{};", quote_ident(schema), quote_ident(&ix.name)),
            None => format!("DROP INDEX {};", quote_ident(&ix.name)),
        },
        // Redis and MongoDB never get here (no SQL pool).
        Engine::Sqlite | Engine::Redis | Engine::Mongo => format!("DROP INDEX {};", sqlite_name(t, &ix.name)),
    }
}

/// An index name, qualified by an attached database.
fn sqlite_name(t: &TableRef, name: &str) -> String {
    if t.database == "main" { quote_ident(name) } else { format!("{}.{}", quote_ident(&t.database), quote_ident(name)) }
}

fn add_foreign_key(engine: Engine, t: &TableRef, fk: &ForeignKey) -> String {
    let target = fk.target(&t.database);
    let referenced = match engine {
        Engine::Postgres => pg_relation(&TableRef { schema: fk.ref_schema.clone().or(t.schema.clone()), ..target }),
        _ => q(&fk.ref_name, engine),
    };
    format!(
        "ALTER TABLE {} ADD CONSTRAINT {} FOREIGN KEY ({}) REFERENCES {referenced} ({}) ON UPDATE {} ON DELETE {};",
        relation(t, engine),
        q(&fk.name, engine),
        cols(engine, &fk.columns),
        cols(engine, &fk.ref_columns),
        fk.on_update,
        fk.on_delete
    )
}

/// The statements of `plans`, in run order: by phase, with new tables created after the
/// new tables they reference.
pub fn script(plans: &[&TablePlan]) -> Vec<String> {
    let creating: HashSet<&str> = plans.iter().filter(|p| p.change == Change::Create).map(|p| p.name.as_str()).collect();
    let mut order: Vec<&TablePlan> = Vec::new();
    let mut pending: Vec<&TablePlan> = plans.to_vec();
    // Repeatedly take tables whose referenced new tables are already placed; a cycle is
    // placed as is.
    while !pending.is_empty() {
        let placed: HashSet<&str> = order.iter().map(|p| p.name.as_str()).collect();
        let ready = pending
            .iter()
            .position(|p| p.depends.iter().all(|d| !creating.contains(d.as_str()) || placed.contains(d.as_str())))
            .unwrap_or(0);
        order.push(pending.remove(ready));
    }
    let mut statements: Vec<(Phase, usize, &String)> =
        order.iter().enumerate().flat_map(|(i, p)| p.statements.iter().map(move |(phase, s)| (*phase, i, s))).collect();
    statements.sort_by_key(|(phase, i, _)| (*phase, *i));
    statements.into_iter().map(|(_, _, s)| s.clone()).collect()
}

impl Pool {
    /// The source server's own CREATE statements for `t`: MySQL's `SHOW CREATE TABLE`, or
    /// SQLite's stored table and index SQL. None for Postgres, which has no such command.
    pub async fn create_ddl(&self, t: &TableRef) -> Result<Option<Vec<String>>, String> {
        use sqlx::Row;
        let result: Result<Option<Vec<String>>, sqlx::Error> = async {
            Ok(match self {
                Self::MySql(p) => {
                    let sql = format!("SHOW CREATE TABLE {}.{}", quote_mysql(&t.database), quote_mysql(&t.name));
                    let row = sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).fetch_one(p).await?;
                    let ddl: String = match row.try_get::<String, _>(1) {
                        Ok(s) => s,
                        Err(_) => String::from_utf8_lossy(&row.try_get::<Vec<u8>, _>(1)?).into_owned(),
                    };
                    Some(vec![format!("{};", strip_auto_increment(&ddl))])
                }
                Self::Postgres(_) => None,
                Self::Sqlite(p) => {
                    let sql = format!(
                        "SELECT sql FROM {}.sqlite_master WHERE tbl_name = ? AND sql IS NOT NULL \
                         AND type IN ('table', 'index') ORDER BY type = 'index', name",
                        quote_ident(&t.database)
                    );
                    let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(&t.name).fetch_all(p).await?;
                    Some(rows.into_iter().map(|s| format!("{s};")).collect())
                }
            })
        }
        .await;
        result.map_err(|e| e.to_string())
    }
}

/// MySQL's `AUTO_INCREMENT=123` table option: the source's counter, not part of the design.
fn strip_auto_increment(ddl: &str) -> String {
    match ddl.find(" AUTO_INCREMENT=") {
        Some(at) => {
            let rest = &ddl[at + " AUTO_INCREMENT=".len()..];
            let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            format!("{}{}", &ddl[..at], &rest[end..])
        }
        None => ddl.to_string(),
    }
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdArrowRight, LdCircleAlert, LdCircleCheck, LdLoaderCircle, LdPlay, LdSquareTerminal, LdTriangleAlert, LdX},
    Icon,
};

use crate::{app::AppState, db::ObjectKind, querylog::LogEntry};

/// One side of the comparison: connection id and database.
pub(crate) type Side = Option<(u64, String)>;

/// A table in either database: where it is in the source and in the target.
#[derive(Clone, PartialEq, Debug)]
struct Entry {
    name: String,
    source: Option<TableRef>,
    target: Option<TableRef>,
}

/// Compare a source database's tables with a target's and sync the target.
#[component]
pub fn CompareView(conn: u64, database: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let source = use_signal(|| Some((conn, database.clone())));
    let target = use_signal(|| None::<(u64, String)>);
    let tables = use_signal(|| None::<Result<Vec<Entry>, String>>);
    let mut picked = use_signal(HashSet::<String>::new);
    let progress = use_signal(|| None::<(usize, usize)>);
    let plans = use_signal(|| None::<Result<Vec<TablePlan>, String>>);
    let mut include = use_signal(HashSet::<String>::new);
    let mut preview = use_signal(|| None::<String>);
    let mut confirming = use_signal(|| false);
    let running = use_signal(|| false);
    let ran = use_signal(Vec::<(String, Result<(), String>)>::new);
    let mut show_same = use_signal(|| false);

    let pool_of = move |side: &Side| side.as_ref().and_then(|(c, _)| state.sessions.peek().get(c).and_then(|s| Some((s.sql()?, s.config.engine))));
    let reset = move || {
        let (mut tables, mut plans, mut preview, mut ran) = (tables, plans, preview, ran);
        tables.set(None);
        plans.set(None);
        preview.set(None);
        ran.set(Vec::new());
    };

    let load_tables = move || {
        let (mut tables, mut picked) = (tables, picked);
        reset();
        let (src, dst) = (source(), target());
        let (Some((sp, se)), Some((dp, de))) = (pool_of(&src), pool_of(&dst)) else { return };
        let (Some((_, sdb)), Some((_, ddb))) = (src, dst) else { return };
        if se != de {
            tables.set(Some(Err(format!("Both sides must be the same kind of database ({} vs {})", se.label(), de.label()))));
            return;
        }
        tables.set(Some(Ok(Vec::new())));
        spawn(async move {
            let result = async {
                let (a, b) = futures_util::future::join(sp.objects(&sdb), dp.objects(&ddb)).await;
                let only = |list: Vec<crate::db::DbObject>, db: &str| -> Vec<TableRef> {
                    list.into_iter().filter(|o| o.kind == ObjectKind::Table).map(|o| o.table_ref(db)).collect()
                };
                let (a, b) = (only(a?, &sdb), only(b?, &ddb));
                let mut entries: Vec<Entry> = a
                    .iter()
                    .map(|s| Entry { name: s.display.clone(), source: Some(s.clone()), target: b.iter().find(|t| t.display == s.display).cloned() })
                    .collect();
                entries.extend(
                    b.iter().filter(|t| !a.iter().any(|s| s.display == t.display)).map(|t| Entry { name: t.display.clone(), source: None, target: Some(t.clone()) }),
                );
                Ok::<_, String>(entries)
            }
            .await;
            if let Ok(entries) = &result {
                picked.set(entries.iter().map(|e| e.name.clone()).collect());
            }
            tables.set(Some(result));
        });
    };

    let compare = move || {
        let (mut plans, mut preview, mut ran, mut progress, mut include) = (plans, preview, ran, progress, include);
        let (Some((sp, engine)), Some((dp, _))) = (pool_of(&source()), pool_of(&target())) else { return };
        let Some((_, ddb)) = target() else { return };
        let Some(Ok(all)) = tables() else { return };
        let chosen: Vec<(usize, Entry)> = all.into_iter().filter(|e| picked.peek().contains(&e.name)).enumerate().collect();
        let total = chosen.len();
        plans.set(None);
        preview.set(None);
        ran.set(Vec::new());
        progress.set(Some((0, total)));
        spawn(async move {
            use futures_util::StreamExt;
            let work = chosen.into_iter().map(|(i, e)| {
                let (sp, dp, ddb) = (sp.clone(), dp.clone(), ddb.clone());
                async move {
                    let plan = async {
                        Ok::<_, String>(match (&e.source, &e.target) {
                            (Some(s), Some(t)) => {
                                let (a, b) = futures_util::future::join(sp.structure(s), dp.structure(t)).await;
                                plan_alter(engine, t, &b?, &a?)
                            }
                            (Some(s), None) => {
                                let st = sp.structure(s).await?;
                                let ddl = sp.create_ddl(s).await?;
                                let t = TableRef { database: ddb.clone(), ..s.clone() };
                                plan_create(engine, &t, &st, ddl)
                            }
                            (None, Some(t)) => plan_drop(engine, t),
                            (None, None) => unreachable!("listed from one side"),
                        })
                    }
                    .await;
                    let plan = plan.unwrap_or_else(|err| {
                        let change = if e.target.is_none() { Change::Create } else if e.source.is_none() { Change::Drop } else { Change::Alter };
                        TablePlan { error: Some(err), ..TablePlan::new(&e.name, change) }
                    });
                    (i, plan)
                }
            });
            let mut done: Vec<(usize, TablePlan)> = Vec::new();
            let mut stream = futures_util::stream::iter(work).buffer_unordered(6);
            while let Some(item) = stream.next().await {
                done.push(item);
                progress.set(Some((done.len(), total)));
            }
            done.sort_by_key(|(i, _)| *i);
            let list: Vec<TablePlan> = done.into_iter().map(|(_, p)| p).collect();
            // Creates and alters are ticked; drops destroy data, so they wait to be asked for.
            include.set(
                list.iter()
                    .filter(|p| matches!(p.change, Change::Create | Change::Alter) && p.error.is_none() && !p.statements.is_empty())
                    .map(|p| p.name.clone())
                    .collect(),
            );
            progress.set(None);
            plans.set(Some(Ok(list)));
        });
    };

    let chosen_plans = move || -> Vec<TablePlan> {
        match &*plans.read() {
            Some(Ok(list)) => list.iter().filter(|p| include.read().contains(&p.name) && p.error.is_none()).cloned().collect(),
            _ => Vec::new(),
        }
    };
    let statements: Vec<String> = {
        let chosen = chosen_plans();
        script(&chosen.iter().collect::<Vec<_>>())
    };
    let drops = chosen_plans().iter().filter(|p| p.change == Change::Drop).count();

    let run = move || {
        let (mut confirming, mut running, mut ran) = (confirming, running, ran);
        confirming.set(false);
        let Some((dp, _)) = pool_of(&target()) else { return };
        let Some((dconn, ddb)) = target() else { return };
        let chosen = chosen_plans();
        let statements = script(&chosen.iter().collect::<Vec<_>>());
        running.set(true);
        ran.set(Vec::new());
        spawn(async move {
            for sql in statements {
                let started = std::time::Instant::now();
                let result = dp.run(&ddb, &sql).await.map(|_| ());
                state.log_query(
                    dconn,
                    LogEntry {
                        database: ddb.clone(),
                        source: "Schema sync".into(),
                        sql: sql.clone(),
                        millis: started.elapsed().as_millis() as u64,
                        error: result.as_ref().err().cloned(),
                        ..Default::default()
                    },
                );
                let failed = result.is_err();
                ran.write().push((sql, result));
                // Later statements may depend on this one; stop and let the user look.
                if failed {
                    break;
                }
            }
            running.set(false);
        });
    };

    let ready = pool_of(&source()).is_some() && pool_of(&target()).is_some();
    let target_name = target().and_then(|(c, db)| state.sessions.read().get(&c).map(|s| format!("{} / {db}", s.config.display_name())));

    rsx! {
        div { class: "compare-view", hidden: !visible,
            div { class: "compare-sides",
                SidePicker {
                    label: "Source",
                    side: source,
                    on_change: move |_| reset(),
                }
                span { class: "compare-arrow",
                    Icon { icon: LdArrowRight }
                }
                SidePicker {
                    label: "Target (changed to match)",
                    side: target,
                    on_change: move |_| reset(),
                }
                button {
                    class: "btn btn-primary",
                    disabled: !ready,
                    title: if ready { "List the tables of both databases" } else { "Pick and connect both databases first" },
                    onclick: move |_| load_tables(),
                    "Load tables"
                }
            }
            match tables() {
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok(entries)) if entries.is_empty() => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading tables…"
                    }
                },
                Some(Ok(entries)) => {
                    let (total, names): (usize, HashSet<String>) = (
                        entries.len(),
                        entries.iter().map(|e| e.name.clone()).collect(),
                    );
                    rsx! {
                        div { class: "compare-pick",
                            div { class: "compare-pick-head",
                                span { class: "section-label", "Tables to compare ({picked.read().len()}/{total})" }
                                button { class: "link-btn", onclick: move |_| picked.set(names.clone()), "All" }
                                button { class: "link-btn", onclick: move |_| picked.set(HashSet::new()), "None" }
                                span { class: "spacer" }
                                button {
                                    class: "btn btn-primary",
                                    disabled: picked.read().is_empty() || progress().is_some(),
                                    onclick: move |_| compare(),
                                    if let Some((n, total)) = progress() {
                                        Icon { icon: LdLoaderCircle, class: "spin" }
                                        "Comparing {n}/{total}…"
                                    } else {
                                        "Compare"
                                    }
                                }
                            }
                            div { class: "compare-pick-list",
                                for e in entries {
                                    label { key: "{e.name}", class: "col-item",
                                        input {
                                            r#type: "checkbox",
                                            checked: picked.read().contains(&e.name),
                                            onchange: {
                                                let name = e.name.clone();
                                                move |_| {
                                                    let mut set = picked.write();
                                                    if !set.remove(&name) {
                                                        set.insert(name.clone());
                                                    }
                                                }
                                            },
                                        }
                                        span { class: "col-item-name", "{e.name}" }
                                        span { class: "col-type",
                                            match (e.source.is_some(), e.target.is_some()) {
                                                (true, true) => "both",
                                                (true, false) => "source only",
                                                _ => "target only",
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                None => rsx! {},
            }
            if let Some(Ok(list)) = plans() {
                div { class: "compare-results",
                    div { class: "compare-groups",
                        for change in [Change::Create, Change::Alter, Change::Drop, Change::Same] {
                            {
                                let group: Vec<TablePlan> = list
                                    .iter()
                                    .filter(|p| p.change == change)
                                    .cloned()
                                    .collect();
                                let collapsed = change == Change::Same && !show_same();
                                rsx! {
                                    if !group.is_empty() {
                                        div { key: "{change.label()}", class: "compare-group",
                                            div { class: "compare-group-head",
                                                span { class: "change-badge change-{change.label().to_lowercase()}", "{change.label()}" }
                                                span { class: "count", "{group.len()}" }
                                                if change == Change::Same {
                                                    button { class: "link-btn", onclick: move |_| show_same.toggle(),
                                                        if collapsed {
                                                            "Show"
                                                        } else {
                                                            "Hide"
                                                        }
                                                    }
                                                }
                                            }
                                            if !collapsed {
                                                for p in group {
                                                    div {
                                                        key: "{p.name}",
                                                        class: if preview() == Some(p.name.clone()) { "compare-row on" } else { "compare-row" },
                                                        onclick: {
                                                            let name = p.name.clone();
                                                            move |_| preview.set(Some(name.clone()))
                                                        },
                                                        input {
                                                            r#type: "checkbox",
                                                            disabled: p.error.is_some() || p.statements.is_empty(),
                                                            checked: include.read().contains(&p.name),
                                                            onclick: move |e| e.stop_propagation(),
                                                            onchange: {
                                                                let name = p.name.clone();
                                                                move |_| {
                                                                    let mut set = include.write();
                                                                    if !set.remove(&name) {
                                                                        set.insert(name.clone());
                                                                    }
                                                                }
                                                            },
                                                        }
                                                        span { class: "compare-name", "{p.name}" }
                                                        span { class: "muted compare-summary", "{p.summary.join(\", \")}" }
                                                        if p.error.is_some() {
                                                            span {
                                                                class: "compare-flag err",
                                                                title: "Can't be synced; see details",
                                                                Icon { icon: LdCircleAlert }
                                                            }
                                                        } else if !p.notes.is_empty() {
                                                            span {
                                                                class: "compare-flag",
                                                                title: "Has differences to fix by hand",
                                                                Icon { icon: LdTriangleAlert }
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
                    div { class: "compare-preview",
                        match preview().and_then(|name| list.iter().find(|p| p.name == name).cloned()) {
                            Some(p) => rsx! {
                                div { class: "compare-preview-head",
                                    span { class: "change-badge change-{p.change.label().to_lowercase()}", "{p.change.label()}" }
                                    strong { "{p.name}" }
                                    span { class: "spacer" }
                                    button {
                                        class: "icon-btn",
                                        title: "Close",
                                        onclick: move |_| preview.set(None),
                                        Icon { icon: LdX }
                                    }
                                }
                                if let Some(e) = &p.error {
                                    div { class: "alert err",
                                        Icon { icon: LdCircleAlert }
                                        span { "{e}" }
                                    }
                                }
                                for (i, note) in p.notes.iter().enumerate() {
                                    div { key: "{i}", class: "alert warn",
                                        Icon { icon: LdTriangleAlert }
                                        span { "{note}" }
                                    }
                                }
                                if p.statements.is_empty() {
                                    p { class: "muted", "No statements: the table is the same on both sides." }
                                } else {
                                    pre { class: "compare-sql", "{script(&[&p]).join(\"\\n\\n\")}" }
                                }
                            },
                            None => rsx! {
                                p { class: "muted compare-hint", "Select a table to see its statements." }
                            },
                        }
                    }
                }
                div { class: "compare-bar",
                    span { class: "muted",
                        "{statements.len()} statement(s) for {include.read().len()} table(s)"
                    }
                    span { class: "spacer" }
                    button {
                        class: "btn",
                        disabled: statements.is_empty(),
                        title: "Open the script in a SQL tab on the target, to review or edit before running",
                        onclick: {
                            let text = statements.join("\n\n");
                            move |_| {
                                if let Some((c, db)) = target() {
                                    state.open_query(c, db, text.clone());
                                }
                            }
                        },
                        Icon { icon: LdSquareTerminal }
                        "Open in SQL editor"
                    }
                    button {
                        class: "btn btn-primary",
                        disabled: statements.is_empty() || running(),
                        onclick: move |_| confirming.set(true),
                        if running() {
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            "Running…"
                        } else {
                            Icon { icon: LdPlay }
                            "Run on target…"
                        }
                    }
                }
                if !ran.read().is_empty() {
                    div { class: "compare-ran",
                        for (i, (sql, result)) in ran.read().iter().enumerate() {
                            div {
                                key: "{i}",
                                class: if result.is_ok() { "compare-ran-row" } else { "compare-ran-row err" },
                                if result.is_ok() {
                                    Icon { icon: LdCircleCheck }
                                } else {
                                    Icon { icon: LdCircleAlert }
                                }
                                code { "{sql.lines().next().unwrap_or_default()}" }
                                if let Err(e) = result {
                                    span { class: "compare-error", "{e}" }
                                }
                            }
                        }
                        if !running() {
                            div { class: "actions",
                                button { class: "btn", onclick: move |_| compare(), "Compare again" }
                            }
                        }
                    }
                }
            }
            if confirming() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| confirming.set(false),
                }
                div {
                    class: "modal confirm",
                    role: "alertdialog",
                    tabindex: -1,
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    onkeydown: move |e| {
                        if e.key() == Key::Escape {
                            confirming.set(false);
                        }
                    },
                    div { class: "guide-head",
                        span { class: "modal-title", "Run {statements.len()} statement(s)?" }
                    }
                    p {
                        "On {target_name.clone().unwrap_or_default()}. Statements run one at a time and stop at the first error; schema changes can't be undone."
                    }
                    if drops > 0 {
                        div { class: "alert err",
                            Icon { icon: LdTriangleAlert }
                            span { "This drops {drops} table(s) and all their rows." }
                        }
                    }
                    div { class: "actions",
                        button {
                            class: "btn",
                            onclick: move |_| confirming.set(false),
                            "Cancel"
                        }
                        button {
                            class: if drops > 0 { "btn btn-danger" } else { "btn btn-primary" },
                            onclick: move |_| run(),
                            "Run"
                        }
                    }
                }
            }
        }
    }
}

/// A connection and database picker. Picking a connection connects to it.
#[component]
pub(crate) fn SidePicker(label: String, side: Signal<Side>, on_change: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut side = side;
    let conn = side().map(|(c, _)| c);
    let connected = conn.is_some_and(|c| state.sessions.read().contains_key(&c));
    let databases = use_resource(move || async move {
        let c = side().map(|(c, _)| c)?;
        let pool = state.sessions.read().get(&c).and_then(|s| s.sql())?;
        Some(pool.databases().await)
    });
    let connections: Vec<(u64, String, String)> =
        state.data.read().connections.iter().map(|c| (c.id, c.display_name(), c.engine.label().to_string())).collect();
    let error = conn.and_then(|c| state.connect_errors.read().get(&c).cloned());
    let connecting = conn.is_some_and(|c| state.connecting.read().contains(&c));

    rsx! {
        div { class: "compare-side",
            span { class: "section-label", "{label}" }
            select {
                value: conn.map(|c| c.to_string()).unwrap_or_default(),
                onchange: move |e| {
                    let Ok(id) = e.value().parse::<u64>() else { return };
                    side.set(Some((id, String::new())));
                    on_change.call(());
                    let config = state.data.peek().connections.iter().find(|c| c.id == id).cloned();
                    if let Some(config) = config {
                        dioxus::dioxus_core::spawn_forever(async move {
                            let _ = state.connect(config).await;
                        });
                    }
                },
                option { value: "", disabled: true, "Connection…" }
                for (id, name, engine) in connections {
                    option { key: "{id}", value: "{id}", "{name} ({engine})" }
                }
            }
            if connecting {
                span { class: "muted loading-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "Connecting…"
                }
            } else if let Some(e) = error {
                span { class: "compare-error", "{e}" }
            } else if connected {
                match databases() {
                    Some(Some(Ok(list))) => rsx! {
                        select {
                            value: side().map(|(_, db)| db).unwrap_or_default(),
                            onchange: move |e| {
                                if let Some(c) = conn {
                                    side.set(Some((c, e.value())));
                                    on_change.call(());
                                }
                            },
                            option { value: "", disabled: true, "Database…" }
                            for db in list {
                                option { key: "{db}", value: "{db}", "{db}" }
                            }
                        }
                    },
                    Some(Some(Err(e))) => rsx! {
                        span { class: "compare-error", "{e}" }
                    },
                    _ => rsx! {
                        span { class: "muted", "Loading databases…" }
                    },
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{connect, ConnConfig};

    async fn sqlite(sql: &str) -> (Pool, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("nidoran-cmp-{}-{}.db", std::process::id(), sql.len()));
        let _ = std::fs::remove_file(&path);
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = connect(&c).await.unwrap();
        if let Pool::Sqlite(p) = &pool {
            sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(p).await.unwrap();
        }
        (pool, path)
    }

    fn t(name: &str) -> TableRef {
        TableRef { database: "main".into(), schema: None, name: name.into(), display: name.into() }
    }

    #[tokio::test]
    async fn syncs_sqlite_tables() {
        let (source, sp) = sqlite(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL, age INTEGER); \
             CREATE INDEX users_email ON users (email); \
             CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id));",
        )
        .await;
        let (target, tp) = sqlite("CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL); CREATE TABLE old (x INT);").await;

        let users = plan_alter(Engine::Sqlite, &t("users"), &target.structure(&t("users")).await.unwrap(), &source.structure(&t("users")).await.unwrap());
        assert_eq!(users.change, Change::Alter);
        assert_eq!(users.summary, ["1 column added", "1 index change"]);
        let orders = plan_create(Engine::Sqlite, &t("orders"), &source.structure(&t("orders")).await.unwrap(), source.create_ddl(&t("orders")).await.unwrap());
        assert_eq!(orders.depends, ["users"]);
        let old = plan_drop(Engine::Sqlite, &t("old"));

        let script = script(&[&old, &orders, &users]);
        assert_eq!(script[0], "CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users(id));");
        assert_eq!(script.last().unwrap(), "DROP TABLE \"old\";");
        for statement in &script {
            target.run("main", statement).await.unwrap();
        }
        // Now the same as the source.
        let again = plan_alter(Engine::Sqlite, &t("users"), &target.structure(&t("users")).await.unwrap(), &source.structure(&t("users")).await.unwrap());
        assert_eq!(again.change, Change::Same, "{again:?}");
        drop((source, target));
        let _ = (std::fs::remove_file(sp), std::fs::remove_file(tp));
    }

    #[test]
    fn plans_postgres_create_and_alter() {
        let col = |name: &str, ty: &str, default: &str| ColumnDef { name: name.into(), data_type: ty.into(), default: default.into(), ..Default::default() };
        let target = TableRef { database: "db".into(), schema: Some("public".into()), name: "items".into(), display: "items".into() };
        let source = Structure {
            columns: vec![col("id", "integer", "nextval('items_id_seq'::regclass)"), col("name", "text", "")],
            primary_key: vec!["id".into()],
            indexes: vec![Index { name: "items_name".into(), columns: vec!["lower(name)".into()], unique: false }],
            ..Default::default()
        };
        let plan = plan_create(Engine::Postgres, &target, &source, None);
        let script = script(&[&plan]);
        assert_eq!(script[0], "CREATE TABLE \"public\".\"items\" (\n  \"id\" serial NOT NULL,\n  \"name\" text NOT NULL,\n  PRIMARY KEY (\"id\")\n);");
        assert_eq!(script[1], "CREATE INDEX \"items_name\" ON \"public\".\"items\" (lower(name));");

        let mut old = source.clone();
        old.columns[1].data_type = "varchar(10)".into();
        old.indexes.clear();
        let plan = plan_alter(Engine::Postgres, &target, &old, &source);
        assert_eq!(plan.summary, ["1 column changed", "1 index change"]);
        assert!(plan.statements.contains(&(Phase::Alter, "ALTER TABLE \"public\".\"items\" ALTER COLUMN \"name\" TYPE text;".into())));
    }

    /// Diffs two databases on each real server, runs the script on the target, then checks
    /// they compare identical. Run with the servers from `db.rs`'s `browses_real_servers`.
    #[tokio::test]
    #[ignore]
    async fn syncs_real_servers() {
        async fn exec(pool: &Pool, sql: &str) {
            match pool {
                Pool::MySql(p) => {
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(p).await.unwrap();
                }
                Pool::Postgres(p) => {
                    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&**p).await.unwrap();
                }
                Pool::Sqlite(_) => unreachable!(),
            }
        }
        async fn plans(engine: Engine, pool: &Pool, src: &str, dst: &str) -> Vec<TablePlan> {
            let tables = |list: Vec<crate::db::DbObject>, db: &str| -> Vec<TableRef> {
                list.into_iter().filter(|o| o.kind == crate::db::ObjectKind::Table && o.table.starts_with("cmp_")).map(|o| o.table_ref(db)).collect()
            };
            let (a, b) = (tables(pool.objects(src).await.unwrap(), src), tables(pool.objects(dst).await.unwrap(), dst));
            let mut out = Vec::new();
            for s in &a {
                let st = pool.structure(s).await.unwrap();
                out.push(match b.iter().find(|t| t.display == s.display) {
                    Some(t) => plan_alter(engine, t, &pool.structure(t).await.unwrap(), &st),
                    None => plan_create(engine, &TableRef { database: dst.into(), ..s.clone() }, &st, pool.create_ddl(s).await.unwrap()),
                });
            }
            for t in b.iter().filter(|t| !a.iter().any(|s| s.display == t.display)) {
                out.push(plan_drop(engine, t));
            }
            out
        }
        async fn check(engine: Engine, pool: &Pool, src: &str, dst: &str) {
            let first = plans(engine, pool, src, dst).await;
            assert!(first.iter().all(|p| p.error.is_none()), "{first:#?}");
            let changes: Vec<(&str, Change)> = first.iter().map(|p| (p.name.as_str(), p.change)).collect();
            assert!(changes.contains(&("cmp_child", Change::Create)) && changes.contains(&("cmp_old", Change::Drop)), "{changes:?}");
            let all: Vec<&TablePlan> = first.iter().collect();
            for sql in script(&all) {
                pool.run(dst, &sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
            }
            let again = plans(engine, pool, src, dst).await;
            assert!(again.iter().all(|p| p.change == Change::Same), "{again:#?}");
        }

        if let Ok(url) = std::env::var("NIDORAN_TEST_MYSQL") {
            let (pool, _, _) = connect(&ConnConfig { use_url: true, url, ..Default::default() }).await.unwrap();
            for sql in [
                "DROP DATABASE IF EXISTS cmp_src", "DROP DATABASE IF EXISTS cmp_dst", "CREATE DATABASE cmp_src", "CREATE DATABASE cmp_dst",
                "CREATE TABLE cmp_src.cmp_parent (id INT PRIMARY KEY, name VARCHAR(50) NOT NULL, note TEXT, KEY by_name (name)) COMMENT='p'",
                "CREATE TABLE cmp_src.cmp_child (id INT PRIMARY KEY AUTO_INCREMENT, parent_id INT, CONSTRAINT fk_parent FOREIGN KEY (parent_id) REFERENCES cmp_parent (id) ON DELETE CASCADE)",
                "CREATE TABLE cmp_dst.cmp_parent (id INT PRIMARY KEY, name VARCHAR(20), legacy INT)",
                "CREATE TABLE cmp_dst.cmp_old (x INT)",
            ] {
                exec(&pool, sql).await;
            }
            check(Engine::MySql, &pool, "cmp_src", "cmp_dst").await;
            exec(&pool, "DROP DATABASE cmp_src").await;
            exec(&pool, "DROP DATABASE cmp_dst").await;
        }
        if let Ok(url) = std::env::var("NIDORAN_TEST_PG") {
            let (pool, _, _) = connect(&ConnConfig { use_url: true, url, ..Default::default() }).await.unwrap();
            // Two schemas of one database stand in for two databases: same code paths.
            exec(&pool, "DROP SCHEMA IF EXISTS cmp_a CASCADE; DROP SCHEMA IF EXISTS cmp_b CASCADE; CREATE SCHEMA cmp_a; CREATE SCHEMA cmp_b; \
                CREATE TABLE cmp_a.cmp_parent (id serial PRIMARY KEY, name text NOT NULL, CONSTRAINT name_u UNIQUE (name)); \
                CREATE INDEX by_lower ON cmp_a.cmp_parent (lower(name)); \
                CREATE TABLE cmp_a.cmp_child (id int PRIMARY KEY, parent_id int REFERENCES cmp_a.cmp_parent (id)); \
                CREATE TABLE cmp_b.cmp_parent (id serial PRIMARY KEY, name varchar(10), legacy int); \
                CREATE TABLE cmp_b.cmp_old (x int);").await;
            // Point the source's tables at schema cmp_b in the target, by comparing per schema.
            let engine = Engine::Postgres;
            let pick = |list: Vec<crate::db::DbObject>, schema: &str| -> Vec<TableRef> {
                list.into_iter()
                    .filter(|o| o.kind == crate::db::ObjectKind::Table && o.schema.as_deref() == Some(schema))
                    .map(|o| TableRef { display: o.table.clone(), ..o.table_ref("postgres") })
                    .collect()
            };
            let run_plans = || async {
                let objects = pool.objects("postgres").await.unwrap();
                let (a, b) = (pick(objects.clone(), "cmp_a"), pick(objects, "cmp_b"));
                let mut out = Vec::new();
                for s in &a {
                    let mut st = pool.structure(s).await.unwrap();
                    // References inside the source schema become references inside the target's.
                    for fk in &mut st.foreign_keys {
                        fk.ref_schema = Some("cmp_b".into());
                        fk.ref_table = format!("cmp_b.{}", fk.ref_name);
                    }
                    out.push(match b.iter().find(|t| t.display == s.display) {
                        Some(t) => plan_alter(engine, t, &pool.structure(t).await.unwrap(), &st),
                        None => plan_create(engine, &TableRef { schema: Some("cmp_b".into()), ..s.clone() }, &st, None),
                    });
                }
                for t in b.iter().filter(|t| !a.iter().any(|s| s.display == t.display)) {
                    out.push(plan_drop(engine, t));
                }
                out
            };
            let first = run_plans().await;
            assert!(first.iter().all(|p| p.error.is_none()), "{first:#?}");
            for sql in script(&first.iter().collect::<Vec<_>>()) {
                pool.run("postgres", &sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
            }
            let again = run_plans().await;
            // The primary key's serial default names the target's own sequence, so only
            // the column default may differ.
            for p in &again {
                assert!(p.change == Change::Same || p.summary == ["1 column changed"], "{p:#?}");
            }
            exec(&pool, "DROP SCHEMA cmp_a CASCADE; DROP SCHEMA cmp_b CASCADE;").await;
        }
    }

    #[test]
    fn strips_mysql_counter() {
        assert_eq!(strip_auto_increment(") ENGINE=InnoDB AUTO_INCREMENT=42 DEFAULT CHARSET=utf8mb4"), ") ENGINE=InnoDB DEFAULT CHARSET=utf8mb4");
    }
}
