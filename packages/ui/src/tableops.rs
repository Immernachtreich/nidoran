//! Table actions from the sidebar menu (drop, rename, truncate, backup), each behind
//! a confirmation dialog that shows the SQL it will run.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    app::AppState,
    db::{quote_ident, quote_mysql, relation, Engine, TableRef},
    sql,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TableAction {
    Drop,
    Rename,
    Truncate,
    Backup,
}

impl TableAction {
    fn title(self, view: bool) -> &'static str {
        match (self, view) {
            (TableAction::Drop, true) => "Drop view",
            (TableAction::Drop, false) => "Drop table",
            (TableAction::Rename, true) => "Rename view",
            (TableAction::Rename, false) => "Rename table",
            (TableAction::Truncate, _) => "Truncate table",
            (TableAction::Backup, _) => "Create table backup",
        }
    }

    /// Destructive: confirmed by typing the table's name.
    fn destructive(self) -> bool {
        matches!(self, TableAction::Drop | TableAction::Truncate)
    }
}

fn quote(engine: Engine, name: &str) -> String {
    if engine == Engine::MySql { quote_mysql(name) } else { quote_ident(name) }
}

/// `table` with its name swapped for `name`, in the same schema/database.
fn sibling(table: &TableRef, name: &str) -> TableRef {
    TableRef { name: name.into(), ..table.clone() }
}

/// Statements for `action`. `name` is the new name (Rename) or the backup's name (Backup).
/// `materialized`: a Postgres materialized view, which DROP/ALTER must name as such.
pub fn action_sql(engine: Engine, table: &TableRef, view: bool, materialized: bool, action: TableAction, name: &str) -> Vec<String> {
    let rel = relation(engine, table);
    let kind = match (view, materialized) {
        (true, true) => "MATERIALIZED VIEW",
        (true, false) => "VIEW",
        _ => "TABLE",
    };
    match action {
        TableAction::Drop => vec![format!("DROP {kind} {rel};")],
        TableAction::Truncate => match engine {
            // SQLite has no TRUNCATE; an unqualified DELETE is its fast path.
            Engine::Sqlite => vec![format!("DELETE FROM {rel};")],
            _ => vec![format!("TRUNCATE TABLE {rel};")],
        },
        TableAction::Rename => match engine {
            Engine::MySql => vec![format!("RENAME TABLE {rel} TO {};", relation(engine, &sibling(table, name)))],
            // Postgres and SQLite take a bare new name; it stays in the same schema.
            _ => vec![format!("ALTER {kind} {rel} RENAME TO {};", quote(engine, name))],
        },
        TableAction::Backup => {
            let copy = relation(engine, &sibling(table, name));
            match engine {
                Engine::Postgres => vec![
                    format!("CREATE TABLE {copy} (LIKE {rel} INCLUDING ALL);"),
                    format!("INSERT INTO {copy} SELECT * FROM {rel};"),
                ],
                Engine::MySql => {
                    vec![format!("CREATE TABLE {copy} LIKE {rel};"), format!("INSERT INTO {copy} SELECT * FROM {rel};")]
                }
                // SQLite has no CREATE TABLE … LIKE: columns and data copy, constraints don't.
                // Redis and MongoDB never get here (no SQL pool).
                Engine::Sqlite | Engine::Redis | Engine::Mongo => vec![format!("CREATE TABLE {copy} AS SELECT * FROM {rel};")],
            }
        }
    }
}

