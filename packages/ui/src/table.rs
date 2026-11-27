//! Main area for open tables: a tab bar, and per tab a grid of rows loaded a page at a time.
//! Every tab stays mounted (hidden when inactive) so switching keeps its rows and scroll.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use dioxus::{html::input_data::MouseButton, prelude::*};
use dioxus_free_icons::{
    icons::ld_icons::{
        LdCircleAlert, LdCircleHelp, LdColumns3, LdEye, LdEyeOff, LdFilterX, LdLoaderCircle,
        LdPanelLeftClose, LdPanelLeftOpen, LdRefreshCw, LdSquareTerminal, LdTable, LdX,
    },
    Icon,
};

use crate::{
    app::{AppState, SearchBox, Session},
    db::{parse_filter, Column, Filter, TableRef, FILTER_HELP},
    sql,
};

#[component]
pub fn TableView(conn: u64, table: TableRef, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let columns = use_signal(Vec::<Column>::new);
    let rows = use_signal(Vec::<Vec<Option<String>>>::new);
    let has_more = use_signal(|| false);
    let error = use_signal(|| None::<String>);
    let loading = use_signal(|| true);
    // What is typed under each column header, by column name…
    let mut filter_text = use_signal(HashMap::<String, String>::new);
    // …and what the rows are filtered by: a copy taken when Enter is pressed.
    let applied = use_signal(HashMap::<String, String>::new);
    // Bumped per request; a response is applied only if no newer request started.
    let request = use_signal(|| 0u64);

    // Fetch the first page (append = false) or the next one (append = true).
    // Held in a signal so `load` captures only Copy handles and can be reused freely.
    // A tab's table never changes (tabs are keyed by id).
    let source = use_signal(|| table.clone());
    let load = move |append: bool| {
        let (mut columns, mut rows, mut has_more, mut error, mut loading, mut request) =
            (columns, rows, has_more, error, loading, request);
        let table = source.peek().clone();
        let Some(pool) = state.sessions.peek().get(&conn).map(|s| s.pool.clone()) else {
            return;
        };
        let filters: Vec<Filter> =
            applied.peek().iter().filter_map(|(col, input)| parse_filter(col, input)).collect();
        let offset = if append { rows.peek().len() } else { 0 };
        let id = *request.peek() + 1;
        request.set(id);
        loading.set(true);
        spawn(async move {
            let result = pool.page(&table, offset, &filters).await;
            if *request.peek() != id {
                return;
            }
            loading.set(false);
            match result {
                Ok(page) => {
                    error.set(None);
                    columns.set(page.columns);
                    if append {
                        rows.write().extend(page.rows);
                    } else {
                        rows.set(page.rows);
                    }
                    has_more.set(page.has_more);
                }
                Err(e) => {
                    error.set(Some(e));
                    if !append {
                        rows.set(Vec::new());
                        has_more.set(false);
                    }
                }
            }
        });
    };

    // First page once the tab opens. Reads nothing reactive, so it runs once.
    use_effect(move || load(false));

    // Filters take effect only on Enter (or Escape / clear), never while typing.
    let apply = move || {
        let mut applied = applied;
        applied.set(filter_text.peek().clone());
        load(false);
    };

    // Columns hidden from the grid (still fetched), and the column flashing after a jump.
    let hidden = use_signal(HashSet::<String>::new);
    let flash = use_signal(|| None::<String>);
    // Unique per tab, for the DOM ids used to scroll to a column.
    let grid_id = use_hook(|| NEXT_GRID_ID.fetch_add(1, Ordering::Relaxed));

    // Show a column if hidden, scroll it into view and highlight it for a second.
    let focus_column = move |name: String| {
        let (mut hidden, mut flash) = (hidden, flash);
        let Some(index) = columns.peek().iter().position(|c| c.name == name) else { return };
        hidden.write().remove(&name);
        flash.set(Some(name.clone()));
        let id = format!("g{grid_id}-c{index}");
        spawn(async move {
            // The timeout lets a just-unhidden column render before scrolling to it.
            let _ = document::eval(&format!(
                "setTimeout(() => document.getElementById({id:?})?.scrollIntoView({{block: 'nearest', inline: 'center', behavior: 'smooth'}}), 30)"
            ));
            tokio::time::sleep(FLASH).await;
            if flash.peek().as_deref() == Some(name.as_str()) {
                flash.set(None);
            }
        });
    };

    let conn_name = state.sessions.read().get(&conn).map(|s| s.config.display_name()).unwrap_or_default();
    let shown: Vec<bool> = columns.read().iter().map(|c| !hidden.read().contains(&c.name)).collect();
    let flash_index = flash.read().as_ref().and_then(|f| columns.read().iter().position(|c| &c.name == f));
    let cell_class = move |index: usize, null: bool| match (null, flash_index == Some(index)) {
        (true, true) => "null flash",
        (true, false) => "null",
        (false, true) => "flash",
        (false, false) => "",
    };
    let mut panel_open = state.columns_panel_open;
    let active_filters = applied.read().iter().filter(|(c, v)| parse_filter(c, v).is_some()).count();
    let row_count = rows.read().len();
    let summary = match (loading(), active_filters) {
        (true, _) => String::new(),
        (false, 0) => format!("{row_count} rows{}", if has_more() { "+" } else { "" }),
        (false, n) => format!(
            "{row_count} rows{} · {n} filter{}",
            if has_more() { "+" } else { "" },
            if n == 1 { "" } else { "s" }
        ),
    };

    rsx! {
        div { class: "table-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-table",
                    Icon { icon: LdTable }
                }
                div { class: "table-title",
                    h2 { "{table.display}" }
                    span { class: "muted", "{conn_name} / {table.database}" }
                }
                span { class: "spacer" }
                if loading() {
                    span { class: "muted loading-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading…"
                    }
                }
                span { class: "muted num", "{summary}" }
                button {
                    class: if panel_open() { "icon-btn on" } else { "icon-btn" },
                    title: if panel_open() { "Hide columns panel" } else { "Show columns panel" },
                    onclick: move |_| panel_open.toggle(),
                    Icon { icon: LdColumns3 }
                }
                Guide {}
                button {
                    class: "btn",
                    title: "Open a SQL query on this table",
                    onclick: move |_| {
                        let engine = state.sessions.peek().get(&conn).map(|s| s.config.engine);
                        if let Some(engine) = engine {
                            let sql = sql::select_from(&source.peek(), engine);
                            state.open_query(conn, source.peek().database.clone(), sql);
                        }
                    },
                    Icon { icon: LdSquareTerminal }
                    "Query"
                }
                button { class: "btn", onclick: move |_| load(false),
                    Icon { icon: LdRefreshCw }
                    "Refresh"
                }
            }
            if let Some(e) = error() {
                div { class: "alert err table-note",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            // Header (and filters) stay up while reloading or after a filter error.
            if !columns.read().is_empty() {
                div { class: "table-body",
                    ColumnsPanel {
                        columns: columns.read().clone(),
                        hidden,
                        filter_text,
                        applied,
                        on_apply: move |_| apply(),
                        on_focus: focus_column,
                    }
                    div { class: "grid-wrap",
                        table { class: "grid",
                            thead {
                                tr {
                                    th { class: "rownum",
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
                                    for (ci, c) in columns.read().iter().cloned().enumerate() {
                                        if shown[ci] {
                                            th {
                                                key: "{c.name}",
                                                id: "g{grid_id}-c{ci}",
                                                class: cell_class(ci, false),
                                                div {
                                                    class: "col-head",
                                                    title: "{c.name} · {c.data_type}",
                                                    span { class: "col-name", "{c.name}" }
                                                    span { class: "col-type", "{c.data_type}" }
                                                }
                                                input {
                                                    class: filter_class(&c.name, &filter_text.read(), &applied.read()),
                                                    r#type: "text",
                                                    placeholder: "Filter…",
                                                    title: FILTER_HELP,
                                                    spellcheck: false,
                                                    autocomplete: "off",
                                                    autocapitalize: "off",
                                                    value: filter_text.read().get(&c.name).cloned().unwrap_or_default(),
                                                    oninput: {
                                                        let name = c.name.clone();
                                                        move |e: FormEvent| {
                                                            filter_text.write().insert(name.clone(), e.value());
                                                        }
                                                    },
                                                    onkeydown: {
                                                        let name = c.name.clone();
                                                        move |e: KeyboardEvent| match e.key() {
                                                            Key::Enter => apply(),
                                                            Key::Escape => {
                                                                filter_text.write().remove(&name);
                                                                apply();
                                                            }
                                                            _ => {}
                                                        }
                                                    },
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            tbody {
                                for (i, row) in rows.read().iter().enumerate() {
                                    tr { key: "{i}",
                                        td { class: "rownum", "{i + 1}" }
                                        for (ci, cell) in row.iter().enumerate() {
                                            if shown.get(ci).copied().unwrap_or(true) {
                                                if let Some(value) = cell {
                                                    td {
                                                        class: cell_class(ci, false),
                                                        title: "{value}",
                                                        "{value}"
                                                    }
                                                } else {
                                                    td { class: cell_class(ci, true),
                                                        "NULL"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if row_count == 0 && !loading() && error().is_none() {
                            p { class: "empty table-empty",
                                if active_filters > 0 {
                                    "No rows match the filters"
                                } else {
                                    "No rows"
                                }
                            }
                        }
                        if has_more() {
                            div { class: "load-more",
                                button {
                                    class: "btn",
                                    disabled: loading(),
                                    onclick: move |_| load(true),
                                    "Load more"
                                }
                            }
                        }
                    }
                }
            } else if loading() {
                div { class: "table-note",
                    Icon { icon: LdLoaderCircle, class: "spin" }
                    "Loading rows…"
                }
            }
        }
    }
}

/// How long a column stays highlighted after jumping to it.
const FLASH: Duration = Duration::from_secs(1);

static NEXT_GRID_ID: AtomicU64 = AtomicU64::new(1);

/// Left panel of a table tab: show/hide and jump to columns, and see/add/remove filters.
/// Filters here edit the same state as the header inputs and apply on Enter.
#[component]
fn ColumnsPanel(
    columns: Vec<Column>,
    hidden: Signal<HashSet<String>>,
    filter_text: Signal<HashMap<String, String>>,
    applied: Signal<HashMap<String, String>>,
    on_apply: EventHandler<()>,
    on_focus: EventHandler<String>,
) -> Element {
    let mut open = use_context::<AppState>().columns_panel_open;
    let query = use_signal(String::new);
    let mut new_column = use_signal(|| None::<String>);
    let mut new_value = use_signal(String::new);

    let q = query.read().trim().to_lowercase();
    let listed: Vec<Column> =
        columns.iter().filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q)).cloned().collect();
    let hidden_count = columns.iter().filter(|c| hidden.read().contains(&c.name)).count();
    let shown_count = columns.len() - hidden_count;
    // Applied filters in column order.
    let active: Vec<(String, String)> = columns
        .iter()
        .filter_map(|c| {
            let value = applied.read().get(&c.name)?.trim().to_string();
            parse_filter(&c.name, &value).map(|_| (c.name.clone(), value))
        })
        .collect();
    let target = new_column().filter(|n| columns.iter().any(|c| &c.name == n)).or_else(|| columns.first().map(|c| c.name.clone()));
    let all_names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();

    rsx! {
        // Always mounted so width and content can animate between open and collapsed.
        aside { class: if open() { "col-panel" } else { "col-panel collapsed" },
            button {
                class: "icon-btn col-rail",
                title: "Show columns panel",
                tabindex: if open() { "-1" } else { "0" },
                onclick: move |_| open.set(true),
                Icon { icon: LdPanelLeftOpen }
            }
            div { class: "col-panel-inner",
                div { class: "col-panel-head",
                    span { class: "section-label", "Columns" }
                    span { class: "count", "{shown_count}/{columns.len()}" }
                    button {
                        class: "icon-btn",
                        title: if hidden_count == 0 { "Hide all columns" } else { "Show all columns" },
                        onclick: move |_| {
                            let mut set = hidden.write();
                            if set.is_empty() {
                                set.extend(all_names.iter().cloned());
                            } else {
                                set.clear();
                            }
                        },
                        if hidden_count == 0 {
                            Icon { icon: LdEyeOff }
                        } else {
                            Icon { icon: LdEye }
                        }
                    }
                    button {
                        class: "icon-btn",
                        title: "Hide columns panel",
                        onclick: move |_| open.set(false),
                        Icon { icon: LdPanelLeftClose }
                    }
                }
                SearchBox { value: query, placeholder: "Search columns" }
                div { class: "col-list",
                    for c in listed.iter().cloned() {
                        div {
                            key: "{c.name}",
                            class: if hidden.read().contains(&c.name) { "col-item off" } else { "col-item" },
                            role: "button",
                            title: "Scroll to {c.name}",
                            onclick: {
                                let name = c.name.clone();
                                move |_| on_focus.call(name.clone())
                            },
                            input {
                                r#type: "checkbox",
                                title: "Show or hide",
                                // Toggling visibility shouldn't also scroll to the column.
                                onclick: move |e| e.stop_propagation(),
                                checked: !hidden.read().contains(&c.name),
                                onchange: {
                                    let name = c.name.clone();
                                    move |e: FormEvent| {
                                        if e.checked() {
                                            hidden.write().remove(&name);
                                        } else {
                                            hidden.write().insert(name.clone());
                                        }
                                    }
                                },
                            }
                            span { class: "col-item-name", "{c.name}" }
                            span { class: "col-type", "{c.data_type}" }
                        }
                    }
                    if listed.is_empty() {
                        p { class: "empty", "No columns match" }
                    }
                }

                div { class: "col-panel-head filters-head",
                    span { class: "section-label", "Filters" }
                    span { class: "count", "{active.len()}" }
                    if !active.is_empty() {
                        button {
                            class: "icon-btn",
                            title: "Clear filters",
                            onclick: move |_| {
                                filter_text.write().clear();
                                on_apply.call(());
                            },
                            Icon { icon: LdFilterX }
                        }
                    }
                }
                if active.is_empty() {
                    p { class: "empty", "No filters applied" }
                }
                for (name, value) in active {
                    div { key: "{name}", class: "filter-item",
                        span {
                            class: "col-item-name",
                            role: "button",
                            title: "Scroll to {name}",
                            onclick: {
                                let name = name.clone();
                                move |_| on_focus.call(name.clone())
                            },
                            "{name}"
                        }
                        code { "{value}" }
                        button {
                            class: "icon-btn",
                            title: "Remove filter",
                            onclick: {
                                let name = name.clone();
                                move |_| {
                                    filter_text.write().remove(&name);
                                    on_apply.call(());
                                }
                            },
                            Icon { icon: LdX }
                        }
                    }
                }
                if let Some(target) = target {
                    div { class: "add-filter",
                        select {
                            title: "Column to filter",
                            onchange: move |e| new_column.set(Some(e.value())),
                            for c in columns.iter() {
                                option {
                                    key: "{c.name}",
                                    value: "{c.name}",
                                    selected: c.name == target,
                                    "{c.name}"
                                }
                            }
                        }
                        input {
                            r#type: "text",
                            placeholder: "Filter, then Enter",
                            title: FILTER_HELP,
                            spellcheck: false,
                            autocomplete: "off",
                            autocapitalize: "off",
                            value: "{new_value}",
                            oninput: move |e| new_value.set(e.value()),
                            onkeydown: move |e: KeyboardEvent| {
                                if e.key() == Key::Enter && !new_value.read().trim().is_empty() {
                                    filter_text.write().insert(target.clone(), new_value());
                                    new_value.set(String::new());
                                    on_apply.call(());
                                }
                            },
                        }
                    }
                }
            }
        }
    }
}

/// `active`: rows are filtered by this column. `pending`: edited but Enter not pressed yet.
fn filter_class(column: &str, typed: &HashMap<String, String>, applied: &HashMap<String, String>) -> &'static str {
    let get = |m: &HashMap<String, String>| m.get(column).map(|v| v.trim().to_string()).unwrap_or_default();
    let is_active = applied.get(column).is_some_and(|v| parse_filter(column, v).is_some());
    match (get(typed) != get(applied), is_active) {
        (true, _) => "col-filter pending",
        (false, true) => "col-filter active",
        (false, false) => "col-filter",
    }
}

/// Filter syntax, shown in the guide popover.
const FILTER_GUIDE: [(&str, &str); 10] = [
    ("abc", "Contains; on numeric columns, equals (default with no operator)"),
    ("!abc", "Does not contain; on numeric columns, not equal"),
    ("^abc", "Starts with"),
    ("$abc", "Ends with"),
    ("=v", "Equals"),
    ("!=v  <>v", "Not equal"),
    (">v  >=v  <v  <=v", "Greater / less than (numbers compare as numbers)"),
    ("~pat  !~pat", "LIKE / NOT LIKE with your own % and _ wildcards"),
    ("NULL  !NULL", "Is null / is not null"),
    ("=a,b  !=a,b  a,b", "Commas give several values: any of them, or none for ! and !="),
];

const SHORTCUT_GUIDE: [(&str, &str); 5] = [
    ("Ctrl+F", "Search tables (or connections)"),
    ("Ctrl+W", "Close the active tab"),
    ("Enter", "Apply the filters (typing alone doesn't)"),
    ("Esc", "Clear the focused filter and re-apply"),
    ("Middle-click", "Close a tab"),
];

/// "?" button opening a popover with the filter syntax and keyboard shortcuts.
#[component]
fn Guide() -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "guide",
            button {
                class: if open() { "icon-btn guide-toggle on" } else { "icon-btn guide-toggle" },
                title: "Filter syntax and shortcuts",
                onclick: move |_| open.toggle(),
                Icon { icon: LdCircleHelp }
            }
            if open() {
                // Click anywhere outside closes it.
                div {
                    class: "guide-backdrop",
                    onclick: move |_| open.set(false),
                }
                div {
                    class: "guide-pop",
                    role: "dialog",
                    aria_label: "Filter syntax and shortcuts",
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
                        span { class: "section-label", "Column filters" }
                        button {
                            class: "icon-btn",
                            title: "Close",
                            onclick: move |_| open.set(false),
                            Icon { icon: LdX }
                        }
                    }
                    p { class: "muted guide-note",
                        "Type under a column name and press Enter. Filters on several columns must all match."
                    }
                    dl { class: "guide-list",
                        for (syntax, meaning) in FILTER_GUIDE {
                            dt {
                                code { "{syntax}" }
                            }
                            dd { "{meaning}" }
                        }
                    }
                    div { class: "guide-head",
                        span { class: "section-label", "Keyboard shortcuts" }
                    }
                    dl { class: "guide-list",
                        for (keys, action) in SHORTCUT_GUIDE {
                            dt {
                                kbd { "{keys}" }
                            }
                            dd { "{action}" }
                        }
                    }
                }
            }
        }
    }
}

/// Copying from the grid: selecting a cell's text in WebKit runs the selection to the end
/// of the cell, so the clipboard got trailing newlines. Trim trailing whitespace instead.
const TRIM_GRID_COPY: &str = r#"
if (!window.__nidoranGridCopy) {
  window.__nidoranGridCopy = true;
  document.addEventListener('copy', (e) => {
    const sel = window.getSelection();
    const node = sel && sel.anchorNode;
    const el = node && (node.nodeType === 1 ? node : node.parentElement);
    if (!el || !el.closest('.grid')) return;
    const text = sel.toString();
    const trimmed = text.replace(/\s+$/, '');
    if (trimmed !== text) {
      e.clipboardData.setData('text/plain', trimmed);
      e.preventDefault();
    }
  });
}
"#;

/// One tab per open table; middle-click or ✕ closes.
#[component]
pub fn TabBar() -> Element {
    let state = use_context::<AppState>();
    use_effect(|| {
        let _ = document::eval(TRIM_GRID_COPY);
    });
    let mut active_tab = state.active_tab;
    let sessions = state.sessions.read();

    rsx! {
        div { class: "tab-bar", role: "tablist",
            for tab in state.tabs.read().iter().cloned() {
                div {
                    key: "{tab.id}",
                    class: if active_tab() == Some(tab.id) { "tab active" } else { "tab" },
                    role: "tab",
                    title: "{connection_name(&sessions, tab.conn)} / {tab.table.database} / {tab.table.display}",
                    onclick: move |_| active_tab.set(Some(tab.id)),
                    onmousedown: move |e| {
                        if e.trigger_button() == Some(MouseButton::Auxiliary) {
                            e.prevent_default();
                            state.close_tab(tab.id);
                        }
                    },
                    if tab.query.is_some() {
                        span { class: "object-icon k-routine",
                            Icon { icon: LdSquareTerminal }
                        }
                    } else {
                        span { class: "object-icon k-table",
                            Icon { icon: LdTable }
                        }
                    }
                    if let Some(color) = state.data.read().color_of(tab.conn) {
                        span { class: "color-dot", style: "background: {color}" }
                    }
                    span { class: "tab-name", "{tab.table.display}" }
                    span { class: "tab-db", "{tab.table.database}" }
                    button {
                        class: "icon-btn tab-close",
                        title: "Close tab (Ctrl+W)",
                        onclick: move |e| {
                            e.stop_propagation();
                            state.close_tab(tab.id);
                        },
                        Icon { icon: LdX }
                    }
                }
            }
        }
    }
}

fn connection_name(sessions: &HashMap<u64, Session>, conn: u64) -> String {
    sessions.get(&conn).map(|s| s.config.display_name()).unwrap_or_default()
}
