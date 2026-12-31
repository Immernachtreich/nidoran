//! Exporting table data to CSV, TSV, JSON, Excel or SQL INSERT statements.
//! Rows stream from the database straight into the file, so large tables don't
//! have to fit in memory.

use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdCircleCheck, LdLoaderCircle, LdX},
    Icon,
};

use crate::dropdown::{Opt, Select};
use crate::{
    app::AppState,
    db::{is_binary, is_numeric, quote_ident, quote_mysql, relation, Column, Engine, Filter, RowSink, Sort, TableRef},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Csv,
    Tsv,
    Json,
    Xlsx,
    Sql,
}

impl Format {
    pub const ALL: [Format; 5] = [Format::Csv, Format::Tsv, Format::Json, Format::Xlsx, Format::Sql];

    pub fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Tsv => "TSV (tab-separated)",
            Format::Json => "JSON",
            Format::Xlsx => "Excel (.xlsx)",
            Format::Sql => "SQL INSERT statements",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Json => "json",
            Format::Xlsx => "xlsx",
            Format::Sql => "sql",
        }
    }
}

/// Excel's limits: rows per sheet (one is the header) and characters per cell.
const XLSX_MAX_ROWS: u32 = 1_048_576;
const XLSX_MAX_CELL: usize = 32_767;

/// Writes rows to a file in one format.
pub struct FileSink {
    format: Format,
    engine: Engine,
    table: TableRef,
    out: Option<BufWriter<File>>,
    /// Excel builds its own file, saved in `finish`.
    xlsx: Option<(rust_xlsxwriter::Workbook, rust_xlsxwriter::Worksheet)>,
    path: PathBuf,
    columns: Vec<Column>,
    numeric: Vec<bool>,
    binary: Vec<bool>,
    rows: u32,
}

impl FileSink {
    pub fn create(path: &Path, format: Format, engine: Engine, table: &TableRef) -> Result<Self, String> {
        let err = |e: &dyn std::fmt::Display| format!("Could not write {}: {e}", path.display());
        let (out, xlsx) = if format == Format::Xlsx {
            let mut book = rust_xlsxwriter::Workbook::new();
            let mut sheet = book.new_worksheet_with_constant_memory().map_err(|e| err(&e))?;
            // Sheet names are capped at 31 characters and can't hold some symbols.
            let name: String =
                table.name.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect::<String>();
            if !name.is_empty() {
                let _ = sheet.set_name(name);
            }
            (None, Some((book, sheet)))
        } else {
            (Some(BufWriter::new(File::create(path).map_err(|e| err(&e))?)), None)
        };
        Ok(Self {
            format,
            engine,
            table: table.clone(),
            out,
            xlsx,
            path: path.to_path_buf(),
            columns: Vec::new(),
            numeric: Vec::new(),
            binary: Vec::new(),
            rows: 0,
        })
    }

    fn write(&mut self, text: &str) -> Result<(), String> {
        let out = self.out.as_mut().expect("text formats have a writer");
        out.write_all(text.as_bytes()).map_err(|e| format!("Could not write {}: {e}", self.path.display()))
    }

    /// Close the file (JSON's closing bracket, Excel's zip).
    pub fn finish(mut self) -> Result<(), String> {
        if self.format == Format::Json {
            self.write(if self.rows == 0 { "]\n" } else { "\n]\n" })?;
        }
        let path = self.path.clone();
        let err = |e: &dyn std::fmt::Display| format!("Could not write {}: {e}", path.display());
        if let Some(mut out) = self.out.take() {
            out.flush().map_err(|e| err(&e))?;
        }
        if let Some((mut book, sheet)) = self.xlsx.take() {
            book.push_worksheet(sheet);
            book.save(&path).map_err(|e| err(&e))?;
        }
        Ok(())
    }
}

impl RowSink for FileSink {
    fn columns(&mut self, columns: &[Column]) -> Result<(), String> {
        self.columns = columns.to_vec();
        self.numeric = columns.iter().map(|c| is_numeric(self.engine, &c.data_type)).collect();
        self.binary = columns
            .iter()
            .map(|c| {
                let base = c.data_type.split('(').next().unwrap_or_default().trim().to_ascii_lowercase();
                is_binary(&base) || base == "bytea"
            })
            .collect();
        let names: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        match self.format {
            Format::Csv => self.write(&(delimited(&names.iter().map(|n| Some(n.clone())).collect::<Vec<_>>(), ',') + "\r\n")),
            Format::Tsv => self.write(&(delimited(&names.iter().map(|n| Some(n.clone())).collect::<Vec<_>>(), '\t') + "\n")),
            Format::Json => self.write("["),
            Format::Sql => Ok(()),
            Format::Xlsx => {
                let bold = rust_xlsxwriter::Format::new().set_bold();
                let (_, sheet) = self.xlsx.as_mut().expect("xlsx sink");
                for (i, name) in names.iter().enumerate() {
                    sheet.write_string_with_format(0, i as u16, name.as_str(), &bold).map_err(|e| e.to_string())?;
                }
                Ok(())
            }
        }
    }

