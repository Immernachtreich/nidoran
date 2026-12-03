//! Full cell values: grids show at most 500 characters (binary as a 32-byte preview), so
//! this fetches one cell whole, by the row's primary key, and shows it as text (JSON
//! pretty-printed on request), as an image when it is one, or as a hex dump; it can be
//! copied or saved to a file.

use base64::Engine as _;
use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdCopy, LdDownload, LdLoaderCircle, LdWandSparkles, LdX},
    Icon,
};

use crate::{
    db::{is_binary, Column, Filter, FilterOp, Pool, RowSink, TableRef},
    json::{looks_like_json, pretty},
};

/// Bytes shown in the hex dump at most.
const HEX_LIMIT: usize = 16 * 1024;

/// One cell being viewed.
#[derive(Clone, PartialEq, Debug)]
pub struct CellView {
    /// e.g. `payload · row 12`
    pub title: String,
    pub column: Column,
    /// None while loading; then the value (None: NULL) or why it couldn't be read.
    pub value: Option<Result<Option<String>, String>>,
}

struct One(Option<Option<String>>);

impl RowSink for One {
    fn columns(&mut self, _: &[Column]) -> Result<(), String> {
        Ok(())
    }
    fn row(&mut self, mut values: Vec<Option<String>>) -> Result<(), String> {
        if self.0.is_some() {
            return Err("The key matches more than one row".into());
        }
        self.0 = Some(values.pop().flatten());
        Ok(())
    }
}

/// The whole value of `column` in the row of `table` whose primary key columns `key` have
/// `values`, as `Pool::export_rows` reads it (binary as 0x… or \x… hex).
pub async fn fetch(pool: &Pool, table: &TableRef, column: &str, key: &[String], values: &[Option<String>]) -> Result<Option<String>, String> {
    let filters: Vec<Filter> = key
        .iter()
        .zip(values)
        .map(|(k, v)| match v {
            Some(v) => Filter { column: k.clone(), op: FilterOp::Eq, values: vec![v.clone()] },
            None => Filter { column: k.clone(), op: FilterOp::IsNull, values: Vec::new() },
        })
        .collect();
    let mut sink = One(None);
    pool.export_rows(table, &filters, None, Some(&[column.to_string()]), &mut sink).await?;
    sink.0.ok_or_else(|| "The row isn't there any more".into())
}

/// Bytes of a hex value (`0x…` or Postgres `\x…`), if `text` is one.
fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("\\x"))?;
    if hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect()
}

/// The image type of `bytes` from its magic number.
fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (n, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let text: String = chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect();
        out.push_str(&format!("{:08x}  {:<47}  {text}\n", n * 16, hex.join(" ")));
    }
    out
}

fn size_label(n: usize) -> String {
    match n {
        n if n < 1024 => format!("{n} bytes"),
        n if n < 1024 * 1024 => format!("{:.1} KB", n as f64 / 1024.0),
        n => format!("{:.1} MB", n as f64 / 1024.0 / 1024.0),
    }
}

#[cfg(feature = "desktop")]
async fn save_path(name: &str) -> Option<std::path::PathBuf> {
    rfd::AsyncFileDialog::new().set_title("Save value").set_file_name(name).save_file().await.map(|f| f.path().to_path_buf())
}

#[cfg(not(feature = "desktop"))]
async fn save_path(name: &str) -> Option<std::path::PathBuf> {
    let dir = std::env::temp_dir().join("nidoran-exports");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join(name))
}

