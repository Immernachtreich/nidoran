//! Grid for a raw query's result. The rows are already in memory, so sorting and
//! filtering happen here rather than in SQL. Filters use the table grid's syntax.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::atomic::Ordering as AtomicOrdering,
};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCalendarDays,LdArrowDown, LdArrowUp, LdChevronDown, LdBarChart3, LdColumns3, LdFlaskConical, LdFilterX},
    Icon,
};

use crate::{
    datepicker::{is_date_type, DatePicker},
    app::AppState,
    cellview::{CellView, CellViewer},
    chart::ResultChart,
    db::{parse_filter, Column, Filter, FilterOp, QueryOutput, Sort},
    json::{looks_like_json, JsonCell, JsonDoc},
    table::{filter_for, FilterInput, grid_channel, ColumnMenu, ColumnsPanel, GridAction, FLASH, NEXT_GRID_ID},
};

/// Result rows with the header tools of a table tab. Mount it afresh per run (key it):
/// sort, filters and hidden columns belong to one result.
/// With `on_row`, the row whose cell gets focus (click or arrow keys) is reported, as an
/// index into `out.rows`; `current` is highlighted.
// shortcut: hidden columns and filters are keyed by column name, so two result columns
// with the same name (e.g. `id` from a join) share them. Key by index if that bites.
#[component]
pub fn ResultGrid(
    out: QueryOutput,
    summary: String,
    conn: u64,
    database: String,
    #[props(default)] on_row: Option<EventHandler<usize>>,
    #[props(default)] current: Option<usize>,
) -> Element {
    let state = use_context::<AppState>();
    let mut sort = use_signal(|| None::<Sort>);
    let mut menu = use_signal(|| None::<usize>);
    // Column profile, worked out from the rows that pass the filters.
    let profiling = use_signal(|| None::<(String, crate::profile::Profile)>);
    // "To scratch" dialog (scratch.rs).
    let mut to_scratch = use_signal(|| false);
    // Column whose date picker is open.
    let mut date_pick = use_signal(|| None::<usize>);
    let hidden = use_signal(HashSet::<String>::new);
    let mut filter_text = use_signal(HashMap::<String, String>::new);
    let applied = use_signal(HashMap::<String, String>::new);
    let flash = use_signal(|| None::<String>);
    let grid_id = use_hook(|| NEXT_GRID_ID.fetch_add(1, AtomicOrdering::Relaxed));
    crate::table::use_grid_cleanup(grid_id);
    let mut panel_open = state.columns_panel_open;

    let columns: Vec<Column> = out
        .columns
        .iter()
        .enumerate()
        .map(|(i, name)| Column { name: name.clone(), data_type: out.types.get(i).cloned().unwrap_or_default().to_lowercase() })
        .collect();
    let numeric: Vec<bool> = (0..columns.len()).map(|ci| is_numeric_column(&out.rows, ci)).collect();

    // Rows that pass every filter, in display order.
    let filters: Vec<(usize, Filter)> = applied
        .read()
        .iter()
        .filter_map(|(name, input)| Some((columns.iter().position(|c| &c.name == name)?, parse_filter(name, input)?)))
        .collect();
    let mut order: Vec<usize> = (0..out.rows.len())
        .filter(|&r| filters.iter().all(|(ci, f)| matches(f, out.rows[r][*ci].as_deref(), numeric[*ci])))
        .collect();
    if let Some(s) = sort.read().as_ref() {
        if let Some(ci) = columns.iter().position(|c| c.name == s.column) {
            order.sort_by(|&a, &b| {
                let ord = compare(out.rows[a][ci].as_deref(), out.rows[b][ci].as_deref(), numeric[ci]);
                // NULLs stay last either way.
                match (out.rows[a][ci].is_none(), out.rows[b][ci].is_none(), s.descending) {
                    (false, false, true) => ord.reverse(),
                    _ => ord,
                }
            });
        }
    }

    let apply = move || {
        let mut applied = applied;
        applied.set(filter_text.peek().clone());
    };
    let focus_column = move |name: String| {
        let (mut hidden, mut flash) = (hidden, flash);
        hidden.write().remove(&name);
        flash.set(Some(name.clone()));
        let index = js_string(&name);
        spawn(async move {
            let _ = document::eval(&format!(
                "setTimeout(() => document.querySelector('[data-grid=\"{grid_id}\"] [data-col=\"' + CSS.escape({index}) + '\"]')?.scrollIntoView({{block: 'nearest', inline: 'center', behavior: 'smooth'}}), 30)"
            ));
            tokio::time::sleep(FLASH).await;
            if flash.peek().as_deref() == Some(name.as_str()) {
                flash.set(None);
            }
        });
    };

    // Actions from the right-click menu and shortcuts (`GRID_NAV`); row edits don't apply here.
    let values = use_signal(|| out.rows.clone());
    let names = use_signal(|| out.columns.clone());
    let types = use_signal(|| out.types.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>());
    // Kept in step with new rows for the same grid (Server activity refreshes in place), so
    // the menu actions read what's on screen.
    if *values.peek() != out.rows || *names.peek() != out.columns {
        let (mut values, mut names, mut types) = (values, names, types);
        values.set(out.rows.clone());
        names.set(out.columns.clone());
        types.set(out.types.iter().map(|t| t.to_lowercase()).collect());
    }
    let viewing = use_signal(|| None::<CellView>);
    let mut chart_open = use_signal(|| false);
    use_future(move || async move {
        let mut channel = grid_channel(grid_id);
        while let Ok(m) = channel.recv::<GridAction>().await {
            let (mut hidden, mut filter_text, mut panel_open) = (hidden, filter_text, state.columns_panel_open);
            let name = m.ci.and_then(|ci| names.peek().get(ci).cloned());
            match (m.a.as_str(), name) {
                ("panel", _) => panel_open.toggle(),
                ("row", _) => {
                    if let (Some(on_row), Some(&r)) = (on_row, m.rows.first()) {
                        on_row.call(r);
                    }
                }
                ("hide", Some(name)) => {
                    hidden.write().insert(name);
                }
                ("filter", Some(name)) => {
                    let value = m.rows.first().and_then(|&r| values.peek().get(r)?.get(m.ci?).cloned());
                    if let Some(value) = value {
                        filter_text.write().insert(name, filter_for(value));
                        apply();
                    }
                }
                ("clearfilter", _) => {
                    filter_text.write().clear();
                    apply();
                }
                // Query results hold what was fetched (long values cut at 500 characters).
                ("view", Some(name)) => {
                    let (Some(&r), Some(ci)) = (m.rows.first(), m.ci) else { continue };
                    let value = values.peek().get(r).and_then(|row| row.get(ci).cloned()).flatten();
                    let data_type = types.peek().get(ci).cloned().unwrap_or_default();
                    let mut viewing = viewing;
                    viewing.set(Some(CellView {
                        title: format!("{name} · row {}", r + 1),
                        column: Column { name, data_type },
                        value: Some(Ok(value)),
                    }));
                }
                _ => {}
            }
        }
    });

    let active_filters = filters.len();
    let shown: Vec<bool> = columns.iter().map(|c| !hidden.read().contains(&c.name)).collect();
    // Other rows or columns on screen: GRID_NAV drops the cell selection (see `TableView`).
    let generation = crate::table::grid_generation(|h| {
        use std::hash::Hash;
        order.hash(h);
        out.columns.hash(h);
        shown.hash(h);
    });
    let flashing = flash.read().clone();
    let shown_rows = if active_filters > 0 { format!(" · {} shown", order.len()) } else { String::new() };

    let mut viewing = viewing;
    let mut profiling = profiling;
    let chart_rows: Vec<Vec<Option<String>>> =
        if chart_open() { order.iter().map(|&r| out.rows[r].clone()).collect() } else { Vec::new() };
    rsx! {
        if let Some(view) = viewing() {
            CellViewer { view, on_close: move |_| viewing.set(None) }
        }
        if to_scratch() {
            crate::scratch::SendToScratch {
                name: "result",
                source: crate::scratch::Source::Rows {
                    names: columns.iter().map(|c| c.name.clone()).collect(),
                    rows: order.iter().map(|&r| out.rows[r].clone()).collect(),
                },
                on_close: move |_| to_scratch.set(false),
            }
        }
        if let Some((column, p)) = profiling() {
            crate::profile::ProfileDialog { column, profile: Some(Ok(p)), on_close: move |_| profiling.set(None) }
        }
        div { class: "result-bar muted num",
            span { "{summary}{shown_rows}" }
            span { class: "spacer" }
            crate::table::CardsToggle {}
            button {
                class: "icon-btn",
                title: "Copy these rows to the scratch database, to join them with rows from other connections",
                disabled: out.columns.is_empty(),
                onclick: move |_| to_scratch.set(true),
                Icon { icon: LdFlaskConical }
            }
            button {
                class: if chart_open() { "icon-btn on" } else { "icon-btn" },
                title: if chart_open() { "Hide chart" } else { "Chart these rows" },
                disabled: !numeric.iter().any(|n| *n),
                onclick: move |_| chart_open.toggle(),
                Icon { icon: LdBarChart3 }
            }
            button {
                class: if panel_open() { "icon-btn on" } else { "icon-btn" },
                title: if panel_open() { "Hide columns panel" } else { "Show columns panel" },
                onclick: move |_| panel_open.toggle(),
                Icon { icon: LdColumns3 }
            }
        }
        if chart_open() {
            ResultChart {
                columns: columns.clone(),
                rows: chart_rows,
                numeric: numeric.clone(),
                on_close: move |_| chart_open.set(false),
            }
        }
        div { class: "table-body",
            ColumnsPanel {
                columns: columns.clone(),
                hidden,
                filter_text,
                applied,
                on_apply: move |_| apply(),
                on_focus: focus_column,
            }
            div {
                class: "grid-wrap",
                class: if (state.cards)() { "cards" },
                "data-grid": "{grid_id}",
                "data-kind": "result",
                "data-track-row": on_row.is_some().then_some("true"),
                "data-filtered": "{active_filters > 0}",
                table { class: "grid",
                    thead {
                        tr {
                            th { class: "rownum",
                                if on_row.is_none() {
                                    crate::table::ColumnsToggle {}
                                }
                                if active_filters > 0 {
                                    button {
                                        class: "icon-btn",
                                        title: "Clear filters",
                                        onclick: move |_| {
                                            filter_text.write().clear();
                                            apply();
                                        },
                                        Icon { icon: LdFilterX }
                                    }
                                } else {
                                    "#"
                                }
                            }
                            for (ci, c) in columns.iter().cloned().enumerate() {
                                if shown[ci] {
                                    th {
                                        key: "{ci}",
                                        "data-col": "{c.name}",
                                        "data-ci": "{ci}",
                                        // Selection stats sum numeric columns only (GRID_NAV).
                                        "data-num": "{numeric[ci]}",
                                        class: if flashing.as_ref() == Some(&c.name) { "flash" },
                                        class: if menu() == Some(ci) { "menu-open" },
                                        class: if date_pick() == Some(ci) { "menu-open" },
                                        div {
                                            class: "col-head",
                                            title: "{c.name} · {c.data_type}",
                                            span { class: "col-name", "{c.name}" }
                                            span { class: "col-type", "{c.data_type}" }
                                            match sort.read().as_ref().filter(|s| s.column == c.name) {
                                                Some(s) if s.descending => rsx! {
                                                    span { class: "sort-mark", title: "Sorted descending",
                                                        Icon { icon: LdArrowDown }
                                                    }
                                                },
                                                Some(_) => rsx! {
                                                    span { class: "sort-mark", title: "Sorted ascending",
                                                        Icon { icon: LdArrowUp }
                                                    }
                                                },
                                                None => rsx! {},
                                            }
                                            button {
                                                class: if menu() == Some(ci) { "icon-btn col-menu-btn on" } else { "icon-btn col-menu-btn" },
                                                title: "Column options",
                                                onclick: move |_| menu.set(if menu() == Some(ci) { None } else { Some(ci) }),
                                                Icon { icon: LdChevronDown }
                                            }
                                        }
                                        if menu() == Some(ci) {
                                            ColumnMenu {
                                                column: c.name.clone(),
                                                sorted: sort.read().as_ref().filter(|s| s.column == c.name).map(|s| s.descending),
                                                on_sort: move |order: Option<Sort>| {
                                                    sort.set(order);
                                                    menu.set(None);
                                                },
                                                on_close: move |_| menu.set(None),
                                                on_profile: {
                                                    let (name, numeric, shown_rows): (String, bool, Vec<Vec<Option<String>>>) =
                                                        (c.name.clone(), numeric[ci], order.iter().map(|&r| out.rows[r].clone()).collect());
                                                    move |_| profiling.set(Some((name.clone(), crate::profile::for_rows(&shown_rows, ci, numeric))))
                                                },
                                            }
                                        }
                                        FilterInput {
                                            column: c.name.clone(),
                                            filter_text,
                                            applied,
                                            on_apply: move |_| apply(),
                                        }
                                        if is_date_type(&c.data_type) {
                                            button {
                                                class: if date_pick() == Some(ci) { "icon-btn date-btn on" } else { "icon-btn date-btn" },
                                                title: "Pick a day or a range",
                                                onclick: move |_| date_pick.set(if date_pick() == Some(ci) { None } else { Some(ci) }),
                                                Icon { icon: LdCalendarDays }
                                            }
                                            if date_pick() == Some(ci) {
                                                DatePicker {
                                                    value: filter_text.read().get(&c.name).cloned().unwrap_or_default(),
                                                    on_pick: {
                                                        let name = c.name.clone();
                                                        move |v: String| {
                                                            if v.is_empty() {
                                                                filter_text.write().remove(&name);
                                                            } else {
                                                                filter_text.write().insert(name.clone(), v);
                                                            }
                                                            date_pick.set(None);
                                                            apply();
                                                        }
                                                    },
                                                    on_close: move |_| date_pick.set(None),
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    tbody { "data-gen": "{generation}",
                        for (n, &r) in order.iter().enumerate() {
                            tr {
                                key: "{r}",
                                "data-row": "{r}",
                                class: if current == Some(r) { "current-row" },
                                td { class: "rownum", "{n + 1}" }
                                for (ci, cell) in out.rows[r].iter().enumerate() {
                                    if shown[ci] {
                                        if let Some(value) = cell.as_ref().filter(|v| looks_like_json(v)) {
                                            JsonCell {
                                                class: if flashing.as_ref() == Some(&columns[ci].name) { "flash" } else { "" },
                                                doc: JsonDoc {
                                                    error: None,
                                                    conn,
                                                    database: database.clone(),
                                                    title: format!("{} · row {}", columns[ci].name, r + 1),
                                                    text: value.clone(),
                                                    on_save: None,
                                                },
                                            }
                                        } else if let Some(value) = cell {
                                            td {
                                                class: if flashing.as_ref() == Some(&columns[ci].name) { "flash" },
                                                class: if numeric[ci] { "num-cell" },
                                                tabindex: "-1",
                                                // Copied, it isn't the whole value (see the paste in table.rs).
                                                "data-cut": crate::db::maybe_clipped(value),
                                                "{value}"
                                            }
                                        } else {
                                            td {
                                                class: "null",
                                                tabindex: "-1",
                                                class: if flashing.as_ref() == Some(&columns[ci].name) { "flash" },
                                                "NULL"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if order.is_empty() {
                    p { class: "empty table-empty",
                        if active_filters > 0 {
                            "No rows match the filters"
                        } else {
                            "No rows"
                        }
                    }
                }
                if out.truncated {
                    p { class: "empty table-empty",
                        "Only the first {out.rows.len()} rows were fetched; sorting and filters apply to those. Add a LIMIT, ORDER BY or WHERE to the query to see others."
                    }
                }
            }
        }
    }
}

/// `s` as a JS string literal.
fn js_string(name: &str) -> String {
    serde_json::to_string(name).unwrap_or_default()
}

/// Whether every non-NULL value of column `ci` is a number (and there is one).
pub(crate) fn is_numeric_column(rows: &[Vec<Option<String>>], ci: usize) -> bool {
    let mut any = false;
    for v in rows.iter().filter_map(|r| r.get(ci)?.as_deref()) {
        if v.trim().parse::<f64>().is_err() {
            return false;
        }
        any = true;
    }
    any
}

/// NULLs last; numbers by value; text case-insensitively, then exactly.
fn compare(a: Option<&str>, b: Option<&str>, numeric: bool) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Greater,
        (_, None) => Ordering::Less,
        (Some(a), Some(b)) if numeric => {
            let (x, y) = (a.trim().parse::<f64>().unwrap_or(0.0), b.trim().parse::<f64>().unwrap_or(0.0));
            x.partial_cmp(&y).unwrap_or(Ordering::Equal)
        }
        (Some(a), Some(b)) => a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)),
    }
}

/// Whether a value passes a filter, with the same meaning the table grid gives it in SQL:
/// plain text matches as "contains" (equals on numeric columns), case-insensitively.
fn matches(f: &Filter, value: Option<&str>, numeric: bool) -> bool {
    use FilterOp::*;
    let Some(v) = value else { return matches!(f.op, IsNull | NotContains | NotLike | NotEq) };
    let lower = v.to_lowercase();
    let num = |s: &str| s.trim().parse::<f64>().ok();
    let equals = |x: &str| match (numeric, num(v), num(x)) {
        (true, Some(a), Some(b)) => a == b,
        _ => v.eq_ignore_ascii_case(x),
    };
    let ordered = |x: &str| match (num(v), num(x)) {
        (Some(a), Some(b)) => a.partial_cmp(&b),
        _ => Some(lower.as_str().cmp(x.to_lowercase().as_str())),
    };
    let first = f.values.first().map(String::as_str).unwrap_or("");
    match f.op {
        Contains if numeric => f.values.iter().any(|x| equals(x)),
        NotContains if numeric => !f.values.iter().any(|x| equals(x)),
        Contains => f.values.iter().any(|x| lower.contains(&x.to_lowercase())),
        NotContains => !f.values.iter().any(|x| lower.contains(&x.to_lowercase())),
        StartsWith => f.values.iter().any(|x| lower.starts_with(&x.to_lowercase())),
        EndsWith => f.values.iter().any(|x| lower.ends_with(&x.to_lowercase())),
        Like => f.values.iter().any(|p| like(&lower, &p.to_lowercase())),
        NotLike => !f.values.iter().any(|p| like(&lower, &p.to_lowercase())),
        Eq => f.values.iter().any(|x| equals(x)),
        NotEq => !f.values.iter().any(|x| equals(x)),
        Gt => ordered(first) == Some(Ordering::Greater),
        Ge => matches!(ordered(first), Some(Ordering::Greater | Ordering::Equal)),
        Lt => ordered(first) == Some(Ordering::Less),
        Le => matches!(ordered(first), Some(Ordering::Less | Ordering::Equal)),
        Between => {
            let (start, end) = (f.values[0].as_str(), f.values.get(1).map_or("", String::as_str));
            let after_start = start.is_empty() || matches!(ordered(start), Some(Ordering::Greater | Ordering::Equal));
            // A date end includes the whole day: compare with the day after.
            let before_end = end.is_empty()
                || match crate::datepicker::next_day(end).filter(|_| !numeric) {
                    Some(next) => ordered(&next) == Some(Ordering::Less),
                    None => matches!(ordered(end), Some(Ordering::Less | Ordering::Equal)),
                };
            after_start && before_end
        }
        IsNull => false,
        NotNull => true,
    }
}

/// SQL LIKE: `%` any run, `_` one character, `\` escapes the next one.
fn like(value: &str, pattern: &str) -> bool {
    let v: Vec<char> = value.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    // Pattern steps as (char, escaped); `row[k]`: the value so far matches the first k steps.
    let mut j = 0;
    let mut steps: Vec<(char, bool)> = Vec::new();
    while j < p.len() {
        if p[j] == '\\' && j + 1 < p.len() {
            steps.push((p[j + 1], true));
            j += 2;
        } else {
            steps.push((p[j], false));
            j += 1;
        }
    }
    let mut row = vec![false; steps.len() + 1];
    row[0] = true;
    for k in 0..steps.len() {
        row[k + 1] = row[k] && steps[k] == ('%', false);
    }
    for &c in &v {
        let mut next = vec![false; steps.len() + 1];
        for k in 0..steps.len() {
            next[k + 1] = match steps[k] {
                ('%', false) => next[k] || row[k + 1],
                ('_', false) => row[k],
                (s, _) => row[k] && s == c,
            };
        }
        row = next;
    }
    row[steps.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(input: &str) -> Filter {
        parse_filter("c", input).unwrap()
    }

    #[test]
    fn filters_like_the_table_grid() {
        assert!(matches(&f("bob"), Some("Bobby"), false));
        assert!(!matches(&f("!bob"), Some("Bobby"), false));
        assert!(matches(&f("!bob"), None, false), "negative filters keep NULLs");
        assert!(matches(&f("5"), Some("5.0"), true) && !matches(&f("5"), Some("15"), true));
        assert!(matches(&f(">9"), Some("10"), true), "numbers compare as numbers");
        assert!(matches(&f("^ab"), Some("ABC"), false) && matches(&f("$bc"), Some("abc"), false));
        assert!(matches(&f("~a%c_"), Some("abbcd"), false) && !matches(&f("~a%c_"), Some("abc"), false));
        assert!(matches(&f("~100\\%"), Some("100%"), false) && !matches(&f("~100\\%"), Some("1000"), false));
        assert!(matches(&f("NULL"), None, false) && !matches(&f("NULL"), Some(""), false));
        assert!(matches(&f("=a,b"), Some("B"), false));
        assert!(matches(&f("2025-01-01..2025-01-31"), Some("2025-01-31 23:59:59"), false));
        assert!(!matches(&f("2025-01-01..2025-01-31"), Some("2025-02-01 00:00:00"), false));
        assert!(matches(&f("..2025-01-31"), Some("2024-06-01"), false) && !matches(&f("2025-01-01.."), Some("2024-06-01"), false));
        assert!(matches(&f("2..10"), Some("9"), true) && !matches(&f("2..10"), Some("11"), true));
    }

    #[test]
    fn sorts_numbers_by_value_and_nulls_last() {
        let rows: Vec<Vec<Option<String>>> = ["10", "9", "x"].iter().map(|v| vec![Some(v.to_string())]).collect();
        assert!(!is_numeric_column(&rows, 0));
        assert!(is_numeric_column(&rows[..2], 0));
        assert_eq!(compare(Some("10"), Some("9"), true), Ordering::Greater);
        assert_eq!(compare(Some("10"), Some("9"), false), Ordering::Less);
        assert_eq!(compare(None, Some("a"), false), Ordering::Greater);
    }
}
