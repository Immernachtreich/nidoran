//! "Referenced by": the rows in other tables (or this one) whose foreign keys point at a
//! row, counted per key, each opening its table filtered to them.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdArrowUpRight, LdCircleAlert, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    app::AppState,
    db::{Filter, FilterOp, TableRef},
    structure::Reference,
    table::filter_for,
};

/// The filters on `r.table` that pick the rows referring to a row with `values` (column
/// name → value), as (column, filter input); None if a referenced column is NULL or
/// missing, since such a key can't be referred to.
pub fn filters(r: &Reference, values: &[(String, Option<String>)]) -> Option<Vec<(String, String)>> {
    r.columns
        .iter()
        .zip(&r.ref_columns)
        .map(|(c, rc)| {
            let v = values.iter().find(|(n, _)| n == rc)?.1.clone()?;
            Some((c.clone(), filter_for(Some(v))))
        })
        .collect()
}

/// One referencing key and how many rows use it.
#[derive(Clone, PartialEq)]
struct Found {
    reference: Reference,
    filter: Option<Vec<(String, String)>>,
    count: Result<String, String>,
}

/// The "Referenced by" dialog for the row of `table` with `values`; `title` names the row.
#[component]
pub fn ReferencedBy(conn: u64, table: TableRef, values: Vec<(String, Option<String>)>, title: String, on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let found = use_resource(move || {
        let (table, values) = (table.clone(), values.clone());
        async move {
            let pool = state.sessions.peek().get(&conn).map(|s| s.pool.clone()).ok_or("Not connected")?;
            let refs = pool.referencing(&table).await?;
            let counts = refs.into_iter().map(|reference| {
                let pool = pool.clone();
                let filter = filters(&reference, &values);
                async move {
                    let count = match &filter {
                        None => Ok("0".to_string()),
                        Some(f) => {
                            let exact: Vec<Filter> = f
                                .iter()
                                .map(|(c, input)| Filter {
                                    column: c.clone(),
                                    op: FilterOp::Eq,
                                    values: vec![input.trim_start_matches('=').to_string()],
                                })
                                .collect();
                            pool.aggregate(&reference.table, &exact, &[], &[])
                                .await
                                .map(|o| o.rows.first().and_then(|r| r.first().cloned().flatten()).unwrap_or_default())
                        }
                    };
                    Found { reference, filter, count }
                }
            });
            Ok::<_, String>(futures_util::future::join_all(counts).await)
        }
    });

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal refs-dialog",
            role: "dialog",
            aria_label: "Referenced by",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Referenced by" }
                span { class: "muted", "{title}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close (Esc)",
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            match &*found.read() {
                None => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Looking for foreign keys…"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok(list)) if list.is_empty() => rsx! {
                    p { class: "empty", "No foreign keys point at this table" }
                },
                Some(Ok(list)) => rsx! {
                    div { class: "refs-list",
                        for (i, f) in list.iter().cloned().enumerate() {
                            {
                                let none = matches!(f.count.as_deref(), Ok("0"));
                                let open = f.filter.clone().filter(|_| !none);
                                let target = f.reference.table.clone();
                                let keys = f.reference.columns.join(", ");
                                rsx! {
                                    button {
                                        key: "{i}",
                                        class: "refs-item",
                                        disabled: open.is_none(),
                                        title: if open.is_some() { "Open {target.display} filtered to these rows" } else { "No rows refer to this one" },
                                        onclick: move |_| {
                                            if let Some(filter) = open.clone() {
                                                state.open_filtered(conn, target.clone(), filter);
                                                on_close.call(());
                                            }
                                        },
                                        span { class: "refs-table", "{f.reference.table.display}" }
                                        span { class: "muted", "({keys})" }
                                        span { class: "spacer" }
                                        match &f.count {
                                            Ok(n) => rsx! {
                                                span { class: "muted num",
                                                    "{n} row"
                                                    if n != "1" {
                                                        "s"
                                                    }
                                                }
                                            },
                                            Err(e) => rsx! {
                                                span { class: "history-err", title: "{e}", "failed" }
                                            },
                                        }
                                        Icon { icon: LdArrowUpRight }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_rows_that_refer_to_a_row() {
        let path = std::env::temp_dir().join(format!("nidoran-refs-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: crate::db::Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        pool.run(
            "main",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT); \
             CREATE TABLE orders (id INTEGER PRIMARY KEY, user_id INTEGER REFERENCES users); \
             CREATE TABLE notes (a INTEGER, b TEXT, FOREIGN KEY (a, b) REFERENCES users (id, name)); \
             CREATE TABLE other (x INTEGER)",
        )
        .await
        .unwrap();
        let users = TableRef { database: "main".into(), schema: None, name: "users".into(), display: "users".into() };
        let refs = pool.referencing(&users).await.unwrap();
        let shape: Vec<(&str, Vec<String>, Vec<String>)> =
            refs.iter().map(|r| (r.table.name.as_str(), r.columns.clone(), r.ref_columns.clone())).collect();
        assert_eq!(
            shape,
            [
                ("notes", vec!["a".to_string(), "b".to_string()], vec!["id".to_string(), "name".to_string()]),
                ("orders", vec!["user_id".to_string()], vec!["id".to_string()]),
            ]
        );
        let row = vec![("id".to_string(), Some("7".to_string())), ("name".to_string(), None)];
        assert_eq!(filters(&refs[1], &row), Some(vec![("user_id".to_string(), "=7".to_string())]));
        assert_eq!(filters(&refs[0], &row), None, "a NULL key column can't be referred to");
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
