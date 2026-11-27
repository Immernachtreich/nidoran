//! JSON values in grid cells: a highlighted, pretty-printed viewer shown in a modal
//! (click the cell) or in its own tab (the cell's open button).

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdBraces, LdCopy, LdSquareArrowOutUpRight, LdTriangleAlert, LdX},
    Icon,
};

use crate::app::AppState;

/// A JSON value being viewed, and where it came from (for the tab's title and colour).
#[derive(Clone, PartialEq, Debug)]
pub struct JsonDoc {
    pub conn: u64,
    pub database: String,
    /// e.g. `payload · row 12`
    pub title: String,
    pub text: String,
}

/// Cheap check used for every cell: an object or array. Parsing happens only on open.
pub fn looks_like_json(value: &str) -> bool {
    let v = value.trim();
    (v.starts_with('{') && v.ends_with('}')) || (v.starts_with('[') && v.ends_with(']'))
}

/// Pretty-print `text`, keeping key order. Err if it isn't valid JSON.
pub fn pretty(text: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// Split pretty JSON into (css class, text) runs for highlighting.
fn highlight(json: &str) -> Vec<(&'static str, &str)> {
    let bytes = json.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let class = match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                // A string followed by `:` is an object key.
                let rest = json[i..].trim_start_matches([' ', '\t']);
                if rest.starts_with(':') { "js-key" } else { "js-str" }
            }
            b'-' | b'0'..=b'9' => {
                while i < bytes.len() && matches!(bytes[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    i += 1;
                }
                "js-num"
            }
            b't' | b'f' | b'n' => {
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                if &json[start..i] == "null" { "js-null" } else { "js-bool" }
            }
            _ => {
                // Punctuation and whitespace, up to the next value.
                while i < bytes.len() && !matches!(bytes[i], b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n') {
                    i += 1;
                }
                "js-punct"
            }
        };
        out.push((class, &json[start..i]));
    }
    out
}

/// Highlighted JSON, or the raw text with a note when it doesn't parse
/// (often because the grid cut a long value off).
#[component]
pub fn JsonCode(text: String) -> Element {
    match pretty(&text) {
        Ok(json) => rsx! {
            pre { class: "json-code",
                for (class, part) in highlight(&json) {
                    span { class, "{part}" }
                }
            }
        },
        Err(e) => rsx! {
            div { class: "alert err json-note",
                Icon { icon: LdTriangleAlert }
                span { "Not valid JSON, shown as is ({e}). Long values may be cut off in the grid." }
            }
            pre { class: "json-code", "{text}" }
        },
    }
}

/// A grid cell holding JSON. Click: view in a modal. Its button: open in a new tab.
/// With `on_edit`, double-click or Enter edits the value instead.
#[component]
pub fn JsonCell(doc: JsonDoc, #[props(default)] class: String, on_edit: Option<EventHandler<()>>) -> Element {
    let state = use_context::<AppState>();
    let mut modal = state.json_modal;
    let tab_doc = doc.clone();
    // Counts double-clicks, so the click that starts one doesn't also open the modal.
    let mut double = use_signal(|| 0u32);

    rsx! {
        td {
            class: "json-cell {class}",
            title: if on_edit.is_some() { "Click to view, double-click to edit" } else { "Click to view" },
            tabindex: if on_edit.is_some() { "0" } else { "-1" },
            onclick: move |_| {
                let doc = doc.clone();
                let before = *double.peek();
                let wait = on_edit.is_some();
                spawn(async move {
                    if wait {
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        if *double.peek() != before {
                            return;
                        }
                    }
                    // Dragging to select text also ends in a click; don't open over a selection.
                    let selected = document::eval("return window.getSelection().toString().length")
                        .join::<usize>()
                        .await
                        .unwrap_or(0);
                    if selected == 0 {
                        modal.set(Some(doc));
                    }
                });
            },
            ondoubleclick: move |_| {
                if let Some(edit) = on_edit {
                    double += 1;
                    edit.call(());
                }
            },
            onkeydown: move |e: KeyboardEvent| {
                if let (Some(edit), Key::Enter) = (on_edit, e.key()) {
                    edit.call(());
                }
            },
            span { class: "json-preview", "{doc.text}" }
            button {
                class: "icon-btn json-open",
                title: "Open in new tab",
                onclick: move |e| {
                    e.stop_propagation();
                    state.open_json(tab_doc.clone());
                },
                Icon { icon: LdSquareArrowOutUpRight }
            }
        }
    }
}

