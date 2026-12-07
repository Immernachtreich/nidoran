//! Reading data files for import (CSV, TSV, JSON, Excel, SQL) into rows of text,
//! and guessing column types for new tables.

use std::path::Path;

use crate::db::Engine;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SourceFormat {
    Csv,
    Tsv,
    Json,
    Xlsx,
    /// A script, run as is.
    Sql,
}

impl SourceFormat {
    pub const ALL: [SourceFormat; 5] =
        [SourceFormat::Csv, SourceFormat::Tsv, SourceFormat::Json, SourceFormat::Xlsx, SourceFormat::Sql];

    pub fn label(self) -> &'static str {
        match self {
            SourceFormat::Csv => "CSV",
            SourceFormat::Tsv => "TSV",
            SourceFormat::Json => "JSON / JSON Lines",
            SourceFormat::Xlsx => "Excel / OpenDocument",
            SourceFormat::Sql => "SQL script",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            SourceFormat::Csv => "csv",
            SourceFormat::Tsv => "tsv",
            SourceFormat::Json => "json",
            SourceFormat::Xlsx => "xlsx",
            SourceFormat::Sql => "sql",
        }
    }

    /// Guess from the file extension.
    pub fn detect(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "csv" | "txt" => SourceFormat::Csv,
            "tsv" | "tab" => SourceFormat::Tsv,
            "json" | "jsonl" | "ndjson" => SourceFormat::Json,
            "xlsx" | "xlsm" | "xls" | "xlsb" | "ods" => SourceFormat::Xlsx,
            "sql" => SourceFormat::Sql,
            _ => return None,
        })
    }

    /// File extensions for the open dialog.
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    pub const EXTENSIONS: [&'static str; 12] =
        ["csv", "txt", "tsv", "tab", "json", "jsonl", "ndjson", "xlsx", "xlsm", "xls", "ods", "sql"];
}

/// Parsed rows. Every row has exactly `columns.len()` values; None is NULL.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sheet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
}

impl Sheet {
    /// From raw records: optional header row, unique non-empty names, ragged rows evened out.
    fn from_records(mut records: Vec<Vec<String>>, header: bool, empty_is_null: bool) -> Self {
        let head = if header && !records.is_empty() { Some(records.remove(0)) } else { None };
        let width = records.iter().map(Vec::len).chain(head.as_ref().map(Vec::len)).max().unwrap_or(0);
        let columns = unique_names((0..width).map(|i| head.as_ref().and_then(|h| h.get(i)).cloned().unwrap_or_default()));
        let rows = records
            .into_iter()
            // A blank line in a file is not a row of NULLs.
            .filter(|r| !(r.len() == 1 && r[0].is_empty()))
            .map(|mut r| {
                r.resize(width, String::new());
                r.into_iter().map(|v| if empty_is_null && v.is_empty() { None } else { Some(v) }).collect()
            })
            .collect();
        Sheet { columns, rows }
    }
}

/// Column names: blanks become `column_N`, repeats get `_2`, `_3`…
fn unique_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, name) in names.enumerate() {
        let base = match name.trim() {
            "" => format!("column_{}", i + 1),
            n => n.to_string(),
        };
        let mut candidate = base.clone();
        let mut n = 2;
        while out.iter().any(|o| o.eq_ignore_ascii_case(&candidate)) {
            candidate = format!("{base}_{n}");
            n += 1;
        }
        out.push(candidate);
    }
    out
}

/// The most likely delimiter of a CSV-like text, from its first lines.
pub fn detect_delimiter(text: &str) -> char {
    let sample: Vec<&str> = text.lines().take(10).collect();
    [',', ';', '\t', '|']
        .into_iter()
        .max_by_key(|d| {
            let counts: Vec<usize> = sample.iter().map(|l| l.matches(*d).count()).collect();
            // Prefer a delimiter that appears the same number of times on every line.
            let first = counts.first().copied().unwrap_or(0);
            let consistent = counts.iter().all(|&c| c == first);
            (first > 0, consistent, first)
        })
        .unwrap_or(',')
}

/// RFC 4180 records: quoted fields may hold the delimiter, doubled quotes and line breaks.
pub fn parse_delimited(text: &str, delimiter: char, header: bool, empty_is_null: bool) -> Sheet {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, c) => field.push(c),
            (false, '"') if field.is_empty() => quoted = true,
            (false, c) if c == delimiter => record.push(std::mem::take(&mut field)),
            (false, '\r') if chars.peek() == Some(&'\n') => {}
            (false, '\n' | '\r') => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            (false, c) => field.push(c),
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    Sheet::from_records(records, header, empty_is_null)
}

