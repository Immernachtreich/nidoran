//! Data compare tab: the rows of one table in two databases (same engine), matched by the
//! target's primary key, and the INSERT / UPDATE / DELETE statements that make the target's
//! rows match the source's. Only columns both tables have are compared.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdArrowRight, LdCircleAlert, LdLoaderCircle, LdPlay},
    Icon,
};

use crate::dropdown::{Opt, Select};
use crate::{
    app::AppState,
    dataexport::literal,
    db::{is_binary, is_numeric, Column, Engine, ObjectKind, Pool, QuerySession, RowSink, RunId, Safety, TableRef},
    schemacompare::{Side, SidePicker},
};

/// Rows read per side at most; a bigger table is refused rather than half-compared.
const MAX_ROWS: usize = 200_000;
/// Rows listed per group in the view.
const SHOWN: usize = 200;

type Row = Vec<Option<String>>;

/// How the two tables' rows differ, over the shared `columns` (source order).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct DataDiff {
    pub columns: Vec<Column>,
    /// Indices into `columns` of the primary key.
    pub key: Vec<usize>,
    pub only_source: Vec<Row>,
    pub only_target: Vec<Row>,
    /// Source row, target row, and the columns that differ.
    pub changed: Vec<(Row, Row, Vec<usize>)>,
    pub same: usize,
}

/// Compare rows read with `source_cols` / `target_cols`, matching them on the columns named
/// in `key`. Errors when a key column isn't in both tables.
pub fn diff(
    source_cols: &[Column],
    source: Vec<Row>,
    target_cols: &[Column],
    target: Vec<Row>,
    key: &[String],
) -> Result<DataDiff, String> {
    // Shared columns, in source order, with where each sits on both sides.
    let shared: Vec<(usize, usize)> = source_cols
        .iter()
        .enumerate()
        .filter_map(|(i, c)| target_cols.iter().position(|t| t.name == c.name).map(|j| (i, j)))
        .collect();
    let columns: Vec<Column> = shared.iter().map(|&(i, _)| source_cols[i].clone()).collect();
    let key_idx: Vec<usize> = key
        .iter()
        .map(|k| columns.iter().position(|c| &c.name == k).ok_or_else(|| format!("Key column {k} isn't in both tables")))
        .collect::<Result<_, _>>()?;
    let pick = |row: &Row, side: fn(&(usize, usize)) -> usize| -> Row {
        shared.iter().map(|p| row.get(side(p)).cloned().flatten()).collect()
    };
    let source: Vec<Row> = source.iter().map(|r| pick(r, |p| p.0)).collect();
    let target: Vec<Row> = target.iter().map(|r| pick(r, |p| p.1)).collect();
    let key_of = |r: &Row| -> Row { key_idx.iter().map(|&k| r[k].clone()).collect() };
    let mut by_key: HashMap<Row, usize> = target.iter().enumerate().map(|(i, r)| (key_of(r), i)).collect();
    let mut out = DataDiff { columns, key: key_idx.clone(), ..Default::default() };
    for row in source {
        match by_key.remove(&key_of(&row)) {
            Some(t) => {
                let other = &target[t];
                let differ: Vec<usize> = (0..row.len()).filter(|&c| row[c] != other[c]).collect();
                if differ.is_empty() {
                    out.same += 1;
                } else {
                    out.changed.push((row, other.clone(), differ));
                }
            }
            None => out.only_source.push(row),
        }
    }
    let mut left: Vec<usize> = by_key.into_values().collect();
    left.sort_unstable();
    out.only_target = left.into_iter().map(|i| target[i].clone()).collect();
    Ok(out)
}