#[component]
pub fn CellViewer(view: CellView, on_close: EventHandler<()>) -> Element {
    let mut formatted = use_signal(|| false);
    let mut note = use_signal(|| None::<Result<String, String>>);
    let value = view.value.clone();
    let binary_col = is_binary(&view.column.data_type);
    // Bytes, when the value is binary.
    let bytes: Option<Vec<u8>> = match &value {
        Some(Ok(Some(text))) => hex_bytes(text).filter(|_| binary_col || text.starts_with("\\x")),
        _ => None,
    };
    let text: Option<String> = match (&value, &bytes) {
        (Some(Ok(Some(t))), None) => Some(t.clone()),
        _ => None,
    };
    let image = bytes.as_ref().and_then(|b| {
        image_type(b).map(|ty| format!("data:{ty};base64,{}", base64::engine::general_purpose::STANDARD.encode(b)))
    });
    let is_json = text.as_deref().is_some_and(looks_like_json);
    let shown_text = match (&text, formatted()) {
        (Some(t), true) => pretty(t).unwrap_or_else(|_| t.clone()),
        (Some(t), false) => t.clone(),
        _ => String::new(),
    };
    let size = match (&text, &bytes) {
        (Some(t), _) => format!("{} characters", t.chars().count()),
        (_, Some(b)) => size_label(b.len()),
        _ => String::new(),
    };
    let dump = bytes.as_ref().filter(|_| image.is_none()).map(|b| hex_dump(&b[..b.len().min(HEX_LIMIT)]));
    let truncated_dump = bytes.as_ref().is_some_and(|b| b.len() > HEX_LIMIT);

    let copy_text = shown_text.clone();
    let save_bytes: Option<Vec<u8>> = bytes.clone().or_else(|| text.clone().map(String::into_bytes));
    let file_name = format!(
        "{}.{}",
        view.column.name,
        match (&bytes, image.as_deref()) {
            (Some(_), Some(i)) if i.contains("png") => "png",
            (Some(_), Some(i)) if i.contains("jpeg") => "jpg",
            (Some(_), Some(i)) if i.contains("gif") => "gif",
            (Some(_), Some(_)) => "webp",
            (Some(_), None) => "bin",
            _ if is_json => "json",
            _ => "txt",
        }
    );

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| on_close.call(()) }
        div {
            class: "modal cell-viewer",
            role: "dialog",
            aria_label: "Cell value",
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
                span { class: "modal-title", "{view.title}" }
                span { class: "muted num", "{view.column.data_type} · {size}" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close (Esc)",
                    onclick: move |_| on_close.call(()),
                    Icon { icon: LdX }
                }
            }
            match value {
                None => rsx! {
                    div { class: "table-note",
                        Icon { icon: LdLoaderCircle, class: "spin" }
                        "Loading the full value…"
                    }
                },
                Some(Err(e)) => rsx! {
                    div { class: "alert err",
                        Icon { icon: LdCircleAlert }
                        span { "{e}" }
                    }
                },
                Some(Ok(None)) => rsx! {
                    p { class: "null", "NULL" }
                },
                Some(Ok(Some(_))) => rsx! {
                    if let Some(src) = image {
                        div { class: "cell-image",
                            img { src: "{src}", alt: "{view.column.name}" }
                        }
                    } else if let Some(d) = dump {
                        pre { class: "cell-text cell-hex", "{d}" }
                        if truncated_dump {
                            p { class: "hint", "First {HEX_LIMIT} bytes shown; save to file for all of it." }
                        }
                    } else {
                        pre { class: "cell-text", "{shown_text}" }
                    }
                },
            }
            if let Some(n) = note() {
                match n {
                    Ok(m) => rsx! {
                        div { class: "alert ok", "{m}" }
                    },
                    Err(e) => rsx! {
                        div { class: "alert err", "{e}" }
                    },
                }
            }
            div { class: "actions",
                if is_json {
                    button {
                        class: if formatted() { "btn on" } else { "btn" },
                        onclick: move |_| formatted.toggle(),
                        Icon { icon: LdWandSparkles }
                        "Format JSON"
                    }
                }
                if text.is_some() {
                    button {
                        class: "btn",
                        onclick: move |_| {
                            let arg = serde_json::to_string(&copy_text).unwrap_or_default();
                            let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                            note.set(Some(Ok("Copied to the clipboard.".into())));
                        },
                        Icon { icon: LdCopy }
                        "Copy"
                    }
                }
                if let Some(data) = save_bytes {
                    button {
                        class: "btn",
                        onclick: move |_| {
                            let (data, name) = (data.clone(), file_name.clone());
                            spawn(async move {
                                let Some(path) = save_path(&name).await else { return };
                                note.set(
                                    Some(
                                        match std::fs::write(&path, &data) {
                                            Ok(()) => Ok(format!("Saved to {}", path.display())),
                                            Err(e) => Err(e.to_string()),
                                        },
                                    ),
                                );
                            });
                        },
                        Icon { icon: LdDownload }
                        "Save to file"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_hex_and_spots_images() {
        assert_eq!(hex_bytes("0x00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(hex_bytes("\\x41"), Some(vec![0x41]));
        assert_eq!(hex_bytes("0x0"), None);
        assert_eq!(hex_bytes("hello"), None);
        assert_eq!(image_type(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(image_type(b"text"), None);
        assert!(hex_dump(b"AB\x00").starts_with("00000000  41 42 00"));
        assert!(hex_dump(b"AB\x00").trim_end().ends_with("AB."));
    }

    #[tokio::test]
    async fn fetches_a_whole_cell_by_key() {
        let path = std::env::temp_dir().join(format!("nidoran-cell-{}.db", std::process::id()));
        std::fs::File::create(&path).unwrap();
        let c = crate::db::ConnConfig { engine: crate::db::Engine::Sqlite, database: path.display().to_string(), ..Default::default() };
        let (pool, _, _) = crate::db::connect(&c).await.unwrap();
        let long = "y".repeat(2000);
        pool.run("main", &format!("CREATE TABLE t (id INTEGER PRIMARY KEY, body TEXT, raw BLOB); INSERT INTO t VALUES (1, '{long}', x'89504e47'), (2, NULL, NULL)"))
            .await
            .unwrap();
        let t = TableRef { database: "main".into(), schema: None, name: "t".into(), display: "t".into() };
        let key = ["id".to_string()];
        assert_eq!(fetch(&pool, &t, "body", &key, &[Some("1".into())]).await.unwrap(), Some(long));
        assert_eq!(fetch(&pool, &t, "raw", &key, &[Some("1".into())]).await.unwrap().as_deref(), Some("0x89504E47"));
        assert_eq!(fetch(&pool, &t, "body", &key, &[Some("2".into())]).await.unwrap(), None);
        assert!(fetch(&pool, &t, "body", &key, &[Some("3".into())]).await.is_err());
        pool.close().await;
        let _ = std::fs::remove_file(&path);
    }
}
