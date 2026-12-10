//! MongoDB views: collections in the objects pane, a collection's tab (filter, sort,
//! paging, edit documents, indexes) and the query tab (find / aggregate / command).
//! The client is `mongo.rs`.

use std::time::Instant;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdBraces, LdChevronLeft, LdChevronRight, LdCircleAlert, LdEye, LdFileJson, LdLeaf, LdListTree, LdLoaderCircle,
        LdPencil, LdPlay, LdPlus, LdRefreshCw, LdTable, LdTrash2, LdX,
    },
    Icon,
};
use mongodb::bson::{Bson, Document};

use crate::{
    app::AppState,
    db::QueryOutput,
    json::JsonDoc,
    mongo::{self, relaxed, CollInfo, Find, Mongo},
    nosql::{self, ConfirmDialog},
    results::ResultGrid,
    store::Tool,
};

fn client(state: AppState, conn: u64) -> Option<Mongo> {
    state.sessions.peek().get(&conn).and_then(|s| s.mongo())
}

fn grid(docs: &[Document]) -> QueryOutput {
    let (columns, rows) = mongo::rows(docs);
    QueryOutput { types: vec![String::new(); columns.len()], columns, rows, ..Default::default() }
}

/// Documents as one pretty JSON array, for the JSON view.
fn as_json(docs: &[Document]) -> String {
    let all: Vec<serde_json::Value> = docs.iter().map(|d| Bson::Document(d.clone()).into_relaxed_extjson()).collect();
    serde_json::to_string_pretty(&all).unwrap_or_default()
}

/// Empty text means "none"; otherwise it must parse as a document.
fn optional_doc(text: &str, what: &str) -> Result<Option<Document>, String> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        relaxed::document(text).map(Some).map_err(|e| format!("{what}: {e}"))
    }
}

