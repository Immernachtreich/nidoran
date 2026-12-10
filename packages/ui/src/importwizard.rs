//! Import wizard: pick a file (CSV, TSV, JSON, Excel, SQL), choose where its rows go
//! (a new table or an existing one, with column mapping), review, and run.

use std::path::PathBuf;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{
        LdArrowRight, LdCheck, LdCircleAlert, LdCircleCheck, LdFileInput, LdLoaderCircle, LdSquarePlus, LdTable, LdX,
    },
    Icon,
};

use crate::{
    app::AppState,
    db::{Column, ImportPlan, SchemaTable, TableRef},
    import::{
        detect_delimiter, infer_type, parse_delimited, parse_json, read_workbook, table_name_from, workbook_sheets,
        Sheet, SourceFormat,
    },
    sql,
};

/// What a file parsed into.
#[derive(Clone, PartialEq, Debug)]
enum Parsed {
    Rows(Sheet),
    Script(String),
}

/// A column of a new table: which source column feeds it, and its name and type.
#[derive(Clone, PartialEq, Debug)]
struct NewColumn {
    source: usize,
    include: bool,
    name: String,
    data_type: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Create,
    Append,
}

/// Rows shown in previews.
const PREVIEW_ROWS: usize = 8;

/// The wizard as a dialog. `append_to` preselects appending to that table.
/// `on_done` runs after a successful import (to refresh the object list).
#[component]
pub fn ImportWizard(
    conn: u64,
    database: String,
    append_to: Option<String>,
    on_close: EventHandler<()>,
    on_done: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let engine = state.sessions.read().get(&conn).map(|s| s.config.engine);
    let mut step = use_signal(|| 1u8);

    // Source
    let mut path = use_signal(|| None::<PathBuf>);
    let mut format = use_signal(|| SourceFormat::Csv);
    let mut delimiter = use_signal(|| None::<char>);
    let mut header = use_signal(|| true);
    let mut empty_null = use_signal(|| true);
    let mut sheets = use_signal(Vec::<String>::new);
    let mut sheet = use_signal(|| None::<String>);
    let mut pick_error = use_signal(|| None::<String>);

    // Target
    let mut mode = use_signal(|| if append_to.is_some() { Mode::Append } else { Mode::Create });
    let mut new_name = use_signal(String::new);
    let mut new_columns = use_signal(Vec::<NewColumn>::new);
    let mut target = use_signal(|| append_to.clone());
    // Per source column: the target column it goes into, if any.
    let mut mapping = use_signal(Vec::<Option<String>>::new);

    // Run
    let mut running = use_signal(|| false);
    let mut progress = use_signal(|| 0u64);
    let mut outcome = use_signal(|| None::<Result<String, String>>);

    let db = use_signal(|| database.clone());
    let tables = use_resource(move || async move {
        let pool = state.sessions.peek().get(&conn).and_then(|s| s.sql());
        match pool {
            Some(pool) => pool.columns(&db()).await.unwrap_or_default(),
            None => Vec::new(),
        }
    });

    // Re-read the file whenever it or a reading option changes. Parsing runs off the UI thread.
    let parsed = use_resource(move || async move {
        let (Some(file), fmt, delim, head, null, sheet_name) =
            (path(), format(), delimiter(), header(), empty_null(), sheet())
        else {
            return None;
        };
        let result = tokio::task::spawn_blocking(move || -> Result<Parsed, String> {
            if fmt == SourceFormat::Xlsx {
                let names = workbook_sheets(&file)?;
                let name = sheet_name.or_else(|| names.first().cloned()).ok_or("The workbook has no sheets")?;
                return read_workbook(&file, &name, head).map(Parsed::Rows);
            }
            let bytes = std::fs::read(&file).map_err(|e| format!("Could not read {}: {e}", file.display()))?;
            let text = String::from_utf8(bytes).map_err(|_| "The file isn't UTF-8 text".to_string())?;
            Ok(match fmt {
                SourceFormat::Sql => Parsed::Script(text),
                SourceFormat::Json => Parsed::Rows(parse_json(&text)?),
                SourceFormat::Tsv => Parsed::Rows(parse_delimited(&text, '\t', head, null)),
                _ => {
                    let d = delim.unwrap_or_else(|| detect_delimiter(&text));
                    Parsed::Rows(parse_delimited(&text, d, head, null))
                }
            })
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        Some(result)
    });

    // A newly parsed file resets the column plan: inferred types, names matched to the target.
    use_effect(move || {
        let Some(Some(Ok(Parsed::Rows(s)))) = &*parsed.read() else { return };
        let Some(engine) = engine else { return };
        let cols = s
            .columns
            .iter()
            .enumerate()
            .map(|(i, name)| NewColumn {
                source: i,
                include: true,
                name: name.clone(),
                data_type: infer_type(engine, s.rows.iter().map(|r| r[i].as_deref())),
            })
            .collect();
        new_columns.set(cols);
        mapping.set(auto_map(&s.columns, target.peek().as_deref(), tables.peek().as_deref().unwrap_or_default()));
    });

    // What renders need from the parsed file, worked out once per parse: its columns, row
    // count and first rows. The whole file (maybe 100k rows) is never cloned on a render.
    let view = use_memo(move || -> (Option<Result<Parsed, String>>, usize) {
        match parsed.read().as_ref().and_then(|p| p.as_ref()) {
            None => (None, 0),
            Some(Err(e)) => (Some(Err(e.clone())), 0),
            Some(Ok(Parsed::Script(t))) => (Some(Ok(Parsed::Script(t.clone()))), 0),
            Some(Ok(Parsed::Rows(s))) => {
                let preview = Sheet { columns: s.columns.clone(), rows: s.rows.iter().take(PREVIEW_ROWS).cloned().collect() };
                (Some(Ok(Parsed::Rows(preview))), s.rows.len())
            }
        }
    });

    let Some(engine) = engine else { return rsx! {} };
    // Rows here are only the preview; `total_rows` is the file's count.
    let (parsed_now, total_rows) = view();
    let sheet_data: Option<Sheet> = match &parsed_now {
        Some(Ok(Parsed::Rows(s))) => Some(s.clone()),
        _ => None,
    };
    let script: Option<String> = match &parsed_now {
        Some(Ok(Parsed::Script(t))) => Some(t.clone()),
        _ => None,
    };
    let is_script = format() == SourceFormat::Sql;
    let known: Vec<SchemaTable> = tables.read().clone().unwrap_or_default();
    let target_table: Option<SchemaTable> =
        target().and_then(|name| known.iter().find(|t| t.name == name).cloned());

    // The plan and the rows it inserts, from the current choices. With `with_rows` false
    // (the review step) the rows are left out, so a render doesn't copy the whole file.
    let build_with = move |with_rows: bool| -> Option<(ImportPlan, Vec<Vec<Option<String>>>)> {
        let guard = parsed.peek();
        let Some(Some(Ok(Parsed::Rows(s)))) = &*guard else { return None };
        let base = TableRef { database: db(), schema: None, name: String::new(), display: String::new() };
        match mode() {
            Mode::Create => {
                let cols: Vec<NewColumn> = new_columns.peek().iter().filter(|c| c.include).cloned().collect();
                let name = new_name.peek().trim().to_string();
                let plan = ImportPlan {
                    table: TableRef { name: name.clone(), display: name, schema: default_schema(engine), ..base },
                    columns: cols.iter().map(|c| Column { name: c.name.trim().into(), data_type: c.data_type.clone() }).collect(),
                    create: true,
                };
                let rows = if with_rows {
                    s.rows.iter().map(|r| cols.iter().map(|c| r[c.source].clone()).collect()).collect()
                } else {
                    Vec::new()
                };
                Some((plan, rows))
            }
            Mode::Append => {
                let t = tables.peek().as_deref().unwrap_or_default().iter().find(|t| Some(&t.name) == target.peek().as_ref()).cloned()?;
                let pairs: Vec<(usize, Column)> = mapping
                    .peek()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| m.as_ref().and_then(|name| t.columns.iter().find(|c| &c.name == name)).map(|c| (i, c.clone())))
                    .collect();
                let plan = ImportPlan {
                    table: TableRef { name: t.name.clone(), display: t.name.clone(), schema: t.schema.clone(), ..base },
                    columns: pairs.iter().map(|(_, c)| c.clone()).collect(),
                    create: false,
                };
                let rows = if with_rows {
                    s.rows.iter().map(|r| pairs.iter().map(|(i, _)| r[*i].clone()).collect()).collect()
                } else {
                    Vec::new()
                };
                Some((plan, rows))
            }
        }
    };

    // Why the current step can't go on, if it can't.
    let blocker: Option<String> = match (step(), is_script) {
        (1, _) if path().is_none() => Some("Choose a file".into()),
        (1, _) => match &parsed_now {
            None => Some("Reading…".into()),
            Some(Err(e)) => Some(e.clone()),
            Some(Ok(Parsed::Rows(s))) if s.rows.is_empty() => Some("The file has no rows".into()),
            _ => None,
        },
        (2, false) => match mode() {
            Mode::Create => {
                let cols: Vec<NewColumn> = new_columns.read().iter().filter(|c| c.include).cloned().collect();
                let name = new_name.read().trim().to_string();
                let mut names: Vec<String> = cols.iter().map(|c| c.name.trim().to_lowercase()).collect();
                names.sort();
                names.dedup();
                if name.is_empty() {
                    Some("Name the new table".into())
                } else if known.iter().any(|t| t.name.eq_ignore_ascii_case(&name)) {
                    Some(format!("A table named {name} already exists; append to it instead"))
                } else if cols.is_empty() {
                    Some("Include at least one column".into())
                } else if cols.iter().any(|c| c.name.trim().is_empty() || c.data_type.trim().is_empty()) {
                    Some("Every column needs a name and a type".into())
                } else if names.len() != cols.len() {
                    Some("Column names must be unique".into())
                } else {
                    None
                }
            }
            Mode::Append if target_table.is_none() => Some("Choose a table".into()),
            Mode::Append if mapping.read().iter().all(Option::is_none) => Some("Map at least one column".into()),
            Mode::Append => None,
        },
        _ => None,
    };

    let run = move |_| {
        let Some(pool) = state.sessions.peek().get(&conn).and_then(|s| s.sql()) else { return };
        running.set(true);
        progress.set(0);
        outcome.set(None);
        if let Some(Some(Ok(Parsed::Script(text)))) = parsed.peek().clone() {
            spawn(async move {
                let result = pool.run(&db(), &text).await;
                outcome.set(Some(result.map(|out| {
                    format!("Script ran: {} statement{}", out.statements, if out.statements == 1 { "" } else { "s" })
                })));
                running.set(false);
                on_done.call(());
            });
            return;
        }
        let Some((plan, rows)) = build_with(true) else {
            running.set(false);
            return;
        };
        spawn(async move {
            let result = pool.import_rows(&plan, &rows, &mut |done| progress.set(done)).await;
            outcome.set(Some(result.map(|n| {
                format!("Imported {n} row{} into {}", if n == 1 { "" } else { "s" }, plan.table.name)
            })));
            running.set(false);
            on_done.call(());
        });
    };

    // A file was picked (native dialog on desktop, system picker on Android).
    let accept_file = move |file: PathBuf| {
        spawn(async move {
            pick_error.set(None);
            match SourceFormat::detect(&file) {
                Some(f) => format.set(f),
                None => pick_error.set(Some("Unknown file type; pick the format below".into())),
            }
            sheets.set(Vec::new());
            sheet.set(None);
            if format() == SourceFormat::Xlsx {
                let f = file.clone();
                let names = tokio::task::spawn_blocking(move || workbook_sheets(&f)).await.ok().and_then(Result::ok);
                sheets.set(names.unwrap_or_default());
            }
            delimiter.set(None);
            if new_name.peek().is_empty() || mode() == Mode::Create {
                new_name.set(table_name_from(&file));
            }
            path.set(Some(file));
            outcome.set(None);
        });
    };

    let finished = matches!(outcome(), Some(Ok(_)));
    let steps = ["Source", "Target", "Review"];

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| {
                if !running() {
                    on_close.call(());
                }
            },
        }
        div {
            class: "modal import-modal",
            role: "dialog",
            aria_label: "Import data",
            tabindex: -1,
            onkeydown: move |e| {
                if e.key() == Key::Escape && !running() {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Import data into {database}" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    disabled: running(),
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            ol { class: "stepper",
                for (i, label) in steps.iter().enumerate() {
                    li {
                        class: match (i as u8 + 1).cmp(&step()) {
                            std::cmp::Ordering::Less => "done",
                            std::cmp::Ordering::Equal => "current",
                            std::cmp::Ordering::Greater => "",
                        },
                        span { class: "step-dot",
                            if (i as u8 + 1) < step() {
                                Icon { icon: LdCheck }
                            } else {
                                "{i + 1}"
                            }
                        }
                        "{label}"
                    }
                }
            }

            div { class: "import-body",
                if step() == 1 {
                    div { class: "file-pick",
                        FilePickerButton {
                            label: if path().is_some() { "Choose another file…" } else { "Choose file…" },
                            on_pick: accept_file,
                            on_error: move |e| pick_error.set(Some(e)),
                        }
                        if let Some(p) = path() {
                            div { class: "file-name",
                                span {
                                    "{p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()}"
                                }
                                span { class: "muted",
                                    "{p.parent().map(|d| d.display().to_string()).unwrap_or_default()}"
                                }
                            }
                        } else {
                            span { class: "muted", "CSV, TSV, JSON, Excel (.xlsx, .xls, .ods) or SQL" }
                        }
                    }
                    if let Some(e) = pick_error() {
                        p { class: "hint", "{e}" }
                    }
                    if path().is_some() {
                        div { class: "import-options",
                            label { class: "field",
                                span { class: "field-label", "Format" }
                                select {
                                    onchange: move |e| {
                                        if let Some(f) = SourceFormat::ALL.into_iter().find(|f| f.key() == e.value()) {
                                            format.set(f);
                                        }
                                    },
                                    for f in SourceFormat::ALL {
                                        option {
                                            value: f.key(),
                                            selected: format() == f,
                                            "{f.label()}"
                                        }
                                    }
                                }
                            }
                            if format() == SourceFormat::Csv {
                                label { class: "field",
                                    span { class: "field-label", "Delimiter" }
                                    select { onchange: move |e| delimiter.set(e.value().chars().next().filter(|_| e.value() != "auto")),
                                        option {
                                            value: "auto",
                                            selected: delimiter().is_none(),
                                            "Auto-detect"
                                        }
                                        option {
                                            value: ",",
                                            selected: delimiter() == Some(','),
                                            "Comma  ,"
                                        }
                                        option {
                                            value: ";",
                                            selected: delimiter() == Some(';'),
                                            "Semicolon  ;"
                                        }
                                        option {
                                            value: "\t",
                                            selected: delimiter() == Some('\t'),
                                            "Tab"
                                        }
                                        option {
                                            value: "|",
                                            selected: delimiter() == Some('|'),
                                            "Pipe  |"
                                        }
                                    }
                                }
                            }
                            if format() == SourceFormat::Xlsx && sheets.read().len() > 1 {
                                label { class: "field",
                                    span { class: "field-label", "Sheet" }
                                    select { onchange: move |e| sheet.set(Some(e.value())),
                                        for name in sheets.read().iter().cloned() {
                                            option {
                                                value: "{name}",
                                                selected: sheet().as_deref() == Some(name.as_str()),
                                                "{name}"
                                            }
                                        }
                                    }
                                }
                            }
                            if matches!(format(), SourceFormat::Csv | SourceFormat::Tsv | SourceFormat::Xlsx) {
                                label { class: "check",
                                    input {
                                        r#type: "checkbox",
                                        checked: header(),
                                        onchange: move |e| header.set(e.checked()),
                                    }
                                    "First row is column names"
                                }
                            }
                            if matches!(format(), SourceFormat::Csv | SourceFormat::Tsv) {
                                label { class: "check",
                                    input {
                                        r#type: "checkbox",
                                        checked: empty_null(),
                                        onchange: move |e| empty_null.set(e.checked()),
                                    }
                                    "Empty values are NULL"
                                }
                            }
                        }
                        match &parsed_now {
                            None => rsx! {
                                div { class: "table-note",
                                    Icon { icon: LdLoaderCircle, class: "spin" }
                                    "Reading file…"
                                }
                            },
                            Some(Err(e)) => rsx! {
                                div { class: "alert err",
                                    Icon { icon: LdCircleAlert }
                                    span { class: "pre-wrap", "{e}" }
                                }
                            },
                            Some(Ok(Parsed::Script(text))) => rsx! {
                                p { class: "section-label", "Script preview" }
                                ScriptPreview { text: text.clone() }
                            },
                            Some(Ok(Parsed::Rows(s))) => rsx! {
                                p { class: "section-label",
                                    "Preview · {total_rows} row{plural(total_rows)}, {s.columns.len()} column{plural(s.columns.len())}"
                                }
                                Preview { sheet: s.clone() }
                            },
                        }
                    }
                } else if step() == 2 && is_script {
                    p { class: "hint",
                        "The script runs as is in "
                        strong { "{database}" }
                        ". Tables it names are created or filled by its own statements."
                    }
                } else if step() == 2 {
                    div { class: "mode-cards",
                        button {
                            class: if mode() == Mode::Create { "mode-card on" } else { "mode-card" },
                            onclick: move |_| mode.set(Mode::Create),
                            Icon { icon: LdSquarePlus }
                            strong { "New table" }
                            span { class: "muted", "Create a table from the file's columns" }
                        }
                        button {
                            class: if mode() == Mode::Append { "mode-card on" } else { "mode-card" },
                            onclick: move |_| mode.set(Mode::Append),
                            Icon { icon: LdTable }
                            strong { "Existing table" }
                            span { class: "muted", "Append the rows to a table" }
                        }
                    }
                    if mode() == Mode::Create {
                        label { class: "field",
                            span { class: "field-label", "Table name" }
                            input {
                                r#type: "text",
                                value: "{new_name}",
                                spellcheck: false,
                                oninput: move |e| new_name.set(e.value()),
                            }
                        }
                        p { class: "section-label", "Columns" }
                        div { class: "map-table",
                            div { class: "map-row map-head",
                                span {}
                                span { "From file" }
                                span {}
                                span { "Column name" }
                                span { "Type" }
                            }
                            for (i, c) in new_columns.read().iter().cloned().enumerate() {
                                div { class: if c.include { "map-row" } else { "map-row off" },
                                    input {
                                        r#type: "checkbox",
                                        checked: c.include,
                                        title: "Include this column",
                                        onchange: move |e| new_columns.write()[i].include = e.checked(),
                                    }
                                    span { class: "map-source",
                                        "{sheet_data.as_ref().and_then(|s| s.columns.get(c.source)).cloned().unwrap_or_default()}"
                                    }
                                    span { class: "map-arrow",
                                        Icon { icon: LdArrowRight }
                                    }
                                    input {
                                        r#type: "text",
                                        value: "{c.name}",
                                        spellcheck: false,
                                        disabled: !c.include,
                                        oninput: move |e| new_columns.write()[i].name = e.value(),
                                    }
                                    input {
                                        r#type: "text",
                                        class: "type-input",
                                        value: "{c.data_type}",
                                        spellcheck: false,
                                        disabled: !c.include,
                                        oninput: move |e| new_columns.write()[i].data_type = e.value(),
                                    }
                                }
                            }
                        }
                    } else {
                        label { class: "field",
                            span { class: "field-label", "Table" }
                            select {
                                onchange: move |e| {
                                    let name = Some(e.value()).filter(|v| !v.is_empty());
                                    let cols = parsed.peek().clone().flatten().and_then(|r| r.ok());
                                    if let Some(Parsed::Rows(s)) = cols {
                                        mapping
                                            .set(
                                                auto_map(
                                                    &s.columns,
                                                    name.as_deref(),
                                                    tables.peek().as_deref().unwrap_or_default(),
                                                ),
                                            );
                                    }
                                    target.set(name);
                                },
                                option { value: "", selected: target().is_none(), "Choose a table…" }
                                for t in known.iter() {
                                    option {
                                        value: "{t.name}",
                                        selected: target().as_deref() == Some(t.name.as_str()),
                                        "{t.name}"
                                    }
                                }
                            }
                        }
                        if let (Some(t), Some(s)) = (target_table.clone(), sheet_data.clone()) {
                            p { class: "section-label", "Map file columns to table columns" }
                            div { class: "map-table append",
                                div { class: "map-row map-head",
                                    span { "From file" }
                                    span {}
                                    span { "Into column" }
                                }
                                for (i, name) in s.columns.iter().cloned().enumerate() {
                                    div { class: if mapping.read().get(i).cloned().flatten().is_some() { "map-row" } else { "map-row off" },
                                        span { class: "map-source", "{name}" }
                                        span { class: "map-arrow",
                                            Icon { icon: LdArrowRight }
                                        }
                                        select {
                                            onchange: move |e| {
                                                if let Some(slot) = mapping.write().get_mut(i) {
                                                    *slot = Some(e.value()).filter(|v| !v.is_empty());
                                                }
                                            },
                                            option { value: "", "Skip" }
                                            for c in t.columns.iter() {
                                                option {
                                                    value: "{c.name}",
                                                    selected: mapping.read().get(i).cloned().flatten().as_deref() == Some(c.name.as_str()),
                                                    "{c.name}  ·  {c.data_type}"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            p { class: "hint", "Table columns left unmapped get their default value." }
                        }
                    }
                } else {
                    // Review
                    if is_script {
                        p { class: "import-summary",
                            "Run "
                            strong {
                                "{path().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_default()}"
                            }
                            " in "
                            strong { "{database}" }
                        }
                        if let Some(text) = script.clone() {
                            ScriptPreview { text }
                        }
                    } else if let Some((plan, _)) = build_with(false) {
                        p { class: "import-summary",
                            if plan.create {
                                "Create "
                            } else {
                                "Append to "
                            }
                            strong { "{plan.table.name}" }
                            " · {total_rows} row{plural(total_rows)} · {plan.columns.len()} column{plural(plan.columns.len())}"
                        }
                        ScriptPreview { text: plan.preview(engine, total_rows) }
                        p { class: "hint",
                            "Everything runs in one transaction: if a row fails, nothing is imported."
                        }
                    }
                    if running() || finished {
                        div { class: "progress",
                            div {
                                class: "progress-bar",
                                style: "width: {percent(progress(), total_rows, finished)}%",
                            }
                        }
                    }
                    match outcome() {
                        Some(Ok(message)) => rsx! {
                            div { class: "alert ok",
                                Icon { icon: LdCircleCheck }
                                span { "{message}" }
                            }
                        },
                        Some(Err(e)) => rsx! {
                            div { class: "alert err",
                                Icon { icon: LdCircleAlert }
                                span { class: "pre-wrap", "{e}" }
                            }
                        },
                        None => rsx! {},
                    }
                }
            }

            div { class: "actions",
                if let Some(why) = blocker.clone() {
                    span { class: "muted blocker", "{why}" }
                }
                span { class: "spacer" }
                if step() > 1 && !finished {
                    button {
                        class: "btn",
                        disabled: running(),
                        onclick: move |_| step -= 1,
                        "Back"
                    }
                }
                if step() < 3 {
                    button {
                        class: "btn btn-primary",
                        disabled: blocker.is_some(),
                        onclick: move |_| step += 1,
                        "Next"
                    }
                } else if finished {
                    button {
                        class: "btn btn-primary",
                        onclick: move |_| on_close.call(()),
                        "Done"
                    }
                } else {
                    button {
                        class: "btn btn-primary",
                        disabled: running(),
                        onclick: run,
                        if running() {
                            Icon { icon: LdLoaderCircle, class: "spin" }
                            if is_script {
                                "Running…"
                            } else {
                                "Importing {progress()} / {total_rows}…"
                            }
                        } else if is_script {
                            "Run script"
                        } else {
                            "Import"
                        }
                    }
                }
            }
        }
    }
}

/// The first rows of a parsed file.
#[component]
fn Preview(sheet: Sheet) -> Element {
    rsx! {
        div { class: "import-preview grid-wrap",
            table { class: "grid",
                thead {
                    tr {
                        for c in sheet.columns.iter() {
                            th { "{c}" }
                        }
                    }
                }
                tbody {
                    for row in sheet.rows.iter().take(PREVIEW_ROWS) {
                        tr {
                            for v in row.iter() {
                                if let Some(v) = v {
                                    td { title: "{v}", "{v}" }
                                } else {
                                    td { class: "null", "NULL" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Highlighted SQL, cut short for long scripts.
#[component]
fn ScriptPreview(text: String) -> Element {
    const LIMIT: usize = 4_000;
    let cut = text.char_indices().nth(LIMIT).map(|(i, _)| i);
    let shown = cut.map_or(text.as_str(), |i| &text[..i]).to_string();
    rsx! {
        pre { class: "sql-preview",
            for t in sql::tokenize(&shown) {
                span { class: t.kind.class(), "{&shown[t.start..t.end]}" }
            }
            if cut.is_some() {
                span { class: "sx-cmt", "\n-- … {text.len() - shown.len()} more bytes" }
            }
        }
    }
}

/// Source columns matched to `table`'s columns by name, ignoring case.
fn auto_map(source: &[String], table: Option<&str>, tables: &[SchemaTable]) -> Vec<Option<String>> {
    let cols = table.and_then(|n| tables.iter().find(|t| t.name == n)).map(|t| t.columns.as_slice()).unwrap_or_default();
    source
        .iter()
        .map(|s| cols.iter().find(|c| c.name.eq_ignore_ascii_case(s.trim())).map(|c| c.name.clone()))
        .collect()
}

/// Schema for new tables: Postgres's default, nothing elsewhere.
fn default_schema(engine: crate::db::Engine) -> Option<String> {
    (engine == crate::db::Engine::Postgres).then(|| "public".to_string())
}

fn percent(done: u64, total: usize, finished: bool) -> u64 {
    if finished || total == 0 { 100 } else { (done * 100 / total as u64).min(100) }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// "Choose file…" with the native dialog (desktop). `title`, `extensions` and `input_id`
/// default to the data import's.
#[cfg(feature = "desktop")]
#[component]
pub(crate) fn FilePickerButton(
    label: String,
    on_pick: EventHandler<PathBuf>,
    on_error: EventHandler<String>,
    #[props(default)] title: Option<String>,
    #[props(default)] extensions: Option<Vec<String>>,
    #[props(default)] input_id: Option<String>,
) -> Element {
    let _ = (on_error, input_id);
    let title = title.unwrap_or_else(|| "Import data".into());
    let extensions = extensions.unwrap_or_else(|| SourceFormat::EXTENSIONS.iter().map(|e| e.to_string()).collect());
    rsx! {
        button {
            class: "btn btn-primary",
            onclick: move |_| {
                let (title, extensions) = (title.clone(), extensions.clone());
                spawn(async move {
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title(&title)
                        .add_filter("Supported files", &extensions)
                        .add_filter("All files", &["*"])
                        .pick_file()
                        .await;
                    if let Some(f) = picked {
                        on_pick.call(f.path().to_path_buf());
                    }
                });
            },
            Icon { icon: LdFileInput }
            "{label}"
        }
    }
}

/// What the page script sends for a picked file: its name and base64 contents, or an error.
#[cfg(not(feature = "desktop"))]
#[derive(serde::Deserialize)]
pub(crate) struct PickedFile {
    pub name: String,
    pub data: Option<String>,
    pub error: Option<String>,
}

/// Reads the file chosen in the hidden input and sends it to Rust (Android).
/// The system picker hands back a content:// URI, not a path, so the page reads the bytes.
#[cfg(not(feature = "desktop"))]
pub(crate) const READ_PICKED: &str = r#"
let input;
while (!(input = document.getElementById(INPUT_ID))) await new Promise((r) => setTimeout(r, 50));
// Dioxus cancels clicks on file inputs on `window` to show a native dialog instead, which
// on Android is a stub that returns nothing. Stopping the click here lets the WebView open
// Android's own picker (wry's onShowFileChooser).
input.addEventListener('click', (e) => e.stopPropagation());
input.addEventListener('change', () => {
  const file = input.files[0];
  input.value = '';
  if (!file) return;
  if (file.size > 200 * 1024 * 1024) {
    dioxus.send({ name: file.name, error: 'The file is over 200 MB, too large to import on this device' });
    return;
  }
  const reader = new FileReader();
  reader.onload = () => {
    const url = reader.result;
    dioxus.send({ name: file.name, data: url.slice(url.indexOf(',') + 1) });
  };
  reader.onerror = () => dioxus.send({ name: file.name, error: String(reader.error) });
  reader.readAsDataURL(file);
});
"#;

/// "Choose file…" as a real file input, so the tap itself opens Android's picker (it needs
/// a user gesture). The picked file is copied into the app's own storage and imported from there.
#[cfg(not(feature = "desktop"))]
#[component]
pub(crate) fn FilePickerButton(
    label: String,
    on_pick: EventHandler<PathBuf>,
    on_error: EventHandler<String>,
    #[props(default)] title: Option<String>,
    #[props(default)] extensions: Option<Vec<String>>,
    #[props(default)] input_id: Option<String>,
) -> Element {
    let _ = title;
    let input_id = input_id.unwrap_or_else(|| "import-file".into());
    let script = READ_PICKED.replace("INPUT_ID", &format!("{input_id:?}"));
    let mut reading = use_signal(|| false);
    use_future(move || {
        let script = script.clone();
        async move {
        let mut eval = document::eval(&script);
        while let Ok(picked) = eval.recv::<PickedFile>().await {
            reading.set(true);
            let saved = match (picked.data, picked.error) {
                (Some(data), _) => tokio::task::spawn_blocking(move || {
                    let dir = crate::store::dir().unwrap_or_else(std::env::temp_dir).join("imports");
                    save_picked(&dir, &picked.name, &data)
                })
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r),
                (None, e) => Err(e.unwrap_or_else(|| "Could not read the file".into())),
            };
            reading.set(false);
            match saved {
                Ok(path) => on_pick.call(path),
                Err(e) => on_error.call(e),
            }
        }
        }
    });
    let accept: Vec<String> = extensions
        .unwrap_or_else(|| SourceFormat::EXTENSIONS.iter().map(|e| e.to_string()).collect())
        .iter()
        .map(|e| format!(".{e}"))
        .collect();

    rsx! {
        label { class: "btn btn-primary file-input",
            input { id: "{input_id}", r#type: "file", accept: accept.join(",") }
            if reading() {
                Icon { icon: LdLoaderCircle, class: "spin" }
                "Reading…"
            } else {
                Icon { icon: LdFileInput }
                "{label}"
            }
        }
    }
}

/// Write a picked file into the app's storage, replacing earlier picks.
#[cfg(not(feature = "desktop"))]
fn save_picked(dir: &std::path::Path, name: &str, base64_data: &str) -> Result<PathBuf, String> {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(base64_data).map_err(|e| e.to_string())?;
    // Only the latest pick is kept, so imports don't pile up in app storage.
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save the file: {e}"))?;
    // Keep the name (and so its extension) but nothing that could leave the folder.
    let safe: String = name.chars().map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c }).collect();
    let safe = if safe.trim_matches('.').is_empty() { "import".to_string() } else { safe };
    let path = dir.join(safe);
    std::fs::write(&path, bytes).map_err(|e| format!("Could not save the file: {e}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "desktop"))]
    #[test]
    fn saves_picked_files_inside_the_folder() {
        let dir = std::env::temp_dir().join(format!("nidoran-picked-{}", std::process::id()));
        // "a,b" in base64; a name trying to climb out of the folder stays inside it.
        let path = save_picked(&dir, "../../evil.csv", "YSxi").unwrap();
        assert_eq!(path.parent(), Some(dir.as_path()));
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("csv"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a,b");
        // A new pick replaces the old one.
        let second = save_picked(&dir, "two.json", "W10=").unwrap();
        assert!(!path.exists() && second.exists());
        assert!(save_picked(&dir, "x.csv", "not base64!").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn maps_columns_by_name() {
        let tables = [SchemaTable {
            schema: None,
            name: "users".into(),
            columns: vec![
                Column { name: "id".into(), data_type: "int".into() },
                Column { name: "Email".into(), data_type: "text".into() },
            ],
        }];
        let source = ["ID".to_string(), "email ".into(), "extra".into()];
        assert_eq!(auto_map(&source, Some("users"), &tables), [Some("id".into()), Some("Email".into()), None]);
        assert_eq!(auto_map(&source, None, &tables), [None, None, None]);
        assert_eq!(percent(50, 200, false), 25);
    }
}