/// Statements that apply the chosen parts of `d` to `table` (the target).
pub fn sync_sql(engine: Engine, table: &TableRef, d: &DataDiff, inserts: bool, updates: bool, deletes: bool) -> Vec<String> {
    let quote = if engine == Engine::MySql { crate::db::quote_mysql } else { crate::db::quote_ident };
    let rel = crate::db::relation(engine, table);
    let numeric: Vec<bool> = d.columns.iter().map(|c| is_numeric(engine, &c.data_type)).collect();
    let binary: Vec<bool> = d.columns.iter().map(|c| is_binary(&c.data_type)).collect();
    let lit = |i: usize, v: &Option<String>| literal(engine, v.as_deref(), numeric[i], binary[i]);
    let where_key = |row: &Row| -> String {
        d.key
            .iter()
            .map(|&k| match &row[k] {
                None => format!("{} IS NULL", quote(&d.columns[k].name)),
                v => format!("{} = {}", quote(&d.columns[k].name), lit(k, v)),
            })
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let mut out = Vec::new();
    if deletes {
        for row in &d.only_target {
            out.push(format!("DELETE FROM {rel} WHERE {};", where_key(row)));
        }
    }
    if updates {
        for (src, _, cols) in &d.changed {
            let set: Vec<String> = cols.iter().map(|&c| format!("{} = {}", quote(&d.columns[c].name), lit(c, &src[c]))).collect();
            out.push(format!("UPDATE {rel} SET {} WHERE {};", set.join(", "), where_key(src)));
        }
    }
    if inserts {
        let names: Vec<String> = d.columns.iter().map(|c| quote(&c.name)).collect();
        for row in &d.only_source {
            let values: Vec<String> = row.iter().enumerate().map(|(i, v)| lit(i, v)).collect();
            out.push(format!("INSERT INTO {rel} ({}) VALUES ({});", names.join(", "), values.join(", ")));
        }
    }
    out
}

/// Collects exported rows, refusing more than [`MAX_ROWS`].
#[derive(Default)]
struct Collect {
    columns: Vec<Column>,
    rows: Vec<Row>,
}

impl RowSink for Collect {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String> {
        self.columns = columns.to_vec();
        Ok(())
    }

    fn row(&mut self, values: Vec<Option<String>>) -> Result<(), String> {
        if self.rows.len() >= MAX_ROWS {
            return Err(format!("More than {MAX_ROWS} rows; data compare is limited to tables that size"));
        }
        self.rows.push(values);
        Ok(())
    }
}

async fn read(pool: &Pool, t: &TableRef) -> Result<Collect, String> {
    let mut sink = Collect::default();
    pool.export_rows(t, &[], None, None, &mut sink).await?;
    Ok(sink)
}

/// Compare `table` (display name) of the source and target databases.
async fn compare(src: (Pool, String), dst: (Pool, String), table: String) -> Result<(DataDiff, TableRef), String> {
    let (sp, sdb) = src;
    let (dp, ddb) = dst;
    let (a, b) = futures_util::future::join(sp.objects(&sdb), dp.objects(&ddb)).await;
    let find = |list: Vec<crate::db::DbObject>, db: &str| {
        list.into_iter().find(|o| o.kind == ObjectKind::Table && o.name == table).map(|o| o.table_ref(db))
    };
    let s = find(a?, &sdb).ok_or_else(|| format!("{table} isn't in the source database"))?;
    let t = find(b?, &ddb).ok_or_else(|| format!("{table} isn't in the target database"))?;
    let structure = dp.structure(&t).await?;
    if structure.primary_key.is_empty() {
        return Err(format!("{table} has no primary key in the target, so rows can't be matched"));
    }
    let (rs, rt) = futures_util::future::join(read(&sp, &s), read(&dp, &t)).await;
    let (rs, rt) = (rs?, rt?);
    let d = diff(&rs.columns, rs.rows, &rt.columns, rt.rows, &structure.primary_key)?;
    Ok((d, t))
}

#[component]
pub fn DataCompareView(conn: u64, database: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let source = use_signal(|| Some((conn, database.clone())));
    let target = use_signal(|| None::<(u64, String)>);
    let mut table = use_signal(String::new);
    let result = use_signal(|| None::<Result<(DataDiff, TableRef), String>>);
    let busy = use_signal(|| false);
    let mut inserts = use_signal(|| true);
    let mut updates = use_signal(|| true);
    let mut deletes = use_signal(|| false);
    let mut show_sql = use_signal(|| false);
    let mut confirming = use_signal(|| false);
    let applied = use_signal(|| None::<Result<String, String>>);

    let pool_of = move |side: &Side| {
        side.as_ref().and_then(|(c, db)| state.sessions.peek().get(c).and_then(|s| Some((s.sql()?, db.clone(), s.config.engine))))
    };
    // Tables of the source database, for the picker.
    let tables = use_resource(move || async move {
        let (pool, db, _) = pool_of(&source())?;
        if db.is_empty() {
            return None;
        }
        let list = pool.objects(&db).await.ok()?;
        Some(list.into_iter().filter(|o| o.kind == ObjectKind::Table).map(|o| o.name).collect::<Vec<_>>())
    });
    let reset = move || {
        let (mut result, mut applied) = (result, applied);
        result.set(None);
        applied.set(None);
    };

    let run_compare = move || {
        let (mut result, mut busy) = (result, busy);
        let (Some((sp, sdb, se)), Some((dp, ddb, de))) = (pool_of(&source()), pool_of(&target())) else { return };
        if se != de {
            result.set(Some(Err(format!("Both sides must be the same kind of database ({} vs {})", se.label(), de.label()))));
            return;
        }
        let name = table.peek().clone();
        if name.is_empty() {
            return;
        }
        reset();
        busy.set(true);
        spawn(async move {
            let r = compare((sp, sdb), (dp, ddb), name).await;
            busy.set(false);
            result.set(Some(r));
        });
    };

    // Built once per diff and set of ticks, not on every render: a big diff means hundreds
    // of thousands of statements.
    let statements = use_memo(move || -> Vec<String> {
        let Some(engine) = pool_of(&target()).map(|(_, _, e)| e) else { return Vec::new() };
        match &*result.read() {
            Some(Ok((d, t))) => sync_sql(engine, t, d, inserts(), updates(), deletes()),
            _ => Vec::new(),
        }
    });

    // Apply in one transaction on a connection of its own: all or nothing.
    let apply = move || {
        let (mut busy, mut applied, mut confirming) = (busy, applied, confirming);
        confirming.set(false);
        let Some((dp, ddb, _)) = pool_of(&target()) else { return };
        let Some((dconn, _)) = target() else { return };
        let read_only = state.sessions.peek().get(&dconn).is_some_and(|s| s.config.safety == Safety::ReadOnly);
        let script = {
            let list = statements.peek();
            if list.is_empty() {
                return;
            }
            format!("BEGIN;\n{}\nCOMMIT;", list.join("\n"))
        };
        let count = statements.peek().len();
        busy.set(true);
        spawn(async move {
            let session = QuerySession::default();
            let id = RunId::default();
            let started = std::time::Instant::now();
            let out = dp.run_session(&session, &ddb, &script, &id, 10, read_only).await;
            if out.is_err() && session.in_transaction() {
                let _ = dp.run_session(&session, &ddb, "ROLLBACK", &id, 10, read_only).await;
            }
            state.log_query(
                dconn,
                crate::querylog::LogEntry {
                    database: ddb.clone(),
                    source: "Data sync".into(),
                    sql: script,
                    millis: started.elapsed().as_millis() as u64,
                    error: out.as_ref().err().map(|e| e.message.clone()),
                    ..Default::default()
                },
            );
            busy.set(false);
            applied.set(Some(match out {
                Ok(o) => Ok(format!("Applied {count} statements ({} rows changed)", o.affected)),
                Err(e) => Err(format!("Nothing was changed (rolled back): {}", e.message)),
            }));
        });
    };

    let ready = pool_of(&source()).is_some_and(|(_, db, _)| !db.is_empty())
        && pool_of(&target()).is_some_and(|(_, db, _)| !db.is_empty())
        && !table.read().is_empty();
    let sql = if show_sql() { statements.read().join("\n") } else { String::new() };
    let count = statements.read().len();

    rsx! {
        div { class: "compare-view", hidden: !visible,
            div { class: "compare-sides",
                SidePicker {
                    label: "Source",
                    side: source,
                    on_change: move |_| {
                        reset();
                        table.set(String::new());
                    },
                }
                span { class: "compare-arrow",
                    Icon { icon: LdArrowRight }
                }
                SidePicker {
                    label: "Target (changed to match)",
                    side: target,
                    on_change: move |_| reset(),
                }
                div { class: "compare-side",
                    span { class: "section-label", "Table" }
                    Select {
                        value: table(),
                        placeholder: "Table…",
                        options: tables()
                            .flatten()
                            .unwrap_or_default()
                            .into_iter()
                            .map(Opt::plain)
                            .collect::<Vec<_>>(),
                        onchange: move |v: String| {
                            table.set(v);
                            reset();
                        },
                    }
                }
                button {
                    class: "btn btn-primary",
                    disabled: !ready || busy(),
                    onclick: move |_| run_compare(),
                    if busy() {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Working…"
                    } else {
                        "Compare rows"
                    }
                }
            }
            // Borrowed, not cloned: the diff can hold hundreds of thousands of rows.
            match &*result.read() {
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok((d, _))) => rsx! {
                    div { class: "dc-summary",
                        label { class: "check",
                            input {
                                r#type: "checkbox",
                                checked: inserts(),
                                onchange: move |e| inserts.set(e.checked()),
                            }
                            span { class: "change-badge change-create", "Insert" }
                            "{d.only_source.len()} only in source"
                        }
                        label { class: "check",
                            input {
                                r#type: "checkbox",
                                checked: updates(),
                                onchange: move |e| updates.set(e.checked()),
                            }
                            span { class: "change-badge change-alter", "Update" }
                            "{d.changed.len()} different"
                        }
                        label { class: "check",
                            input {
                                r#type: "checkbox",
                                checked: deletes(),
                                onchange: move |e| deletes.set(e.checked()),
                            }
                            span { class: "change-badge change-drop", "Delete" }
                            "{d.only_target.len()} only in target"
                        }
                        span { class: "muted", "{d.same} identical" }
                        span { class: "spacer" }
                        button { class: "btn", onclick: move |_| show_sql.toggle(),
                            if show_sql() {
                                "Hide SQL"
                            } else {
                                "Show SQL"
                            }
                        }
                        button {
                            class: "btn btn-primary",
                            disabled: count == 0 || busy(),
                            onclick: move |_| confirming.set(true),
                            Icon { icon: LdPlay }
                            "Apply {count} to target"
                        }
                    }
                    if let Some(r) = applied() {
                        match r {
                            Ok(m) => rsx! {
                                div { class: "alert ok", "{m}" }
                            },
                            Err(e) => rsx! {
                                div { class: "alert err",
                                    Icon { icon: LdCircleAlert }
                                    span { "{e}" }
                                }
                            },
                        }
                    }
                    if show_sql() {
                        pre { class: "compare-sql dc-sql", "{sql}" }
                    }
                    div { class: "dc-groups",
                        DiffRows {
                            title: "Only in source",
                            kind: "create",
                            columns: d.columns.clone(),
                            rows: d.only_source
                                .iter()
                                .take(SHOWN)
                                .map(|r| (r.clone(), None, Vec::new()))
                                .collect::<Vec<_>>(),
                            total: d.only_source.len(),
                        }
                        DiffRows {
                            title: "Different (source / target)",
                            kind: "alter",
                            columns: d.columns.clone(),
                            rows: d.changed
                                .iter()
                                .take(SHOWN)
                                .map(|(s, t, c)| (s.clone(), Some(t.clone()), c.clone()))
                                .collect::<Vec<_>>(),
                            total: d.changed.len(),
                        }
                        DiffRows {
                            title: "Only in target",
                            kind: "drop",
                            columns: d.columns.clone(),
                            rows: d.only_target
                                .iter()
                                .take(SHOWN)
                                .map(|r| (r.clone(), None, Vec::new()))
                                .collect::<Vec<_>>(),
                            total: d.only_target.len(),
                        }
                    }
                },
                None => rsx! {
                    p { class: "empty table-empty",
                        "Pick the source and target databases and a table, then compare its rows. Rows are matched by the target's primary key."
                    }
                },
            }
            if confirming() {
                div {
                    class: "modal-backdrop",
                    onclick: move |_| confirming.set(false),
                }
                div { class: "modal confirm", role: "alertdialog",
                    div { class: "guide-head",
                        span { class: "modal-title warn-title", "Change the target's rows?" }
                    }
                    p {
                        "{count} statements run in one transaction on the target. If any fails, nothing is changed."
                    }
                    div { class: "actions",
                        button {
                            class: "btn",
                            onclick: move |_| confirming.set(false),
                            "Cancel"
                        }
                        button {
                            class: "btn btn-danger-solid",
                            onclick: move |_| apply(),
                            "Apply"
                        }
                    }
                }
            }
        }
    }
}