/// The objects pane for a MongoDB database: its collections and views.
#[component]
pub fn MongoCollectionsPanel(open: Signal<bool>, grow: f64, conn: u64, db: String) -> Element {
    let state = use_context::<AppState>();
    let search = use_signal(String::new);
    let mut colls = use_signal(|| None::<Result<Vec<CollInfo>, String>>);
    let mut creating = use_signal(|| None::<String>);
    let mut dropping = use_signal(|| None::<String>);
    let mut confirm_create = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let database = use_signal(|| db.clone());

    let load = move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let db = database.peek().clone();
            colls.set(Some(m.collections(&db).await));
        });
    };
    use_hook(move || {
        load();
    });

    let do_create = move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let name = creating.peek().clone().unwrap_or_default().trim().to_string();
            if name.is_empty() {
                return;
            }
            let db = database.peek().clone();
            let started = Instant::now();
            let result = m.create_collection(&db, &name).await;
            nosql::log(state, conn, &db, "MongoDB", format!("db.createCollection(\"{name}\")"), started, None, result.clone().err());
            match result {
                Ok(()) => {
                    creating.set(None);
                    error.set(None);
                    load();
                    state.open_object(conn, db, name, Tool::MongoCollection);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    // "Confirm" connections ask before creating, as before any other change.
    let create = move || {
        let mut confirm_create = confirm_create;
        if creating.peek().as_deref().is_none_or(|n| n.trim().is_empty()) {
            return;
        }
        if nosql::needs_confirm(state, conn) {
            confirm_create.set(true);
        } else {
            do_create();
        }
    };
    let drop_coll = move |name: String| {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let db = database.peek().clone();
            let started = Instant::now();
            let result = m.drop_collection(&db, &name).await;
            nosql::log(state, conn, &db, "MongoDB", format!("db.{name}.drop()"), started, None, result.clone().err());
            match result {
                Ok(()) => {
                    // Close its tab, if open.
                    let open: Vec<u64> = state
                        .tabs
                        .peek()
                        .iter()
                        .filter(|t| {
                            t.conn == conn && t.tool == Some(Tool::MongoCollection) && t.table.database == db && t.table.name == name
                        })
                        .map(|t| t.id)
                        .collect();
                    for id in open {
                        state.discard_tab(id);
                    }
                    load();
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };

    let writable = !nosql::read_only(state, conn);
    let needle = search.read().to_lowercase();
    let listed: Option<Result<Vec<CollInfo>, String>> = colls.read().clone().map(|r| {
        r.map(|all| all.into_iter().filter(|c| needle.split_whitespace().all(|w| c.name.to_lowercase().contains(w))).collect())
    });

    rsx! {
        div {
            class: if open() { "pane objects-pane" } else { "pane objects-pane collapsed" },
            style: "flex-grow: {grow}",
            div { class: "pane-head", onclick: move |_| open.toggle(),
                span { class: if open() { "chevron open" } else { "chevron" },
                    Icon { icon: LdChevronRight }
                }
                span { class: "section-label", "Collections" }
                if writable {
                    button {
                        class: "icon-btn",
                        title: "New collection",
                        onclick: move |e| {
                            e.stop_propagation();
                            creating.set(Some(String::new()));
                        },
                        Icon { icon: LdPlus }
                    }
                }
                button {
                    class: "icon-btn",
                    title: "MongoDB query",
                    onclick: {
                        let db = db.clone();
                        move |e: MouseEvent| {
                            e.stop_propagation();
                            state.open_tool(conn, db.clone(), Tool::MongoQuery);
                        }
                    },
                    Icon { icon: LdBraces }
                }
                button {
                    class: "icon-btn",
                    title: "Refresh",
                    onclick: move |e| {
                        e.stop_propagation();
                        load();
                    },
                    Icon { icon: LdRefreshCw }
                }
            }
            div { class: "pane-clip",
                // Sticky: stays put while the list below scrolls.
                div { class: "pane-top",
                    div { class: "pane-sub",
                        Icon { icon: LdLeaf }
                        span { class: "conn-name", "{db}" }
                    }
                    crate::app::SearchBox {
                        value: search,
                        placeholder: "Search collections".to_string(),
                    }
                }
                div { class: "pane-body",
                    if let Some(name) = creating() {
                        div { class: "inline-create",
                            input {
                                value: "{name}",
                                placeholder: "Collection name",
                                spellcheck: false,
                                onmounted: move |e| async move {
                                    let _ = e.set_focus(true).await;
                                },
                                oninput: move |e| creating.set(Some(e.value())),
                                onkeydown: move |e| match e.key() {
                                    Key::Enter => create(),
                                    Key::Escape => creating.set(None),
                                    _ => {}
                                },
                            }
                            button {
                                class: "btn btn-primary",
                                onclick: move |_| create(),
                                "Create"
                            }
                            button {
                                class: "icon-btn",
                                title: "Cancel",
                                onclick: move |_| creating.set(None),
                                Icon { icon: LdX }
                            }
                        }
                    }
                    if let Some(e) = error() {
                        div { class: "tree-note err",
                            Icon { icon: LdCircleAlert }
                            span { "{e}" }
                        }
                    }
                    match listed {
                        None => rsx! {
                            div { class: "tree-note",
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Loading…"
                            }
                        },
                        Some(Err(e)) => rsx! {
                            div { class: "tree-note err",
                                Icon { icon: LdCircleAlert }
                                span { "{e}" }
                            }
                        },
                        Some(Ok(list)) if list.is_empty() => rsx! {
                            p { class: "empty", "No collections" }
                        },
                        Some(Ok(list)) => rsx! {
                            for c in list {
                                {
                                    let open = {
                                        let (db, name) = (db.clone(), c.name.clone());
                                        move || {
                                            state.open_object(conn, db.clone(), name.clone(), Tool::MongoCollection)
                                        }
                                    };
                                    rsx! {
                                        div {
                                            key: "{c.name}",
                                            class: "tree-item object browsable",
                                            role: "button",
                                            tabindex: 0,
                                            title: "{c.name}",
                                            onclick: {
                                                let open = open.clone();
                                                move |_| open()
                                            },
                                            onkeydown: move |e: KeyboardEvent| {
                                                if e.key() == Key::Enter {
                                                    open();
                                                }
                                            },
                                            span { class: if c.view { "object-icon k-view" } else { "object-icon k-table" },
                                                if c.view {
                                                    Icon { icon: LdEye }
                                                }
                                                if !c.view {
                                                    Icon { icon: LdFileJson }
                                                }
                                            }
                                            span { class: "object-name", "{c.name}" }
                                            if writable && !c.view {
                                                button {
                                                    class: "icon-btn row-action",
                                                    title: "Drop collection",
                                                    onclick: {
                                                        let name = c.name.clone();
                                                        move |e: MouseEvent| {
                                                            e.stop_propagation();
                                                            dropping.set(Some(name.clone()));
                                                        }
                                                    },
                                                    Icon { icon: LdTrash2 }
                                                }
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
        if let Some(name) = dropping() {
            ConfirmDialog {
                title: "Drop collection {name}?",
                detail: format!("db.{name}.drop()  // every document and index in it"),
                action: "Drop".to_string(),
                danger: true,
                on_confirm: move |_| {
                    dropping.set(None);
                    drop_coll(name.clone());
                },
                on_cancel: move |_| dropping.set(None),
            }
        }
        if confirm_create() {
            ConfirmDialog {
                title: "Create this collection?",
                detail: format!("db.createCollection(\"{}\")", creating.read().as_deref().unwrap_or_default().trim()),
                action: "Create".to_string(),
                danger: false,
                on_confirm: move |_| {
                    confirm_create.set(false);
                    do_create();
                },
                on_cancel: move |_| confirm_create.set(false),
            }
        }
    }
}

/// A write on a collection, run after confirming where needed.
#[derive(Clone, PartialEq, Debug)]
enum Write {
    Insert(Document),
    Replace(Bson, Document),
    Delete(Vec<Bson>),
    CreateIndex(Document, bool),
    DropIndex(String),
}

fn describe(coll: &str, w: &Write) -> String {
    let cut = |d: &Document| {
        let s = Bson::Document(d.clone()).into_relaxed_extjson().to_string();
        if s.chars().count() > 400 { format!("{}…", s.chars().take(400).collect::<String>()) } else { s }
    };
    let id = |b: &Bson| mongo::cell(b).unwrap_or_else(|| "null".into());
    match w {
        Write::Insert(d) => format!("db.{coll}.insertOne({})", cut(d)),
        Write::Replace(i, d) => format!("db.{coll}.replaceOne({{_id: {}}}, {})", id(i), cut(d)),
        Write::Delete(ids) => {
            format!("db.{coll}.deleteMany({{_id: {{$in: [{}]}}}})", ids.iter().map(id).collect::<Vec<_>>().join(", "))
        }
        Write::CreateIndex(k, unique) => format!("db.{coll}.createIndex({}{})", cut(k), if *unique { ", {unique: true}" } else { "" }),
        Write::DropIndex(n) => format!("db.{coll}.dropIndex(\"{n}\")"),
    }
}

const PAGE_SIZES: [i64; 4] = [50, 100, 200, 500];

/// A collection's documents with filter, sort, projection and paging; edit, insert and
/// delete documents; manage indexes.
#[component]
pub fn MongoCollectionView(id: u64, conn: u64, db: String, coll: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let target = use_signal(|| (db.clone(), coll.clone()));
    let mut filter = use_signal(String::new);
    let mut sort = use_signal(String::new);
    let mut projection = use_signal(String::new);
    let mut skip = use_signal(|| 0u64);
    let mut limit = use_signal(|| 100i64);
    let mut docs = use_signal(Vec::<Document>::new);
    let mut total = use_signal(|| None::<u64>);
    let mut generation = use_signal(|| 0u32);
    let mut loading = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut picked = use_signal(|| None::<usize>);
    let mut json_view = use_signal(|| false);
    let mut indexes_open = use_signal(|| false);
    let mut indexes = use_signal(|| None::<Result<Vec<Document>, String>>);
    let mut new_index = use_signal(String::new);
    let mut new_unique = use_signal(|| false);
    let mut pending = use_signal(|| None::<Write>);
    let mut took = use_signal(|| None::<u128>);
    // The document editor last opened, to reopen on the failing text if saving fails.
    let last_edit = use_signal(|| None::<JsonDoc>);
    let reopen = move |text: String, e: String| {
        let Some(doc) = last_edit.peek().clone() else { return false };
        let mut modal = state.json_modal;
        modal.set(Some(JsonDoc { text, error: Some(e), ..doc }));
        true
    };

    let load = move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let (db, coll) = target.peek().clone();
            let parsed = (|| {
                Ok::<_, String>(Find {
                    filter: optional_doc(&filter.peek(), "Filter")?.unwrap_or_default(),
                    sort: optional_doc(&sort.peek(), "Sort")?,
                    projection: optional_doc(&projection.peek(), "Projection")?,
                    skip: *skip.peek(),
                    limit: *limit.peek(),
                })
            })();
            let f = match parsed {
                Ok(f) => f,
                Err(e) => {
                    error.set(Some(e));
                    return;
                }
            };
            loading.set(true);
            error.set(None);
            let started = Instant::now();
            let (found, count) = futures_util::join!(m.find(&db, &coll, &f), m.count(&db, &coll, &f.filter));
            took.set(Some(started.elapsed().as_millis()));
            match found {
                Ok(d) => docs.set(d),
                Err(e) => {
                    docs.set(Vec::new());
                    error.set(Some(e));
                }
            }
            total.set(count.ok());
            picked.set(None);
            generation += 1;
            loading.set(false);
        });
    };
    use_hook(move || {
        load();
    });
    let load_indexes = move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let (db, coll) = target.peek().clone();
            indexes.set(Some(m.indexes(&db, &coll).await));
        });
    };

    let run = move |w: Write| {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let (db, coll) = target.peek().clone();
            loading.set(true);
            let started = Instant::now();
            let result: Result<Option<usize>, String> = match w.clone() {
                Write::Insert(d) => m.insert(&db, &coll, d).await.map(|_| Some(1)),
                Write::Replace(i, d) => m.replace(&db, &coll, i, d).await.map(|_| Some(1)),
                Write::Delete(ids) => m.delete(&db, &coll, ids).await.map(|n| Some(n as usize)),
                Write::CreateIndex(k, u) => m.create_index(&db, &coll, k, u, None).await.map(|_| None),
                Write::DropIndex(n) => m.drop_index(&db, &coll, &n).await.map(|_| None),
            };
            let rows = result.clone().ok().flatten();
            nosql::log(state, conn, &db, "MongoDB", describe(&coll, &w), started, rows, result.clone().err());
            loading.set(false);
            match result {
                Ok(_) => match w {
                    Write::CreateIndex(..) | Write::DropIndex(_) => {
                        new_index.set(String::new());
                        load_indexes();
                    }
                    _ => load(),
                },
                Err(e) => {
                    let failed = match &w {
                        Write::Insert(d) | Write::Replace(_, d) => Some(mongo::pretty(d)),
                        _ => None,
                    };
                    if !failed.is_some_and(|text| reopen(text, e.clone())) {
                        error.set(Some(e));
                    }
                }
            }
        });
    };
    let request = move |w: Write| {
        let mut pending = pending;
        if matches!(w, Write::Delete(_) | Write::DropIndex(_)) || nosql::needs_confirm(state, conn) {
            pending.set(Some(w));
        } else {
            run(w);
        }
    };

    let writable = !nosql::read_only(state, conn);
    // Open a document in the JSON editor (None: a new document). An existing one is fetched
    // again by `_id` first: the grid's copy may be cut down by the projection, and saving
    // that would replace the stored document with it.
    let edit = move |doc: Option<Document>| {
        let mut error = error;
        let (db, coll) = target.peek().clone();
        let id = doc.as_ref().and_then(|d| d.get("_id").cloned());
        if doc.is_some() && id.is_none() {
            error.set(Some("This document has no _id here (is the projection hiding it?), so it can't be edited".into()));
            return;
        }
        let title = match &id {
            Some(i) => format!("{coll} · {}", mongo::cell(i).unwrap_or_default()),
            None => format!("{coll} · new document"),
        };
        spawn(async move {
            let full = match &id {
                Some(i) => {
                    let Some(m) = client(state, conn) else { return };
                    let f = Find { filter: mongodb::bson::doc! { "_id": i.clone() }, sort: None, projection: None, skip: 0, limit: 1 };
                    match m.find(&db, &coll, &f).await {
                        Ok(mut docs) if !docs.is_empty() => Some(docs.remove(0)),
                        Ok(_) => {
                            error.set(Some("That document isn't in the collection any more".into()));
                            return;
                        }
                        Err(e) => {
                            error.set(Some(e));
                            return;
                        }
                    }
                }
                None => None,
            };
            let text = match &full {
                Some(d) => mongo::pretty(d),
                None => "{\n  \n}".to_string(),
            };
            let doc = JsonDoc {
                conn,
                database: db,
                title,
                text,
                on_save: writable.then(|| {
                    EventHandler::new(move |new: String| match relaxed::document(&new) {
                        Ok(d) => match (id.clone(), &full) {
                            (Some(i), Some(original)) => request(Write::Replace(i, mongo::keep_types(original, d))),
                            _ => request(Write::Insert(d)),
                        },
                        Err(e) => {
                            if !reopen(new, e.clone()) {
                                error.set(Some(e));
                            }
                        }
                    })
                }),
                error: None,
            };
            let (mut modal, mut last_edit) = (state.json_modal, last_edit);
            last_edit.set(Some(doc.clone()));
            modal.set(Some(doc));
        });
    };

    // F5-ish refresh on Ctrl+S isn't wanted here; nothing to save in this tab.
    let shown = docs.read().len();
    let from = *skip.read();
    let page = *limit.read();
    let count = total();
    let selected_doc = picked().and_then(|i| docs.read().get(i).cloned());
    // Converted once per fetch, not on every keystroke in the filter boxes.
    let out = use_memo(move || grid(&docs.read()));

    rsx! {
        div { class: "table-view mongo-view", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-table",
                    Icon { icon: LdFileJson }
                }
                div { class: "table-title",
                    h2 { title: "{db}.{coll}", "{coll}" }
                    span { class: "muted num",
                        match count {
                            Some(n) => format!("{n} documents"),
                            None => String::new(),
                        }
                        " · {db}"
                    }
                }
                span { class: "spacer" }
                if loading() {
                    Icon { icon: LdLoaderCircle, class: "spin muted" }
                }
                if let Some(ms) = took() {
                    span { class: "muted num", "{ms} ms" }
                }
                div { class: "seg-row",
                    button {
                        class: if !json_view() { "seg active" } else { "seg" },
                        title: "Grid",
                        onclick: move |_| json_view.set(false),
                        Icon { icon: LdTable }
                    }
                    button {
                        class: if json_view() { "seg active" } else { "seg" },
                        title: "JSON",
                        onclick: move |_| json_view.set(true),
                        Icon { icon: LdBraces }
                    }
                }
                button {
                    class: if indexes_open() { "btn active" } else { "btn" },
                    onclick: move |_| {
                        indexes_open.toggle();
                        if indexes_open() && indexes.peek().is_none() {
                            load_indexes();
                        }
                    },
                    Icon { icon: LdListTree }
                    "Indexes"
                }
                if writable {
                    button { class: "btn", onclick: move |_| edit(None),
                        Icon { icon: LdPlus }
                        "Insert"
                    }
                }
                button {
                    class: "icon-btn",
                    title: "Reload (Enter in a field)",
                    onclick: move |_| load(),
                    Icon { icon: LdRefreshCw }
                }
            }
            div { class: "mongo-bar",
                label { class: "mongo-field grow",
                    span { "Filter" }
                    input {
                        value: "{filter}",
                        placeholder: "{{ status: 'active', age: {{ $gt: 30 }} }}",
                        spellcheck: false,
                        autocomplete: "off",
                        autocapitalize: "off",
                        oninput: move |e| filter.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Enter {
                                skip.set(0);
                                load();
                            }
                        },
                    }
                }
                label { class: "mongo-field",
                    span { "Sort" }
                    input {
                        value: "{sort}",
                        placeholder: "{{ _id: -1 }}",
                        spellcheck: false,
                        autocomplete: "off",
                        oninput: move |e| sort.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Enter {
                                skip.set(0);
                                load();
                            }
                        },
                    }
                }
                label { class: "mongo-field",
                    span { "Projection" }
                    input {
                        value: "{projection}",
                        placeholder: "{{ name: 1 }}",
                        spellcheck: false,
                        autocomplete: "off",
                        oninput: move |e| projection.set(e.value()),
                        onkeydown: move |e| {
                            if e.key() == Key::Enter {
                                load();
                            }
                        },
                    }
                }
                button {
                    class: "btn btn-primary",
                    onclick: move |_| {
                        skip.set(0);
                        load();
                    },
                    Icon { icon: LdPlay }
                    "Find"
                }
            }
            if let Some(e) = error() {
                div { class: "alert err key-error",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                    span { class: "spacer" }
                    button { class: "icon-btn", onclick: move |_| error.set(None),
                        Icon { icon: LdX }
                    }
                }
            }
            if indexes_open() {
                div { class: "mongo-indexes",
                    match indexes() {
                        None => rsx! {
                            div { class: "tree-note",
                                Icon { icon: LdLoaderCircle, class: "spin" }
                                "Loading indexes…"
                            }
                        },
                        Some(Err(e)) => rsx! {
                            div { class: "tree-note err", "{e}" }
                        },
                        Some(Ok(list)) => rsx! {
                            for ix in list {
                                {
                                    let name = ix.get_str("name").unwrap_or_default().to_string();
                                    let keys = ix
                                        .get_document("key")
                                        .map(|k| Bson::Document(k.clone()).into_relaxed_extjson().to_string())
                                        .unwrap_or_default();
                                    let unique = ix.get_bool("unique").unwrap_or(false);
                                    rsx! {
                                        div { key: "{name}", class: "index-row",
                                            span { class: "object-name", "{name}" }
                                            code { "{keys}" }
                                            if unique {
                                                span { class: "tag", "unique" }
                                            }
                                            span { class: "spacer" }
                                            if writable && name != "_id_" {
                                                button {
                                                    class: "icon-btn",
                                                    title: "Drop index",
                                                    onclick: {
                                                        let name = name.clone();
                                                        move |_| request(Write::DropIndex(name.clone()))
                                                    },
                                                    Icon { icon: LdTrash2 }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        },
                    }
                    if writable {
                        div { class: "index-row new-index",
                            input {
                                value: "{new_index}",
                                placeholder: "New index keys, e.g. {{ email: 1 }}",
                                spellcheck: false,
                                oninput: move |e| new_index.set(e.value()),
                            }
                            label { class: "check",
                                input {
                                    r#type: "checkbox",
                                    checked: new_unique(),
                                    onchange: move |e| new_unique.set(e.checked()),
                                }
                                "Unique"
                            }
                            button {
                                class: "btn",
                                onclick: move |_| match relaxed::document(&new_index.peek()) {
                                    Ok(k) if !k.is_empty() => request(Write::CreateIndex(k, *new_unique.peek())),
                                    Ok(_) => error.set(Some("Name at least one field for the index".into())),
                                    Err(e) => error.set(Some(e)),
                                },
                                Icon { icon: LdPlus }
                                "Create index"
                            }
                        }
                    }
                }
            }
            if json_view() {
                pre { class: "mongo-json", "{as_json(&docs.read())}" }
            } else {
                div { class: "key-grid",
                    ResultGrid {
                        key: "{generation}",
                        out: out(),
                        summary: String::new(),
                        conn,
                        database: db.clone(),
                        on_row: move |r: usize| picked.set(Some(r)),
                        current: picked(),
                    }
                }
            }
            div { class: "key-toolbar",
                button {
                    class: "icon-btn",
                    title: "Previous page",
                    disabled: from == 0,
                    onclick: move |_| {
                        let s = skip.peek().saturating_sub(*limit.peek() as u64);
                        skip.set(s);
                        load();
                    },
                    Icon { icon: LdChevronLeft }
                }
                span { class: "muted num",
                    if shown == 0 {
                        "No documents"
                    } else {
                        "{from + 1}–{from + shown as u64}"
                        if let Some(n) = count {
                            " of {n}"
                        }
                    }
                }
                button {
                    class: "icon-btn",
                    title: "Next page",
                    disabled: (shown as i64) < page || count.is_some_and(|n| from + shown as u64 >= n),
                    onclick: move |_| {
                        let s = *skip.peek() + *limit.peek() as u64;
                        skip.set(s);
                        load();
                    },
                    Icon { icon: LdChevronRight }
                }
                select {
                    class: "page-size",
                    title: "Documents per page",
                    value: "{page}",
                    onchange: move |e| {
                        if let Ok(n) = e.value().parse::<i64>() {
                            limit.set(n);
                            skip.set(0);
                            load();
                        }
                    },
                    for n in PAGE_SIZES {
                        option { key: "{n}", value: "{n}", selected: n == page, "{n} / page" }
                    }
                }
                span { class: "spacer" }
                if let Some(d) = selected_doc {
                    {
                        let id = d.get("_id").cloned();
                        let doc = d.clone();
                        rsx! {
                            button { class: "btn", onclick: move |_| edit(Some(doc.clone())),
                                if writable {
                                    Icon { icon: LdPencil }
                                    "Edit document"
                                } else {
                                    Icon { icon: LdBraces }
                                    "View document"
                                }
                            }
                            if writable {
                                if let Some(id) = id {
                                    button {
                                        class: "btn btn-danger",
                                        onclick: move |_| request(Write::Delete(vec![id.clone()])),
                                        Icon { icon: LdTrash2 }
                                        "Delete"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(w) = pending() {
            {
                let danger = matches!(w, Write::Delete(_) | Write::DropIndex(_));
                let detail = describe(&coll, &w);
                rsx! {
                    ConfirmDialog {
                        title: if danger { "Delete?".to_string() } else { "Run this change?".to_string() },
                        detail,
                        action: if danger { "Delete".to_string() } else { "Run".to_string() },
                        danger,
                        on_confirm: move |_| {
                            pending.set(None);
                            run(w.clone());
                        },
                        on_cancel: move |_| pending.set(None),
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Find,
    Aggregate,
    Command,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Find => "Find",
            Mode::Aggregate => "Aggregate",
            Mode::Command => "Command",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Mode::Find => "{ status: 'active' }",
            Mode::Aggregate => "[\n  { $match: { status: 'active' } },\n  { $group: { _id: '$country', n: { $sum: 1 } } },\n  { $sort: { n: -1 } }\n]",
            Mode::Command => "{ dbStats: 1 }",
        }
    }
}

/// Find, aggregate or run a command on a database; the results as a grid or JSON.
#[component]
pub fn MongoQueryView(conn: u64, db: String, visible: bool) -> Element {
    let state = use_context::<AppState>();
    let database = use_signal(|| db.clone());
    let mut mode = use_signal(|| Mode::Find);
    let mut coll = use_signal(String::new);
    let mut colls = use_signal(Vec::<String>::new);
    let mut text = use_signal(String::new);
    let mut docs = use_signal(Vec::<Document>::new);
    let mut generation = use_signal(|| 0u32);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut json_view = use_signal(|| false);
    let mut took = use_signal(|| None::<u128>);
    let mut pending = use_signal(|| None::<String>);

    use_hook(move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let db = database.peek().clone();
            if let Ok(list) = m.collections(&db).await {
                let names: Vec<String> = list.into_iter().map(|c| c.name).collect();
                if coll.peek().is_empty() {
                    if let Some(first) = names.first() {
                        coll.set(first.clone());
                    }
                }
                colls.set(names);
            }
        });
    });

    let exec = move || {
        spawn(async move {
            let Some(m) = client(state, conn) else { return };
            let db = database.peek().clone();
            let (md, c, t) = (*mode.peek(), coll.peek().clone(), text.peek().clone());
            if md != Mode::Command && c.is_empty() {
                error.set(Some("Pick a collection".into()));
                return;
            }
            busy.set(true);
            error.set(None);
            let started = Instant::now();
            let result: Result<Vec<Document>, String> = match md {
                Mode::Find => match optional_doc(&t, "Filter") {
                    Ok(filter) => {
                        let f = Find { filter: filter.unwrap_or_default(), limit: mongo::MAX_DOCS, ..Default::default() };
                        m.find(&db, &c, &f).await
                    }
                    Err(e) => Err(e),
                },
                Mode::Aggregate => match relaxed::pipeline(if t.trim().is_empty() { "[]" } else { &t }) {
                    Ok(p) => m.aggregate(&db, &c, p).await,
                    Err(e) => Err(e),
                },
                Mode::Command => match relaxed::document(&t) {
                    Ok(cmd) => m.command(&db, cmd).await.map(|d| vec![d]),
                    Err(e) => Err(e),
                },
            };
            took.set(Some(started.elapsed().as_millis()));
            let logged = match md {
                Mode::Find => format!("db.{c}.find({})", t.trim()),
                Mode::Aggregate => format!("db.{c}.aggregate({})", t.trim()),
                Mode::Command => format!("db.runCommand({})", t.trim()),
            };
            nosql::log(state, conn, &db, "MongoDB query", logged, started, result.as_ref().ok().map(Vec::len), result.clone().err());
            match result {
                Ok(d) => docs.set(d),
                Err(e) => error.set(Some(e)),
            }
            generation += 1;
            busy.set(false);
        });
    };
    // Commands and $out/$merge pipelines are checked by the client on read-only
    // connections; "Confirm" connections ask before anything but Find.
    let submit = move || {
        let mut pending = pending;
        if *mode.peek() != Mode::Find && nosql::needs_confirm(state, conn) {
            pending.set(Some(text.peek().clone()));
        } else {
            exec();
        }
    };

    // Converted once per fetch, not on every keystroke in the filter boxes.
    let out = use_memo(move || grid(&docs.read()));
    let n = docs.read().len();
    let md = mode();

    rsx! {
        div { class: "table-view mongo-query", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-routine",
                    Icon { icon: LdBraces }
                }
                div { class: "table-title",
                    h2 { "MongoDB query" }
                    span { class: "muted", "{db}" }
                }
                span { class: "spacer" }
                div { class: "seg-row",
                    for m in [Mode::Find, Mode::Aggregate, Mode::Command] {
                        button {
                            key: "{m.label()}",
                            class: if md == m { "seg active" } else { "seg" },
                            onclick: move |_| mode.set(m),
                            "{m.label()}"
                        }
                    }
                }
                if md != Mode::Command {
                    select {
                        class: "coll-pick",
                        title: "Collection",
                        value: "{coll}",
                        onchange: move |e| coll.set(e.value()),
                        for c in colls() {
                            option {
                                key: "{c}",
                                value: "{c}",
                                selected: *coll.read() == c,
                                "{c}"
                            }
                        }
                    }
                }
                button {
                    class: "btn btn-primary",
                    disabled: busy(),
                    title: "Run (Ctrl+Enter)",
                    onclick: move |_| submit(),
                    if busy() {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                    } else {
                        Icon { icon: LdPlay }
                    }
                    "Run"
                }
            }
            textarea {
                class: "mongo-editor",
                value: "{text}",
                placeholder: "{md.hint()}",
                spellcheck: false,
                autocomplete: "off",
                autocapitalize: "off",
                oninput: move |e| text.set(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter && e.modifiers().ctrl() {
                        e.prevent_default();
                        submit();
                    }
                },
            }
            if let Some(e) = error() {
                div { class: "alert err key-error",
                    Icon { icon: LdCircleAlert }
                    span { "{e}" }
                }
            }
            div { class: "key-toolbar",
                span { class: "muted num",
                    "{n} document"
                    if n != 1 {
                        "s"
                    }
                    if n as i64 >= mongo::MAX_DOCS && md != Mode::Command {
                        " (limit)"
                    }
                    if let Some(ms) = took() {
                        " · {ms} ms"
                    }
                }
                span { class: "spacer" }
                div { class: "seg-row",
                    button {
                        class: if !json_view() { "seg active" } else { "seg" },
                        title: "Grid",
                        onclick: move |_| json_view.set(false),
                        Icon { icon: LdTable }
                    }
                    button {
                        class: if json_view() { "seg active" } else { "seg" },
                        title: "JSON",
                        onclick: move |_| json_view.set(true),
                        Icon { icon: LdBraces }
                    }
                }
            }
            if json_view() {
                pre { class: "mongo-json", "{as_json(&docs.read())}" }
            } else {
                div { class: "key-grid",
                    ResultGrid {
                        key: "{generation}",
                        out: out(),
                        summary: String::new(),
                        conn,
                        database: db.clone(),
                    }
                }
            }
        }
        if let Some(t) = pending() {
            ConfirmDialog {
                title: "Run this {md.label().to_lowercase()}?",
                detail: t,
                action: "Run".to_string(),
                danger: false,
                on_confirm: move |_| {
                    pending.set(None);
                    exec();
                },
                on_cancel: move |_| pending.set(None),
            }
        }
    }
}
