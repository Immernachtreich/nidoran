//! The row detail side panel of a table tab ("Details"): the row with the grid's cell
//! cursor as a list of fields, and its relationships, followed inline:
//! - "References": the rows its foreign keys point at.
//! - "Referenced by": the rows elsewhere whose foreign keys point at it, counted per key
//!   and expandable to list them.
//!
//! Clicking a related row shows it in the panel instead, with breadcrumbs back to the
//! grid's row. The panel follows the grid's cursor (the grid reports its row via
//! `data-track-row`); a new grid row starts the trail again.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdArrowUpRight, LdChevronDown, LdChevronRight, LdCircleAlert, LdCopy, LdCornerDownRight, LdLoaderCircle, LdX},
    Icon,
};

use crate::{
    app::AppState,
    db::{parse_filter, Column, Filter, Page, TableRef},
    refs::{find, Found},
    structure::ForeignKey,
    table::{filter_for, COPY_TEXT},
};

/// A row as (column name, value) pairs.
pub type NamedRow = Vec<(String, Option<String>)>;

/// Related rows listed under an expanded "Referenced by" entry.
const LISTED: usize = 20;

/// A row shown in the panel: where it is, and the filter (column, filter input) that
/// found it, for opening its table there.
#[derive(Clone, PartialEq, Debug)]
struct Crumb {
    table: TableRef,
    columns: Vec<Column>,
    values: NamedRow,
    label: String,
    filter: Vec<(String, String)>,
}

/// A foreign key of the row shown and the row it points at, as filters on that table.
#[derive(Clone, PartialEq)]
struct Outgoing {
    fk: ForeignKey,
    table: TableRef,
    filter: Vec<(String, String)>,
}

#[derive(Clone, PartialEq)]
struct Links {
    outgoing: Vec<Outgoing>,
    incoming: Result<Vec<Found>, String>,
}

/// The foreign keys of `row` (in `table`) whose columns all have values, as filters
/// that find the rows they point at.
fn outgoing(table: &TableRef, fks: &[ForeignKey], row: &NamedRow) -> Vec<Outgoing> {
    fks.iter()
        .filter_map(|fk| {
            let filter = fk
                .columns
                .iter()
                .zip(&fk.ref_columns)
                .map(|(c, rc)| Some((rc.clone(), filter_for(Some(row.iter().find(|(n, _)| n == c)?.1.clone()?)))))
                .collect::<Option<Vec<_>>>()?;
            let target = TableRef {
                database: table.database.clone(),
                schema: fk.ref_schema.clone(),
                name: fk.ref_name.clone(),
                display: fk.ref_table.clone(),
            };
            Some(Outgoing { fk: fk.clone(), table: target, filter })
        })
        .collect()
}

/// A short line for a row: its first few values.
fn summary(row: &[Option<String>]) -> String {
    let parts: Vec<String> = row.iter().flatten().take(3).map(|v| v.chars().take(40).collect()).collect();
    if parts.is_empty() { "(all NULL)".into() } else { parts.join(" · ") }
}

fn filters_of(filter: &[(String, String)]) -> Vec<Filter> {
    filter.iter().filter_map(|(c, input)| parse_filter(c, input)).collect()
}