    fn row(&mut self, values: Vec<Option<String>>) -> Result<(), String> {
        let line = match self.format {
            Format::Csv => Some(delimited(&values, ',') + "\r\n"),
            Format::Tsv => Some(delimited(&values, '\t') + "\n"),
            Format::Json => {
                let object: serde_json::Map<String, serde_json::Value> = self
                    .columns
                    .iter()
                    .zip(&values)
                    .zip(&self.numeric)
                    .map(|((c, v), &numeric)| (c.name.clone(), json_value(v.as_deref(), numeric)))
                    .collect();
                let text = serde_json::to_string(&object).map_err(|e| e.to_string())?;
                Some(format!("{}\n  {text}", if self.rows == 0 { "" } else { "," }))
            }
            Format::Sql => Some(insert_sql(self.engine, &self.table, &self.columns, &self.numeric, &self.binary, &values)),
            Format::Xlsx => {
                let row = self.rows + 1;
                if row >= XLSX_MAX_ROWS {
                    return Err(format!("Excel sheets hold at most {} rows; export as CSV instead.", XLSX_MAX_ROWS - 1));
                }
                let (_, sheet) = self.xlsx.as_mut().expect("xlsx sink");
                for (i, (v, &numeric)) in values.iter().zip(&self.numeric).enumerate() {
                    let Some(v) = v else { continue };
                    let col = i as u16;
                    let written = match v.parse::<f64>() {
                        Ok(n) if numeric && n.is_finite() => sheet.write_number(row, col, n),
                        _ => sheet.write_string(row, col, v.chars().take(XLSX_MAX_CELL).collect::<String>()),
                    };
                    written.map_err(|e| e.to_string())?;
                }
                None
            }
        };
        if let Some(line) = line {
            self.write(&line)?;
        }
        self.rows += 1;
        Ok(())
    }
}

/// One CSV/TSV line (no line ending). NULL is an empty field. Fields holding the
/// separator, quotes or line breaks are quoted, with quotes doubled (RFC 4180).
fn delimited(values: &[Option<String>], sep: char) -> String {
    values
        .iter()
        .map(|v| match v {
            None => String::new(),
            Some(v) if v.contains([sep, '"', '\n', '\r']) => format!("\"{}\"", v.replace('"', "\"\"")),
            Some(v) => v.clone(),
        })
        .collect::<Vec<_>>()
        .join(&sep.to_string())
}

/// Numbers stay numbers, everything else is a string; NULL is null.
fn json_value(v: Option<&str>, numeric: bool) -> serde_json::Value {
    match v {
        None => serde_json::Value::Null,
        Some(v) if numeric => serde_json::from_str::<serde_json::Number>(v)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|_| serde_json::Value::String(v.into())),
        Some(v) => serde_json::Value::String(v.into()),
    }
}

/// A value as read by `Pool::export_rows`, written back as a SQL literal.
pub(crate) fn literal(engine: Engine, v: Option<&str>, numeric: bool, binary: bool) -> String {
    let Some(v) = v else { return "NULL".to_string() };
    let hex = v.strip_prefix("0x").filter(|h| h.chars().all(|c| c.is_ascii_hexdigit()));
    match hex {
        _ if numeric && v.parse::<f64>().is_ok() => v.to_string(),
        // Binary values arrive as 0x… hex; Postgres bytea arrives as \x… text, which it reads back as is.
        Some(h) if binary && engine != Engine::Postgres => format!("X'{h}'"),
        _ if engine == Engine::MySql => format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''")),
        _ => format!("'{}'", v.replace('\'', "''")),
    }
}