/// The JSON modal, rendered once at the app root.
#[component]
pub fn JsonModal() -> Element {
    let state = use_context::<AppState>();
    let mut modal = state.json_modal;
    let Some(doc) = modal() else { return rsx! {} };
    let copy_text = pretty(&doc.text).unwrap_or_else(|_| doc.text.clone());
    let tab_doc = doc.clone();

    rsx! {
        div {
            class: "json-backdrop",
            onclick: move |_| modal.set(None),
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Escape {
                    modal.set(None);
                }
            },
            div {
                class: "json-dialog",
                role: "dialog",
                aria_modal: "true",
                tabindex: -1,
                onclick: move |e| e.stop_propagation(),
                onmounted: move |e| async move {
                    let _ = e.set_focus(true).await;
                },
                div { class: "json-dialog-head",
                    span { class: "object-icon k-view",
                        Icon { icon: LdBraces }
                    }
                    h3 { "{doc.title}" }
                    span { class: "spacer" }
                    CopyButton { text: copy_text }
                    button {
                        class: "btn",
                        onclick: move |_| {
                            modal.set(None);
                            state.open_json(tab_doc.clone());
                        },
                        Icon { icon: LdSquareArrowOutUpRight }
                        "Open in tab"
                    }
                    button {
                        class: "icon-btn",
                        title: "Close (Esc)",
                        onclick: move |_| modal.set(None),
                        Icon { icon: LdX }
                    }
                }
                div { class: "json-dialog-body",
                    JsonCode { text: doc.text.clone() }
                }
            }
        }
    }
}

/// A JSON value open in its own tab.
#[component]
pub fn JsonTab(doc: JsonDoc, visible: bool) -> Element {
    let conn_name = use_context::<AppState>()
        .sessions
        .read()
        .get(&doc.conn)
        .map(|s| s.config.display_name())
        .unwrap_or_default();
    let copy_text = pretty(&doc.text).unwrap_or_else(|_| doc.text.clone());

    rsx! {
        div { class: "table-view json-tab", hidden: !visible,
            div { class: "table-head",
                span { class: "object-icon k-view",
                    Icon { icon: LdBraces }
                }
                div { class: "table-title",
                    h2 { "{doc.title}" }
                    span { class: "muted", "{conn_name} / {doc.database}" }
                }
                span { class: "spacer" }
                CopyButton { text: copy_text }
            }
            div { class: "json-scroll",
                JsonCode { text: doc.text.clone() }
            }
        }
    }
}

#[component]
fn CopyButton(text: String) -> Element {
    let mut copied = use_signal(|| false);
    rsx! {
        button {
            class: "btn",
            onclick: move |_| {
                let arg = serde_json::to_string(&text).unwrap_or_default();
                let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                copied.set(true);
                spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    copied.set(false);
                });
            },
            Icon { icon: LdCopy }
            if copied() {
                "Copied"
            } else {
                "Copy"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_pretty_prints_in_order() {
        assert!(looks_like_json(r#" {"a": 1} "#));
        assert!(looks_like_json("[1, 2]"));
        assert!(!looks_like_json("plain"));
        assert!(!looks_like_json(r#"{"cut": "off"#));
        assert_eq!(pretty(r#"{"z":1,"a":[true,null]}"#).unwrap(), "{\n  \"z\": 1,\n  \"a\": [\n    true,\n    null\n  ]\n}");
        assert!(pretty("{oops").is_err());
    }

    #[test]
    fn highlights_keys_values_and_escapes() {
        let json = pretty(r#"{"k\"ey":"v","n":-1.5e3,"b":false,"x":null}"#).unwrap();
        let classes: Vec<(&str, &str)> = highlight(&json).into_iter().filter(|(c, _)| *c != "js-punct").collect();
        assert_eq!(
            classes,
            [
                ("js-key", r#""k\"ey""#),
                ("js-str", r#""v""#),
                ("js-key", r#""n""#),
                ("js-num", "-1500.0"),
                ("js-key", r#""b""#),
                ("js-bool", "false"),
                ("js-key", r#""x""#),
                ("js-null", "null"),
            ]
        );
        // Runs cover the text exactly.
        assert_eq!(highlight(&json).into_iter().map(|(_, t)| t).collect::<String>(), json);
    }
}