/// Confirmation for a table action. `on_done` gets the table's new name after a rename,
/// None otherwise.
#[component]
pub fn TableActionDialog(
    conn: u64,
    table: TableRef,
    view: bool,
    #[props(default)] materialized: bool,
    action: TableAction,
    on_close: EventHandler<()>,
    on_done: EventHandler<Option<String>>,
) -> Element {
    let state = use_context::<AppState>();
    let initial = match action {
        TableAction::Rename => table.name.clone(),
        TableAction::Backup => format!("{}_backup_{}", table.name, crate::export::today().replace('-', "")),
        _ => String::new(),
    };
    let mut input = use_signal(|| initial);
    let mut running = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    let Some(engine) = engine else { return rsx! {} };
    let typed = input.read().trim().to_string();
    let statements = action_sql(engine, &table, view, materialized, action, &typed).join("\n");
    let ready = match action {
        TableAction::Drop | TableAction::Truncate => typed == table.name,
        TableAction::Rename => !typed.is_empty() && typed != table.name,
        TableAction::Backup => !typed.is_empty() && typed != table.name,
    };
    let title = action.title(view);

    let run = {
        let table = table.clone();
        let sql = statements.clone();
        let typed = typed.clone();
        move || {
            if !ready || running() {
                return;
            }
            let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
            let (table, sql, typed) = (table.clone(), sql.clone(), typed.clone());
            running.set(true);
            error.set(None);
            spawn(async move {
                match pool.run(&table.database, &sql).await {
                    Ok(_) => on_done.call((action == TableAction::Rename).then_some(typed)),
                    Err(e) => {
                        error.set(Some(e));
                        running.set(false);
                    }
                }
            });
        }
    };

    rsx! {
        div {
            class: "modal-backdrop",
            // Closable while running too: a lock (say, an open transaction in a query tab)
            // can keep the statement waiting, and closing abandons it.
            onclick: move |_| {
                if !running() {
                    on_close.call(());
                }
            },
        }
        div {
            class: "modal table-action-modal",
            role: "dialog",
            aria_label: title,
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "{title}" }
                button {
                    class: "icon-btn",
                    title: if running() { "Stop waiting and close" } else { "Close" },
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            p { class: "modal-hint",
                match action {
                    TableAction::Drop => rsx! {
                        "This permanently deletes "
                        strong { "{table.display}" }
                        if view {
                            "."
                        } else {
                            " and all its rows."
                        }
                        " It can't be undone."
                    },
                    TableAction::Truncate => rsx! {
                        "This permanently deletes every row of "
                        strong { "{table.display}" }
                        ". The table itself stays. It can't be undone."
                    },
                    TableAction::Rename => rsx! {
                        "New name for "
                        strong { "{table.display}" }
                        ". Queries and views that use the old name will stop working."
                    },
                    TableAction::Backup => rsx! {
                        "Copies "
                        strong { "{table.display}" }
                        " with all its rows into a new table."
                        if engine == Engine::Sqlite {
                            " SQLite copies columns and data only, not keys, indexes or defaults."
                        }
                    },
                }
            }
            label { class: "field",
                span { class: "field-label",
                    match action {
                        TableAction::Drop | TableAction::Truncate => rsx! {
                            "Type "
                            code { "{table.name}" }
                            " to confirm"
                        },
                        TableAction::Rename => rsx! { "New name" },
                        TableAction::Backup => rsx! { "Backup table name" },
                    }
                }
                input {
                    r#type: "text",
                    value: "{input}",
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    disabled: running(),
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| input.set(e.value()),
                    onkeydown: {
                        let mut run = run.clone();
                        move |e: KeyboardEvent| {
                            if e.key() == Key::Enter {
                                run();
                            }
                        }
                    },
                }
            }
            if !typed.is_empty() || action.destructive() {
                pre { class: "sql-preview",
                    for t in sql::tokenize(&statements) {
                        span { class: t.kind.class(), "{&statements[t.start..t.end]}" }
                    }
                }
            }
            if let Some(e) = error() {
                div { class: "alert err",
                    Icon { icon: LdCircleAlert }
                    span { class: "pre-wrap", "{e}" }
                }
            }
            div { class: "actions",
                span { class: "spacer" }
                button {
                    class: "btn",
                    disabled: running(),
                    onclick: move |_| on_close.call(()),
                    "Cancel"
                }
                button {
                    class: if action.destructive() { "btn btn-danger-solid" } else { "btn btn-primary" },
                    disabled: !ready || running(),
                    onclick: {
                        let mut run = run.clone();
                        move |_| run()
                    },
                    if running() {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                    }
                    "{title}"
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(schema: Option<&str>, database: &str, name: &str) -> TableRef {
        TableRef { database: database.into(), schema: schema.map(Into::into), name: name.into(), display: name.into() }
    }

    /// Every action's SQL runs on a real (SQLite) database.
    #[tokio::test]
    async fn runs_on_sqlite() {
        use crate::db::{connect, ConnConfig};
        let path = std::env::temp_dir().join(format!("nidoran-ops-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, ..) = connect(&c).await.unwrap();
        pool.run("main", "create table t (id integer primary key, v text); insert into t values (1, 'a'), (2, 'b')")
            .await
            .unwrap();
        let t = table(None, "main", "t");
        let run = |action, name: &str| {
            let (pool, t) = (pool.clone(), t.clone());
            let sql = action_sql(Engine::Sqlite, &t, false, false, action, name).join("\n");
            async move { pool.run("main", &sql).await }
        };
        run(TableAction::Backup, "t_bak").await.unwrap();
        run(TableAction::Truncate, "").await.unwrap();
        let count = |sql: &'static str| {
            let pool = pool.clone();
            async move { pool.run("main", sql).await.unwrap().rows[0][0].clone() }
        };
        assert_eq!(count("select count(*) from t").await.as_deref(), Some("0"));
        assert_eq!(count("select count(*) from t_bak").await.as_deref(), Some("2"));
        let bak = table(None, "main", "t_bak");
        let sql = action_sql(Engine::Sqlite, &bak, false, false, TableAction::Rename, "t_old").join("\n");
        pool.run("main", &sql).await.unwrap();
        run(TableAction::Drop, "").await.unwrap();
        assert_eq!(
            count("select group_concat(name) from sqlite_master where type = 'table'").await.as_deref(),
            Some("t_old")
        );
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn builds_statements_per_engine() {
        let pg = table(Some("public"), "app", "Users");
        assert_eq!(action_sql(Engine::Postgres, &pg, false, false, TableAction::Drop, ""), [r#"DROP TABLE "public"."Users";"#]);
        assert_eq!(action_sql(Engine::Postgres, &pg, true, false, TableAction::Drop, ""), [r#"DROP VIEW "public"."Users";"#]);
        assert_eq!(action_sql(Engine::Postgres, &pg, true, true, TableAction::Drop, ""), [r#"DROP MATERIALIZED VIEW "public"."Users";"#]);
        assert_eq!(
            action_sql(Engine::Postgres, &pg, false, false, TableAction::Rename, "people"),
            [r#"ALTER TABLE "public"."Users" RENAME TO "people";"#]
        );
        assert_eq!(
            action_sql(Engine::Postgres, &pg, false, false, TableAction::Backup, "Users_bak"),
            [
                r#"CREATE TABLE "public"."Users_bak" (LIKE "public"."Users" INCLUDING ALL);"#,
                r#"INSERT INTO "public"."Users_bak" SELECT * FROM "public"."Users";"#,
            ]
        );

        let my = table(None, "shop", "order");
        assert_eq!(action_sql(Engine::MySql, &my, false, false, TableAction::Truncate, ""), ["TRUNCATE TABLE `shop`.`order`;"]);
        assert_eq!(
            action_sql(Engine::MySql, &my, false, false, TableAction::Rename, "orders"),
            ["RENAME TABLE `shop`.`order` TO `shop`.`orders`;"]
        );

        let lite = table(None, "main", "t");
        assert_eq!(action_sql(Engine::Sqlite, &lite, false, false, TableAction::Truncate, ""), [r#"DELETE FROM "main"."t";"#]);
        assert_eq!(
            action_sql(Engine::Sqlite, &lite, false, false, TableAction::Backup, "t2"),
            [r#"CREATE TABLE "main"."t2" AS SELECT * FROM "main"."t";"#]
        );
    }
}