#[component]
pub fn RowDetails(
    conn: u64,
    table: TableRef,
    columns: Vec<Column>,
    /// The grid's row, None before one is picked.
    values: ReadSignal<Option<NamedRow>>,
    label: String,
    on_close: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    // Rows followed from the grid's row, last one shown.
    let mut trail = use_signal(Vec::<Crumb>::new);
    // The "Referenced by" entry listed open, and its rows once loaded.
    let mut expanded = use_signal(|| None::<(usize, Option<Result<Page, String>>)>);
    // Why following a reference failed (shown until the next move).
    let mut follow_error = use_signal(|| None::<String>);
    // A new grid row starts over.
    use_effect(move || {
        values();
        trail.write().clear();
        expanded.set(None);
        follow_error.set(None);
    });
    let base = {
        let (table, columns, label) = (table.clone(), columns.clone(), label.clone());
        move |values: NamedRow| Crumb { table: table.clone(), columns: columns.clone(), values, label: label.clone(), filter: Vec::new() }
    };
    let current = {
        let base = base.clone();
        use_memo(move || trail.read().last().cloned().or_else(|| values().map(&base)))
    };
    let links = use_resource(move || async move {
        let cur = current()?;
        // Arrowing through rows restarts this; only the row stopped on is looked up.
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql())?;
        let fks = pool.structure(&cur.table).await.map(|s| s.foreign_keys).unwrap_or_default();
        let incoming = find(state, conn, cur.table.clone(), cur.values.clone()).await;
        Some(Links { outgoing: outgoing(&cur.table, &fks, &cur.values), incoming })
    });

    // Show a related row (`values` of `table`) in the panel.
    let push = move |crumb: Crumb| {
        let (mut trail, mut expanded, mut follow_error) = (trail, expanded, follow_error);
        trail.write().push(crumb);
        expanded.set(None);
        follow_error.set(None);
    };
    // Follow a foreign key to the row it points at.
    let follow = move |o: Outgoing| {
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        spawn(async move {
            let mut follow_error = follow_error;
            match pool.page(&o.table, 0, &filters_of(&o.filter), None, &[]).await {
                Ok(page) => match page.rows.into_iter().next() {
                    Some(row) => {
                        let values = page.columns.iter().map(|c| c.name.clone()).zip(row).collect();
                        let label = format!("{} via {}", o.table.display, o.fk.columns.join(", "));
                        push(Crumb { table: o.table, columns: page.columns, values, label, filter: o.filter });
                    }
                    None => follow_error.set(Some(format!("No row in {} matches", o.table.display))),
                },
                Err(e) => follow_error.set(Some(e)),
            }
        });
    };
    // List (or stop listing) the rows of a "Referenced by" entry.
    let expand = move |i: usize, f: Found| {
        let mut expanded = expanded;
        if expanded.peek().as_ref().is_some_and(|(at, _)| *at == i) {
            expanded.set(None);
            return;
        }
        let Some(filter) = f.filter else { return };
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        expanded.set(Some((i, None)));
        spawn(async move {
            let page = pool.page(&f.reference.table, 0, &filters_of(&filter), None, &[]).await;
            if expanded.peek().as_ref().is_some_and(|(at, p)| *at == i && p.is_none()) {
                expanded.set(Some((i, Some(page))));
            }
        });
    };

    let shown = current();
    let crumbs = trail();
    rsx! {
        aside { class: "row-details", aria_label: "Row details",
            div { class: "row-details-head",
                span { class: "section-label", "Row details" }
                span { class: "spacer" }
                button { class: "icon-btn", title: "Close the details", onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            if !crumbs.is_empty() {
                nav { class: "crumbs", aria_label: "Followed rows",
                    button {
                        class: "crumb",
                        title: "Back to the grid's row",
                        onclick: move |_| {
                            trail.write().clear();
                            expanded.set(None);
                        },
                        "{label}"
                    }
                    for (i, c) in crumbs.iter().enumerate() {
                        span { key: "{i}", class: "crumb-step",
                            Icon { icon: LdChevronRight, class: "crumb-sep" }
                            button {
                                class: if i + 1 == crumbs.len() { "crumb current" } else { "crumb" },
                                onclick: move |_| {
                                    trail.write().truncate(i + 1);
                                    expanded.set(None);
                                },
                                "{c.label}"
                            }
                        }
                    }
                }
            }
            match shown {
                None => rsx! {
                    p { class: "empty", "Click a row to see it here" }
                },
                Some(cur) => rsx! {
                    if !crumbs.is_empty() {
                        div { class: "row-details-table",
                            span { class: "muted", "{cur.table.display}" }
                            button {
                                class: "btn",
                                title: "Open {cur.table.display} in a tab, filtered to this row",
                                onclick: {
                                    let cur = cur.clone();
                                    move |_| state.open_filtered(conn, cur.table.clone(), cur.filter.clone())
                                },
                                Icon { icon: LdArrowUpRight }
                                "Open"
                            }
                        }
                    }
                    if let Some(e) = follow_error() {
                        div { class: "alert err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    }
                    dl { class: "row-fields",
                        for (i, (name, value)) in cur.values.iter().cloned().enumerate() {
                            {
                                let ty = cur.columns.get(i).map(|c| c.data_type.clone()).unwrap_or_default();
                                let copy = serde_json::to_string(&value.clone().unwrap_or_default()).unwrap_or_default();
                                rsx! {
                                    div { key: "{i}", class: "row-field",
                                        dt {
                                            span { class: "col-name", "{name}" }
                                            span { class: "col-type", "{ty}" }
                                            button {
                                                class: "icon-btn",
                                                title: "Copy the value",
                                                onclick: move |_| {
                                                    let _ = document::eval(&format!("{COPY_TEXT}({copy})"));
                                                },
                                                Icon { icon: LdCopy }
                                            }
                                        }
                                        match value {
                                            Some(v) => rsx! {
                                                dd { "{v}" }
                                            },
                                            None => rsx! {
                                                dd { class: "null", "NULL" }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                    }
                    match &*links.read() {
                        Some(Some(l)) => rsx! {
                            if !l.outgoing.is_empty() {
                                p { class: "section-label", "References" }
                                div { class: "refs-list",
                                    for (i, o) in l.outgoing.iter().cloned().enumerate() {
                                        {
                                            let keys = o.filter.iter().map(|(c, v)| format!("{c} {v}")).collect::<Vec<_>>().join(", ");
                                            rsx! {
                                                button {
                                                    key: "{i}",
                                                    class: "refs-item",
                                                    title: "Show the row this one points at",
                                                    onclick: {
                                                        let o = o.clone();
                                                        move |_| follow(o.clone())
                                                    },
                                                    span { class: "refs-table", "{o.table.display}" }
                                                    span { class: "muted", "{keys}" }
                                                    span { class: "spacer" }
                                                    Icon { icon: LdChevronRight }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            p { class: "section-label", "Referenced by" }
                            match &l.incoming {
                                Err(e) => rsx! {
                                    div { class: "alert err",
                                        Icon { icon: LdCircleAlert }
                                        span { "{e}" }
                                    }
                                },
                                Ok(list) if list.is_empty() => rsx! {
                                    p { class: "empty", "No foreign keys point at this table" }
                                },
                                Ok(list) => rsx! {
                                    div { class: "refs-list",
                                        for (i, f) in list.iter().cloned().enumerate() {
                                            {
                                                let none = matches!(f.count.as_deref(), Ok("0")) || f.filter.is_none();
                                                let open = expanded.read().as_ref().filter(|(at, _)| *at == i).map(|(_, p)| p.clone());
                                                let keys = f.reference.columns.join(", ");
                                                let target = f.reference.table.clone();
                                                let filter = f.filter.clone().unwrap_or_default();
                                                rsx! {
                                                    div { key: "{i}", class: "refs-group",
                                                        button {
                                                            class: "refs-item",
                                                            disabled: none,
                                                            title: if none { "No rows refer to this one" } else { "List the rows that refer to this one" },
                                                            onclick: {
                                                                let f = f.clone();
                                                                move |_| expand(i, f.clone())
                                                            },
                                                            if open.is_some() {
                                                                Icon { icon: LdChevronDown }
                                                            } else {
                                                                Icon { icon: LdChevronRight }
                                                            }
                                                            span { class: "refs-table", "{f.reference.table.display}" }
                                                            span { class: "muted", "({keys})" }
                                                            span { class: "spacer" }
                                                            match &f.count {
                                                                Ok(n) => rsx! {
                                                                    span { class: "muted num", "{n}" }
                                                                },
                                                                Err(e) => rsx! {
                                                                    span { class: "history-err", title: "{e}", "failed" }
                                                                },
                                                            }
                                                        }
                                                        match open {
                                                            None => rsx! {},
                                                            Some(None) => rsx! {
                                                                div { class: "table-note",
                                                                    Icon { icon: LdLoaderCircle, class: "spin" }
                                                                    "Loading rows…"
                                                                }
                                                            },
                                                            Some(Some(Err(e))) => rsx! {
                                                                div { class: "alert err",
                                                                    Icon { icon: LdCircleAlert }
                                                                    span { "{e}" }
                                                                }
                                                            },
                                                            Some(Some(Ok(page))) => rsx! {
                                                                div { class: "refs-rows",
                                                                    for (ri, row) in page.rows.iter().take(LISTED).cloned().enumerate() {
                                                                        {
                                                                            let crumb = Crumb {
                                                                                table: target.clone(),
                                                                                columns: page.columns.clone(),
                                                                                values: page.columns.iter().map(|c| c.name.clone()).zip(row.clone()).collect(),
                                                                                label: format!("{} row {}", target.display, ri + 1),
                                                                                filter: filter.clone(),
                                                                            };
                                                                            rsx! {
                                                                                button {
                                                                                    key: "{ri}",
                                                                                    class: "refs-row",
                                                                                    title: "Show this row",
                                                                                    onclick: move |_| push(crumb.clone()),
                                                                                    Icon { icon: LdCornerDownRight }
                                                                                    span { "{summary(&row)}" }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                    button {
                                                                        class: "refs-row more",
                                                                        title: "Open {target.display} filtered to these rows",
                                                                        onclick: {
                                                                            let (target, filter) = (target.clone(), filter.clone());
                                                                            move |_| state.open_filtered(conn, target.clone(), filter.clone())
                                                                        },
                                                                        Icon { icon: LdArrowUpRight }
                                                                        if page.rows.len() > LISTED || page.has_more {
                                                                            "Open all in a tab"
                                                                        } else {
                                                                            "Open in a tab"
                                                                        }
                                                                    }
                                                                }
                                                            },
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                },
                            }
                        },
                        Some(None) => rsx! {},
                        None => rsx! {
                            div { class: "table-note",
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Looking up relationships…"
                            }
                        },
                    }
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_foreign_keys_with_values() {
        let fk = |cols: &[&str], refs: &[&str]| ForeignKey {
            name: "fk".into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            ref_table: "users".into(),
            ref_schema: None,
            ref_name: "users".into(),
            ref_columns: refs.iter().map(|c| c.to_string()).collect(),
            on_update: String::new(),
            on_delete: String::new(),
        };
        let table = TableRef { database: "d".into(), schema: None, name: "orders".into(), display: "orders".into() };
        let row: NamedRow = vec![("id".into(), Some("1".into())), ("user_id".into(), Some("7".into())), ("other".into(), None)];
        let out = outgoing(&table, &[fk(&["user_id"], &["id"]), fk(&["other"], &["id"])], &row);
        assert_eq!(out.len(), 1, "a NULL key points nowhere");
        assert_eq!(out[0].filter, vec![("id".to_string(), "=7".to_string())]);
        assert_eq!(out[0].table.name, "users");
        assert_eq!(summary(&[None, Some("a".into()), Some("b".into())]), "a · b");
    }
}