/// `INSERT INTO table (…) VALUES (…);` for one row, in the source engine's dialect.
pub(crate) fn insert_sql(
    engine: Engine,
    table: &TableRef,
    columns: &[Column],
    numeric: &[bool],
    binary: &[bool],
    values: &[Option<String>],
) -> String {
    let quote = if engine == Engine::MySql { quote_mysql } else { quote_ident };
    let names: Vec<String> = columns.iter().map(|c| quote(&c.name)).collect();
    let literals: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(i, v)| literal(engine, v.as_deref(), numeric.get(i) == Some(&true), binary.get(i) == Some(&true)))
        .collect();
    insert_into(&relation(engine, table), &names, &literals)
}

/// `INSERT INTO target (names) VALUES (literals);` and a line break.
pub(crate) fn insert_into(target: &str, names: &[String], literals: &[String]) -> String {
    format!("INSERT INTO {target} ({}) VALUES ({});\n", names.join(", "), literals.join(", "))
}

/// Export options, then a native save dialog. `filters`/`sort`/`visible` are the tab's
/// current view, used when the matching options are on.
#[component]
pub fn ExportDataDialog(
    conn: u64,
    table: TableRef,
    filters: Vec<Filter>,
    sort: Option<Sort>,
    visible: Vec<String>,
    all_columns: usize,
    on_close: EventHandler<()>,
) -> Element {
    let state = use_context::<AppState>();
    let mut format = use_signal(|| Format::Csv);
    let mut use_view = use_signal(|| true);
    let mut only_visible = use_signal(|| true);
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<String, String>>);
    let has_view = !filters.is_empty() || sort.is_some();
    let hidden = all_columns.saturating_sub(visible.len());

    let display = table.display.clone();
    let start = move |_| {
        let Some((pool, engine)) = state.sessions.peek().get(&conn).and_then(|s| Some((s.sql()?, s.config.engine))) else {
            return;
        };
        let (table, fmt) = (table.clone(), format());
        let (filters, sort) = if use_view() { (filters.clone(), sort.clone()) } else { (Vec::new(), None) };
        let only = (only_visible() && hidden > 0).then(|| visible.clone());
        busy.set(true);
        result.set(None);
        spawn(async move {
            let outcome = async {
                let Some(path) = pick_path(&table.name, fmt).await else { return Ok(None) };
                let mut sink = FileSink::create(&path, fmt, engine, &table)?;
                let rows = pool.export_rows(&table, &filters, sort.as_ref(), only.as_deref(), &mut sink).await?;
                sink.finish()?;
                Ok::<_, String>(Some(format!(
                    "Exported {rows} row{} to {}",
                    if rows == 1 { "" } else { "s" },
                    path.display()
                )))
            }
            .await;
            busy.set(false);
            match outcome {
                Ok(Some(message)) => result.set(Some(Ok(message))),
                Ok(None) => {}
                Err(e) => result.set(Some(Err(e))),
            }
        });
    };

    rsx! {
        div {
            class: "modal-backdrop",
            onclick: move |_| {
                if !busy() {
                    on_close.call(());
                }
            },
        }
        div {
            class: "modal export-modal",
            role: "dialog",
            aria_label: "Export data",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape && !busy() {
                    on_close.call(());
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Export {display}" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    disabled: busy(),
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            label { class: "field",
                span { class: "field-label", "Format" }
                Select {
                    disabled: busy(),
                    value: format().extension(),
                    options: Format::ALL.iter().map(|f| Opt::new(f.extension(), f.label())).collect::<Vec<_>>(),
                    onchange: move |v: String| {
                        if let Some(f) = Format::ALL.into_iter().find(|f| f.extension() == v) {
                            format.set(f);
                        }
                    },
                }
            }
            if has_view {
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: use_view(),
                        disabled: busy(),
                        onchange: move |e| use_view.set(e.checked()),
                    }
                    "Only rows matching the current filters, in the current sort order"
                }
            }
            if hidden > 0 {
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: only_visible(),
                        disabled: busy(),
                        onchange: move |e| only_visible.set(e.checked()),
                    }
                    "Only visible columns ({hidden} hidden)"
                }
            }
            p { class: "hint modal-hint",
                "Exports every matching row with full values, not just the rows loaded in the grid."
            }
            match result() {
                Some(Ok(message)) => rsx! {
                    div { class: "alert ok",
                        Icon { icon: LdCircleCheck }
                        span { class: "pre-wrap", "{message}" }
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
            div { class: "actions",
                span { class: "spacer" }
                button {
                    class: "btn",
                    disabled: busy(),
                    onclick: move |_| on_close.call(()),
                    "Close"
                }
                button {
                    class: "btn btn-primary",
                    disabled: busy(),
                    onclick: start,
                    if busy() {
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Exporting…"
                    } else {
                        "Export…"
                    }
                }
            }
        }
    }
}