/// An array of objects (as exported) or JSON Lines. Columns are every key, in order
/// of first appearance; nested values are kept as JSON text.
pub fn parse_json(text: &str) -> Result<Sheet, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let items: Vec<serde_json::Value> = if text.starts_with('[') {
        serde_json::from_str(text).map_err(|e| format!("Not valid JSON: {e}"))?
    } else {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .enumerate()
            .map(|(i, l)| serde_json::from_str(l).map_err(|e| format!("Line {}: {e}", i + 1)))
            .collect::<Result<_, _>>()?
    };
    let mut columns: Vec<String> = Vec::new();
    for item in &items {
        let serde_json::Value::Object(map) = item else {
            return Err("Expected objects, one per row (like {\"id\": 1, \"name\": \"a\"})".into());
        };
        for key in map.keys() {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    let rows = items
        .iter()
        .map(|item| {
            columns
                .iter()
                .map(|c| match item.get(c) {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(s)) => Some(s.clone()),
                    Some(other) => Some(other.to_string()),
                })
                .collect()
        })
        .collect();
    Ok(Sheet { columns, rows })
}

/// Sheet names of a workbook.
pub fn workbook_sheets(path: &Path) -> Result<Vec<String>, String> {
    use calamine::Reader;
    let book = calamine::open_workbook_auto(path).map_err(|e| e.to_string())?;
    Ok(book.sheet_names())
}

/// One sheet of a workbook. Whole numbers lose their `.0`; dates become ISO text.
pub fn read_workbook(path: &Path, sheet: &str, header: bool) -> Result<Sheet, String> {
    use calamine::{Data, Reader};
    let mut book = calamine::open_workbook_auto(path).map_err(|e| e.to_string())?;
    let range = book.worksheet_range(sheet).map_err(|e| e.to_string())?;
    let records = range
        .rows()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Data::Empty => String::new(),
                    Data::Float(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", *f as i64),
                    Data::DateTime(d) if d.is_datetime() => excel_date(d.as_f64()),
                    other => other.to_string(),
                })
                .collect()
        })
        .collect();
    Ok(Sheet::from_records(records, header, true))
}

/// An Excel date serial (days since 1899-12-30) as `YYYY-MM-DD[ HH:MM:SS]`.
fn excel_date(serial: f64) -> String {
    let days = serial.floor() as i64;
    let date = crate::export::date_from_days(days - 25_569);
    let seconds = ((serial - serial.floor()) * 86_400.0).round() as i64;
    if seconds == 0 {
        date
    } else {
        format!("{date} {:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    }
}

/// A column type for a new table that fits every value of the column.
pub fn infer_type<'a>(engine: Engine, values: impl Iterator<Item = Option<&'a str>> + Clone) -> String {
    let present = || values.clone().flatten();
    let all = |f: fn(&str) -> bool| present().next().is_some() && present().all(f);
    let is_int = |v: &str| {
        let digits = v.strip_prefix('-').unwrap_or(v);
        // "007" keeps its zeros only as text.
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) && (digits == "0" || !digits.starts_with('0'))
            && v.parse::<i64>().is_ok()
    };
    let is_float = |v: &str| {
        v.parse::<f64>().is_ok_and(f64::is_finite)
            && v.chars().all(|c| c.is_ascii_digit() || "+-.eE".contains(c))
            && !v.trim_start_matches('-').starts_with("00")
    };
    let is_bool = |v: &str| v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false");
    let is_json = |v: &str| {
        let t = v.trim();
        (t.starts_with('{') || t.starts_with('[')) && serde_json::from_str::<serde_json::Value>(t).is_ok()
    };
    let kind = if all(is_int) {
        "int"
    } else if all(is_float) {
        "float"
    } else if all(is_bool) {
        "bool"
    } else if all(is_json) {
        "json"
    } else {
        "text"
    };
    match (engine, kind) {
        (Engine::Postgres, "int") => "bigint",
        (Engine::Postgres, "float") => "double precision",
        (Engine::Postgres, "bool") => "boolean",
        (Engine::Postgres, "json") => "jsonb",
        (Engine::Postgres, _) => "text",
        (Engine::MySql, "int") => "BIGINT",
        (Engine::MySql, "float") => "DOUBLE",
        (Engine::MySql, "json") => "JSON",
        // MySQL booleans are numbers; 'true' would be rejected, so keep text.
        (Engine::MySql, _) => "TEXT",
        (Engine::Sqlite, "int") => "INTEGER",
        (Engine::Sqlite, "float") => "REAL",
        (Engine::Sqlite | Engine::Redis | Engine::Mongo, _) => "TEXT",
    }
    .to_string()
}

