//! Database health tab: headline numbers (size, connections, cache hit rate, uptime), the
//! largest tables (with a chart), unused indexes, tables read by full scans, dead rows and
//! the slowest queries, from each engine's statistics views. Each section loads on its
//! own, so one the server can't answer (e.g. no `pg_stat_statements`) says why and the
//! rest still show.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdHeartPulse, LdLoaderCircle, LdRefreshCw},
    Icon,
};

use crate::{
    app::AppState,
    chart::ResultChart,
    db::{quote_ident, Column, Engine, Pool, QueryOutput},
};

/// One part of the dashboard.
#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    pub title: &'static str,
    /// What the numbers mean, or what is needed to get them.
    pub hint: &'static str,
    pub result: Result<QueryOutput, String>,
    /// Draw a bar chart of the numeric columns against the first one.
    pub chart: bool,
}

/// What each section asks: (title, hint, SQL, chart, hint shown when the query fails).
type Query = (&'static str, &'static str, String, bool, &'static str);

fn queries(engine: Engine, database: &str) -> Vec<Query> {
    match engine {
        Engine::Redis | Engine::Mongo => Vec::new(),
        Engine::Postgres => vec![
            (
                "Overview",
                "",
                "SELECT pg_size_pretty(pg_database_size(current_database())) AS \"Database size\", \
                 (SELECT count(*) FROM pg_stat_activity WHERE datname IS NOT NULL)::text || ' of ' || \
                   current_setting('max_connections') AS \"Connections\", \
                 (SELECT COALESCE(round(100.0 * blks_hit / nullif(blks_hit + blks_read, 0), 2)::text || '%', 'n/a') \
                   FROM pg_stat_database WHERE datname = current_database()) AS \"Cache hit rate\", \
                 (SELECT COALESCE(round(100.0 * sum(idx_scan) / nullif(sum(idx_scan) + sum(seq_scan), 0), 1)::text || '%', 'n/a') \
                   FROM pg_stat_user_tables) AS \"Reads using an index\", \
                 date_trunc('second', now() - pg_postmaster_start_time())::text AS \"Uptime\""
                    .into(),
                false,
                "",
            ),
            (
                "Largest tables",
                "Data and index sizes in MB, with the planner's row estimate.",
                "SELECT n.nspname || '.' || c.relname AS \"table\", \
                 round(pg_table_size(c.oid) / 1048576.0, 2) AS \"data MB\", \
                 round(pg_indexes_size(c.oid) / 1048576.0, 2) AS \"index MB\", \
                 GREATEST(c.reltuples, 0)::bigint AS \"rows (est.)\" \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('r', 'm', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
                 AND n.nspname NOT LIKE 'pg_toast%' \
                 ORDER BY pg_total_relation_size(c.oid) DESC LIMIT 15"
                    .into(),
                true,
                "",
            ),
            (
                "Unused indexes",
                "Never used to read since statistics were last reset. They still slow every write; \
                 check replicas before dropping one.",
                "SELECT s.schemaname || '.' || s.relname AS \"table\", s.indexrelname AS \"index\", \
                 pg_size_pretty(pg_relation_size(s.indexrelid)) AS \"size\" \
                 FROM pg_stat_user_indexes s JOIN pg_index i ON i.indexrelid = s.indexrelid \
                 WHERE s.idx_scan = 0 AND NOT i.indisunique AND NOT i.indisprimary \
                 ORDER BY pg_relation_size(s.indexrelid) DESC LIMIT 50"
                    .into(),
                false,
                "",
            ),
            (
                "Most rows read by full scans",
                "Tables read start to end the most. A big table here may be missing an index.",
                "SELECT schemaname || '.' || relname AS \"table\", seq_scan AS \"full scans\", \
                 seq_tup_read AS \"rows read\", COALESCE(idx_scan, 0) AS \"index scans\", n_live_tup AS \"rows\" \
                 FROM pg_stat_user_tables WHERE seq_scan > 0 ORDER BY seq_tup_read DESC LIMIT 15"
                    .into(),
                false,
                "",
            ),
            (
                "Dead rows",
                "Rows deleted or updated but not yet vacuumed away.",
                "SELECT schemaname || '.' || relname AS \"table\", n_dead_tup AS \"dead rows\", n_live_tup AS \"live rows\", \
                 round(100.0 * n_dead_tup / nullif(n_live_tup + n_dead_tup, 0), 1) AS \"dead %\", \
                 date_trunc('second', GREATEST(last_vacuum, last_autovacuum))::text AS \"last vacuum\" \
                 FROM pg_stat_user_tables WHERE n_dead_tup > 0 ORDER BY n_dead_tup DESC LIMIT 15"
                    .into(),
                false,
                "",
            ),
            (
                "Slowest queries",
                "By total time across all calls, in this database.",
                "SELECT left(regexp_replace(query, '\\s+', ' ', 'g'), 300) AS \"query\", calls, \
                 round(total_exec_time::numeric, 1) AS \"total ms\", round(mean_exec_time::numeric, 2) AS \"mean ms\", \
                 rows FROM pg_stat_statements \
                 WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
                 ORDER BY total_exec_time DESC LIMIT 15"
                    .into(),
                false,
                "Needs the pg_stat_statements extension: add it to shared_preload_libraries, restart, \
                 then run CREATE EXTENSION pg_stat_statements.",
            ),
        ],
        Engine::MySql => vec![
            (
                "Overview",
                "",
                "SELECT (SELECT CONCAT(ROUND(COALESCE(SUM(DATA_LENGTH + INDEX_LENGTH), 0) / 1048576, 1), ' MB') \
                   FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE()) AS `Database size`, \
                 CONCAT((SELECT VARIABLE_VALUE FROM performance_schema.global_status WHERE VARIABLE_NAME = 'Threads_connected'), \
                   ' of ', @@max_connections) AS `Connections`, \
                 (SELECT CONCAT(ROUND(100 - 100 * r.VARIABLE_VALUE / NULLIF(q.VARIABLE_VALUE, 0), 2), '%') \
                   FROM performance_schema.global_status r, performance_schema.global_status q \
                   WHERE r.VARIABLE_NAME = 'Innodb_buffer_pool_reads' \
                   AND q.VARIABLE_NAME = 'Innodb_buffer_pool_read_requests') AS `Buffer pool hit rate`, \
                 (SELECT CAST(SEC_TO_TIME(VARIABLE_VALUE) AS CHAR) FROM performance_schema.global_status \
                   WHERE VARIABLE_NAME = 'Uptime') AS `Uptime`"
                    .into(),
                false,
                "",
            ),
            (
                "Largest tables",
                "Data and index sizes in MB, with InnoDB's row estimate.",
                "SELECT CAST(TABLE_NAME AS CHAR) AS `table`, ROUND(DATA_LENGTH / 1048576, 2) AS `data MB`, \
                 ROUND(INDEX_LENGTH / 1048576, 2) AS `index MB`, TABLE_ROWS AS `rows (est.)` \
                 FROM information_schema.TABLES WHERE TABLE_SCHEMA = DATABASE() AND TABLE_TYPE = 'BASE TABLE' \
                 ORDER BY DATA_LENGTH + INDEX_LENGTH DESC LIMIT 15"
                    .into(),
                true,
                "",
            ),
            (
                "Unused indexes",
                "Not used since the server started. They still slow every write; check replicas \
                 before dropping one.",
                "SELECT DISTINCT CAST(u.OBJECT_NAME AS CHAR) AS `table`, CAST(u.INDEX_NAME AS CHAR) AS `index` \
                 FROM performance_schema.table_io_waits_summary_by_index_usage u \
                 JOIN information_schema.STATISTICS s ON s.TABLE_SCHEMA = u.OBJECT_SCHEMA \
                   AND s.TABLE_NAME = u.OBJECT_NAME AND s.INDEX_NAME = u.INDEX_NAME AND s.NON_UNIQUE = 1 \
                 WHERE u.OBJECT_SCHEMA = DATABASE() AND u.INDEX_NAME IS NOT NULL AND u.COUNT_STAR = 0 \
                 ORDER BY 1, 2"
                    .into(),
                false,
                "Needs performance_schema (on by default since MySQL 5.6).",
            ),
            (
                "Most rows read without an index",
                "Tables read start to end the most. A big table here may be missing an index.",
                "SELECT CAST(OBJECT_NAME AS CHAR) AS `table`, COUNT_READ AS `rows read`, COUNT_FETCH AS `fetches` \
                 FROM performance_schema.table_io_waits_summary_by_index_usage \
                 WHERE OBJECT_SCHEMA = DATABASE() AND INDEX_NAME IS NULL AND COUNT_READ > 0 \
                 ORDER BY COUNT_READ DESC LIMIT 15"
                    .into(),
                false,
                "Needs performance_schema (on by default since MySQL 5.6).",
            ),
            (
                "Slowest queries",
                "By total time across all calls, in this database.",
                "SELECT LEFT(DIGEST_TEXT, 300) AS `query`, COUNT_STAR AS `calls`, \
                 ROUND(SUM_TIMER_WAIT / 1e9, 1) AS `total ms`, ROUND(AVG_TIMER_WAIT / 1e9, 2) AS `mean ms`, \
                 SUM_ROWS_EXAMINED AS `rows examined`, SUM_ROWS_SENT AS `rows sent` \
                 FROM performance_schema.events_statements_summary_by_digest \
                 WHERE SCHEMA_NAME = DATABASE() ORDER BY SUM_TIMER_WAIT DESC LIMIT 15"
                    .into(),
                false,
                "Needs performance_schema with statement digests (on by default since MySQL 5.7).",
            ),
        ],
        Engine::Sqlite => {
            let db = quote_ident(database);
            vec![
                (
                    "Overview",
                    "",
                    format!(
                        "SELECT (SELECT page_count FROM {db}.pragma_page_count) * (SELECT page_size FROM {db}.pragma_page_size) \
                           / 1048576.0 AS \"Database size (MB)\", \
                         (SELECT freelist_count FROM {db}.pragma_freelist_count) AS \"Free pages\", \
                         (SELECT journal_mode FROM {db}.pragma_journal_mode) AS \"Journal mode\", \
                         (SELECT count(*) FROM {db}.sqlite_master WHERE type = 'table') AS \"Tables\", \
                         (SELECT count(*) FROM {db}.sqlite_master WHERE type = 'index') AS \"Indexes\""
                    ),
                    false,
                    "",
                ),
                (
                    "Largest tables",
                    "Size in MB of each table and index, from the dbstat table.",
                    format!(
                        "SELECT name AS \"table or index\", round(sum(pgsize) / 1048576.0, 3) AS \"MB\" \
                         FROM dbstat('{}') GROUP BY name ORDER BY sum(pgsize) DESC LIMIT 15",
                        database.replace('\'', "''")
                    ),
                    true,
                    "This SQLite build has no dbstat table, so sizes per table aren't available.",
                ),
            ]
        }
    }
}

impl Pool {
    /// Every section of the health dashboard for `database`, run at once.
    pub async fn health(&self, engine: Engine, database: &str) -> Vec<Section> {
        let runs = queries(engine, database).into_iter().map(|(title, hint, sql, chart, needs)| async move {
            // Each section has a time limit, so one waiting on a lock doesn't keep the
            // whole page loading.
            let result = match tokio::time::timeout(crate::db::BROWSE_TIMEOUT, self.run(database, &sql)).await {
                Ok(r) => r,
                Err(_) => Err(format!("Timed out after {}s", crate::db::BROWSE_TIMEOUT.as_secs())),
            };
            let result = result.map_err(|e| if needs.is_empty() { e } else { format!("{needs}\n\n{e}") });
            Section { title, hint, result, chart }
        });
        futures_util::future::join_all(runs).await
    }
}

/// Whether column `i` of `out` holds numbers in every row that has a value.
fn numeric(out: &QueryOutput, i: usize) -> bool {
    let mut any = false;
    for r in &out.rows {
        if let Some(v) = r.get(i).cloned().flatten() {
            if v.parse::<f64>().is_err() {
                return false;
            }
            any = true;
        }
    }
    any
}

#[component]
pub fn HealthView(conn: u64, database: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let db = use_signal(|| database.clone());
    let mut sections = use_resource(move || async move {
        let session = state.sessions.peek().get(&conn).and_then(|s| Some((s.sql()?, s.config.engine)));
        let database = db.peek().clone();
        match session {
            Some((pool, engine)) => Ok(pool.health(engine, &database).await),
            None => Err("Not connected".to_string()),
        }
    });
    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let loading = sections.read().is_none();

    rsx! {
        div { class: "table-view health-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdHeartPulse }
                }
                div { class: "table-title",
                    h2 { "Database health" }
                    span { class: "muted", "{conn_name} / {database}" }
                }
                span { class: "spacer" }
                if loading {
                    Icon { icon: LdLoaderCircle, class: "spin muted" }
                }
                button {
                    class: "btn",
                    title: "Read the statistics again",
                    disabled: loading,
                    onclick: move |_| sections.restart(),
                    Icon { icon: LdRefreshCw }
                    "Refresh"
                }
            }
            div { class: "health-body",
                match &*sections.read() {
                    None => rsx! {
                        div { class: "table-note",
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            "Reading statistics…"
                        }
                    },
                    Some(Err(e)) => rsx! {
                        div { class: "alert err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    },
                    Some(Ok(list)) => rsx! {
                        for (i, s) in list.iter().cloned().enumerate() {
                            HealthSection { key: "{i}", section: s, overview: i == 0 }
                        }
                    },
                }
            }
        }
    }
}

#[component]
fn HealthSection(section: Section, overview: bool) -> Element {
    let Section { title, hint, result, chart } = section;
    rsx! {
        section { class: "health-section",
            if !overview {
                div { class: "health-head",
                    h3 { "{title}" }
                    if !hint.is_empty() {
                        span { class: "muted", "{hint}" }
                    }
                }
            }
            match result {
                Err(e) => rsx! {
                    div { class: "alert warn health-missing",
                        Icon { icon: LdCircleAlert }
                        span { class: "pre-wrap", "{e}" }
                    }
                },
                // Headline numbers: one row, a tile per column.
                Ok(out) if overview => rsx! {
                    div { class: "health-tiles",
                        for (j, name) in out.columns.iter().enumerate() {
                            div { key: "{j}", class: "health-tile",
                                span { class: "health-value num",
                                    {
                                        out.rows
                                            .first()
                                            .and_then(|r| r.get(j).cloned().flatten())
                                            .unwrap_or_else(|| "n/a".into())
                                    }
                                }
                                span { class: "muted", "{name}" }
                            }
                        }
                    }
                },
                Ok(out) if out.rows.is_empty() => rsx! {
                    p { class: "empty", "Nothing to show" }
                },
                Ok(out) => {
                    let nums: Vec<bool> = (0..out.columns.len())
                        .map(|i| numeric(&out, i))
                        .collect();
                    let charted: Vec<usize> = (0..out.columns.len())
                        .filter(|&i| i == 0 || (nums[i] && out.columns[i].contains("MB")))
                        .collect();
                    let chart_cols: Vec<Column> = charted
                        .iter()
                        .map(|&i| Column {
                            name: out.columns[i].clone(),
                            data_type: String::new(),
                        })
                        .collect();
                    let chart_rows: Vec<Vec<Option<String>>> = out
                        .rows
                        .iter()
                        .map(|r| charted.iter().map(|&i| r.get(i).cloned().flatten()).collect())
                        .collect();
                    let chart_nums: Vec<bool> = charted.iter().map(|&i| i != 0).collect();
                    rsx! {
                        if chart && charted.len() > 1 {
                            div { class: "health-chart",
                                ResultChart {
                                    columns: chart_cols,
                                    rows: chart_rows,
                                    numeric: chart_nums,
                                    on_close: move |_| {},
                                }
                            }
                        }
                        div { class: "health-table-wrap",
                            table { class: "health-table",
                                thead {
                                    tr {
                                        for (j, c) in out.columns.iter().enumerate() {
                                            th { key: "{j}", class: if nums[j] { "num" } else { "" }, "{c}" }
                                        }
                                    }
                                }
                                tbody {
                                    for (r, row) in out.rows.iter().enumerate() {
                                        tr { key: "{r}",
                                            for (j, v) in row.iter().enumerate() {
                                                td {
                                                    key: "{j}",
                                                    class: if nums.get(j) == Some(&true) { "num" } else if out.columns[j] == "query" { "health-query" } else { "" },
                                                    title: if out.columns[j] == "query" { v.clone().unwrap_or_default() } else { String::new() },
                                                    {v.clone().unwrap_or_else(|| "NULL".into())}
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

    #[tokio::test]
    async fn reads_sqlite_health() {
        let path = std::env::temp_dir().join(format!("nidoran-health-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        pool.run("main", "CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT); CREATE INDEX t_v ON t (v)").await.unwrap();
        let sections = pool.health(Engine::Sqlite, "main").await;
        let overview = sections[0].result.as_ref().unwrap();
        assert_eq!(overview.columns.len(), 5);
        assert_eq!(overview.rows[0][3].as_deref(), Some("1"), "{overview:?}");
        assert_eq!(overview.rows[0][4].as_deref(), Some("1"));
        // dbstat depends on how SQLite was built: either sizes or the explanation.
        match &sections[1].result {
            Ok(out) => assert!(out.rows.iter().any(|r| r[0].as_deref() == Some("t"))),
            Err(e) => assert!(e.contains("dbstat"), "{e}"),
        }
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