/// One group of differing rows; for changed rows, the target's value is shown under the
/// source's in each differing cell.
#[component]
fn DiffRows(title: String, kind: String, columns: Vec<Column>, rows: Vec<(Row, Option<Row>, Vec<usize>)>, total: usize) -> Element {
    if total == 0 {
        return rsx! {};
    }
    let changed: HashSet<usize> = rows.iter().flat_map(|(_, _, c)| c.iter().copied()).collect();
    rsx! {
        div { class: "dc-group",
            div { class: "compare-group-head",
                span { class: "change-badge change-{kind}", "{title}" }
                span { class: "count", "{total}" }
                if total > rows.len() {
                    span { class: "muted", "first {rows.len()} shown" }
                }
            }
            div { class: "grid-wrap dc-grid",
                table { class: "grid",
                    thead {
                        tr {
                            for (i, c) in columns.iter().enumerate() {
                                th {
                                    key: "{i}",
                                    class: if changed.contains(&i) { "dc-changed-col" },
                                    "{c.name}"
                                }
                            }
                        }
                    }
                    tbody {
                        for (r, (src, dst, cols)) in rows.into_iter().enumerate() {
                            tr { key: "{r}",
                                for (i, v) in src.iter().enumerate() {
                                    td {
                                        key: "{i}",
                                        class: if cols.contains(&i) { "dc-diff" },
                                        match v {
                                            Some(v) => rsx! {
                                                span { "{v}" }
                                            },
                                            None => rsx! {
                                                span { class: "null", "NULL" }
                                            },
                                        }
                                        if cols.contains(&i) {
                                            if let Some(t) = &dst {
                                                div { class: "dc-old",
                                                    match &t[i] {
                                                        Some(v) => rsx! { "{v}" },
                                                        None => rsx! { "NULL" },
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, ty: &str) -> Column {
        Column { name: name.into(), data_type: ty.into() }
    }
    fn row(v: &[Option<&str>]) -> Row {
        v.iter().map(|x| x.map(String::from)).collect()
    }

    #[test]
    fn diffs_rows_by_key_and_writes_the_sync() {
        let sc = vec![col("id", "integer"), col("name", "text"), col("extra", "text")];
        let tc = vec![col("name", "text"), col("id", "integer")];
        let source = vec![row(&[Some("1"), Some("a"), Some("x")]), row(&[Some("2"), Some("b'"), None]), row(&[Some("3"), None, None])];
        let target = vec![row(&[Some("a"), Some("1")]), row(&[Some("old"), Some("2")]), row(&[Some("gone"), Some("4")])];
        let d = diff(&sc, source, &tc, target, &["id".into()]).unwrap();
        assert_eq!(d.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["id", "name"]);
        assert_eq!(d.same, 1);
        assert_eq!(d.changed, [(row(&[Some("2"), Some("b'")]), row(&[Some("2"), Some("old")]), vec![1])]);
        assert_eq!(d.only_source, [row(&[Some("3"), None])]);
        assert_eq!(d.only_target, [row(&[Some("4"), Some("gone")])]);

        let t = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let sql = sync_sql(Engine::Sqlite, &t, &d, true, true, true);
        assert_eq!(sql, [
            r#"DELETE FROM "main"."t" WHERE "id" = 4;"#,
            r#"UPDATE "main"."t" SET "name" = 'b''' WHERE "id" = 2;"#,
            r#"INSERT INTO "main"."t" ("id", "name") VALUES (3, NULL);"#,
        ]);
        assert_eq!(sync_sql(Engine::Sqlite, &t, &d, true, false, false).len(), 1);
        assert!(diff(&sc, vec![], &tc, vec![], &["nope".into()]).is_err());
    }
}