/// A table name from a file name: lowercase letters, digits and underscores.
pub fn table_name_from(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("imported");
    let mut name: String =
        stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    name = name.trim_matches('_').to_string();
    while name.contains("__") {
        name = name.replace("__", "_");
    }
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
        name = format!("t_{name}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_csv_quirks() {
        let text = "\u{feff}id,name,,note\r\n1,\"a, b\",x,\"say \"\"hi\"\"\nsecond line\"\r\n2,,y\n\n3,c,z,last";
        let s = parse_delimited(text, ',', true, true);
        assert_eq!(s.columns, ["id", "name", "column_3", "note"]);
        assert_eq!(s.rows.len(), 3);
        assert_eq!(s.rows[0], [Some("1".into()), Some("a, b".into()), Some("x".into()), Some("say \"hi\"\nsecond line".into())]);
        // Short rows are padded; empty fields are NULL.
        assert_eq!(s.rows[1], [Some("2".into()), None, Some("y".into()), None]);
        assert_eq!(parse_delimited("a;b\n1;2", ';', false, false).columns, ["column_1", "column_2"]);
        assert_eq!(detect_delimiter("a;b;c\n1;2;3\n"), ';');
        assert_eq!(detect_delimiter("a\tb, c\n1\t2, 3\n"), '\t');
        assert_eq!(unique_names(["id", "ID", "x", ""].map(String::from).into_iter()), ["id", "ID_2", "x", "column_4"]);
    }

    #[test]
    fn parses_json_arrays_and_lines() {
        let s = parse_json(r#"[{"id": 1, "tags": ["a"]}, {"id": 2, "name": "b", "ok": true, "gone": null}]"#).unwrap();
        assert_eq!(s.columns, ["id", "tags", "name", "ok", "gone"]);
        assert_eq!(s.rows[0], [Some("1".into()), Some("[\"a\"]".into()), None, None, None]);
        assert_eq!(s.rows[1][3].as_deref(), Some("true"));
        let lines = parse_json("{\"a\": 1}\n\n{\"a\": 2}\n").unwrap();
        assert_eq!(lines.rows.len(), 2);
        assert!(parse_json("[1, 2]").is_err());
    }

    /// CSV into a new SQLite table, then appended, then a failing import that leaves nothing.
    #[tokio::test]
    async fn imports_into_new_and_existing_tables() {
        use crate::db::{connect, Column, ConnConfig, ImportPlan, TableRef};
        let path = std::env::temp_dir().join(format!("nidoran-import-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = ConnConfig { engine: Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, ..) = connect(&c).await.unwrap();
        let sheet = parse_delimited("id,name\n1,a\n2,\n3,c", ',', true, true);
        let col = |name: &str, i: usize| Column {
            name: name.into(),
            data_type: infer_type(Engine::Sqlite, sheet.rows.iter().map(|r| r[i].as_deref())),
        };
        let table = TableRef { database: "main".into(), schema: None, name: "people".into(), display: "people".into() };
        let mut plan = ImportPlan { table, columns: vec![col("id", 0), col("name", 1)], create: true };
        assert_eq!(plan.columns[0].data_type, "INTEGER");
        let mut seen = Vec::new();
        let n = pool.import_rows(&plan, &sheet.rows, &mut |d| seen.push(d)).await.unwrap();
        assert_eq!((n, seen.last().copied()), (3, Some(3)));

        plan.create = false;
        pool.import_rows(&plan, &sheet.rows[..1], &mut |_| {}).await.unwrap();
        let out = pool.run("main", "select count(*), count(name), typeof(id) from people").await.unwrap();
        assert_eq!(out.rows[0], [Some("4".into()), Some("3".into()), Some("integer".into())]);

        // A new table whose rows fail: the CREATE rolls back with them.
        let bad = ImportPlan {
            table: TableRef { name: "broken".into(), display: "broken".into(), ..plan.table.clone() },
            columns: vec![Column { name: "id".into(), data_type: "INTEGER NOT NULL".into() }],
            create: true,
        };
        assert!(pool.import_rows(&bad, &[vec![Some("1".into())], vec![None]], &mut |_| {}).await.is_err());
        let out = pool.run("main", "select count(*) from sqlite_master where name = 'broken'").await.unwrap();
        assert_eq!(out.rows[0][0].as_deref(), Some("0"));
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn infers_types() {
        let t = |vals: &[Option<&str>]| infer_type(Engine::Postgres, vals.iter().copied());
        assert_eq!(t(&[Some("1"), None, Some("-20")]), "bigint");
        assert_eq!(t(&[Some("1.5"), Some("2"), Some("1e3")]), "double precision");
        assert_eq!(t(&[Some("007"), Some("8")]), "text", "leading zeros stay text");
        assert_eq!(t(&[Some("TRUE"), Some("false")]), "boolean");
        assert_eq!(t(&[Some("{\"a\":1}")]), "jsonb");
        assert_eq!(t(&[None, None]), "text");
        assert_eq!(infer_type(Engine::MySql, [Some("true")].into_iter()), "TEXT");
        assert_eq!(table_name_from(Path::new("/x/My Data-2024 (1).csv")), "my_data_2024_1");
        assert_eq!(table_name_from(Path::new("2024.csv")), "t_2024");
        assert_eq!(excel_date(45_000.0), "2023-03-15");
        assert_eq!(excel_date(45_000.5), "2023-03-15 12:00:00");
    }
}