/// Where to save, from a native dialog. None if cancelled.
#[cfg(feature = "desktop")]
async fn pick_path(table: &str, format: Format) -> Option<PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title("Export table data")
        .set_file_name(format!("{table}.{}", format.extension()))
        .add_filter(format.label(), &[format.extension()])
        .save_file()
        .await
        .map(|f| f.path().to_path_buf())
}

/// No save dialog on Android: write to the app's export folder.
// shortcut: that folder isn't visible to the user without a file manager with root; add a share
// sheet (Android intent) for real use.
#[cfg(not(feature = "desktop"))]
async fn pick_path(table: &str, format: Format) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("nidoran-exports");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(format!("{table}.{}", format.extension())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{connect, parse_filter, ConnConfig};

    #[test]
    fn quotes_csv_and_builds_inserts() {
        let row = vec![Some("a,b".into()), Some("say \"hi\"".into()), None, Some("line\nbreak".into()), Some("plain".into())];
        assert_eq!(delimited(&row, ','), "\"a,b\",\"say \"\"hi\"\"\",,\"line\nbreak\",plain");
        assert_eq!(delimited(&[Some("a,b".into()), Some("t\tab".into())], '\t'), "a,b\t\"t\tab\"");

        let t = TableRef { database: "shop".into(), schema: None, name: "t".into(), display: "t".into() };
        let cols = [
            Column { name: "id".into(), data_type: "int".into() },
            Column { name: "name".into(), data_type: "varchar(5)".into() },
            Column { name: "raw".into(), data_type: "varbinary(4)".into() },
        ];
        let sql = insert_sql(
            Engine::MySql,
            &t,
            &cols,
            &[true, false, false],
            &[false, false, true],
            &[Some("7".into()), Some("it's \\".into()), Some("0x00FF".into())],
        );
        assert_eq!(sql, "INSERT INTO `shop`.`t` (`id`, `name`, `raw`) VALUES (7, 'it''s \\\\', X'00FF');\n");
        assert_eq!(json_value(Some("1.50"), true), serde_json::json!(1.50));
        assert_eq!(json_value(Some("007"), false), serde_json::json!("007"));
    }

    /// Every format on a real (SQLite) table, with a filter, a sort and long values.
    #[tokio::test]
    async fn exports_every_format() {
        let dir = std::env::temp_dir().join(format!("nidoran-dataexport-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("t.db");
        std::fs::File::create(&db).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: db.display().to_string(), ..Default::default() };
        let (pool, ..) = connect(&c).await.unwrap();
        let long = "x".repeat(2000);
        pool.run(
            "main",
            &format!("create table t (id integer, name text, data blob); insert into t values (1, 'a,b', x'0102'), (2, '{long}', null), (3, null, null)"),
        )
        .await
        .unwrap();
        let t = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let filters = [parse_filter("id", "<3").unwrap()];
        let sort = Sort { column: "id".into(), descending: true };

        for format in Format::ALL {
            let path = dir.join(format!("out.{}", format.extension()));
            let mut sink = FileSink::create(&path, format, Engine::Sqlite, &t).unwrap();
            let rows = pool.export_rows(&t, &filters, Some(&sort), None, &mut sink).await.unwrap();
            sink.finish().unwrap();
            assert_eq!(rows, 2, "{format:?}");
            if format == Format::Xlsx {
                // A zip file.
                assert_eq!(&std::fs::read(&path).unwrap()[..2], b"PK");
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(&long), "{format:?} keeps full values");
            match format {
                Format::Csv => assert!(text.starts_with(&format!("id,name,data\r\n2,{long},\r\n1,\"a,b\",0x0102\r\n"))),
                Format::Json => {
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    assert_eq!(v[1], serde_json::json!({"id": 1, "name": "a,b", "data": "0x0102"}));
                }
                Format::Sql => assert!(text.ends_with("INSERT INTO \"main\".\"t\" (\"id\", \"name\", \"data\") VALUES (1, 'a,b', X'0102');\n")),
                _ => {}
            }
        }
        // Only some columns, in the given order.
        let path = dir.join("cols.csv");
        let mut sink = FileSink::create(&path, Format::Csv, Engine::Sqlite, &t).unwrap();
        pool.export_rows(&t, &[], None, Some(&["name".into(), "id".into()]), &mut sink).await.unwrap();
        sink.finish().unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("name,id\r\n\"a,b\",1\r\n"));
        pool.close().await;
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
