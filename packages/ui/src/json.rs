//! JSON values in grid cells: a highlighted, pretty-printed viewer shown in a modal
//! (click the cell) or in its own tab (the cell's open button).

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdBraces, LdCheck, LdCopy, LdPencil, LdSquareArrowOutUpRight, LdTriangleAlert, LdWandSparkles, LdX},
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
    /// Set where the value can be edited: called with the new JSON (compact) on Apply.
    pub on_save: Option<EventHandler<String>>,
    /// Why saving this text failed: the modal reopens on it, in edit mode, to fix and retry.
    pub error: Option<String>,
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

/// `text` as compact JSON, keeping key order. Err (why) if it isn't valid JSON.
pub fn compact(text: &str) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    serde_json::to_string(&value).map_err(|e| e.to_string())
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

/// Highlighted pretty JSON as HTML: one string for the webview to parse, instead of a
/// vdom node per token (tens of thousands for a large value).
fn highlight_html(json: &str) -> String {
    let mut out = String::with_capacity(json.len() * 2);
    for (class, part) in highlight(json) {
        out.push_str("<span class=\"");
        out.push_str(class);
        out.push_str("\">");
        for c in part.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                c => out.push(c),
            }
        }
        out.push_str("</span>");
    }
    out
}

/// Characters of a JSON value shown in a grid cell; the cell is one ellipsised line anyway.
const PREVIEW_CHARS: usize = 300;

/// Highlighted JSON, or the raw text with a note when it doesn't parse
/// (often because the grid cut a long value off).
#[component]
pub fn JsonCode(text: ReadSignal<String>) -> Element {
    let html = use_memo(move || pretty(&text.read()).map(|json| highlight_html(&json)));
    let html = html.read().clone();
    match html {
        Ok(html) => rsx! {
            pre { class: "json-code", dangerous_inner_html: "{html}" }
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
    let preview: String = doc.text.chars().take(PREVIEW_CHARS).collect();

    rsx! {
        td {
            class: "json-cell {class}",
            // The cell shows (and copies) only a preview.
            "data-cut": doc.text.chars().nth(PREVIEW_CHARS).is_some(),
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
                    let selected = document::eval(
                            "return window.getSelection().toString().length",
                        )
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
            span { class: "json-preview", "{preview}" }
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
    // Some(text) while editing.
    let mut draft = use_signal(|| None::<String>);
    // Parsed once per value, not on every render (each keystroke while editing re-renders).
    let formatted = use_memo(move || modal.read().as_ref().map(|d| pretty(&d.text).ok()));
    // Reopened after a failed save: straight back to editing the text that failed.
    use_effect(move || {
        let failed = modal.read().as_ref().filter(|d| d.error.is_some()).map(|d| d.text.clone());
        if let Some(text) = failed {
            draft.set(Some(text));
        }
    });
    let Some(doc) = modal() else { return rsx! {} };
    let formatted = formatted.read().clone().flatten();
    // Only valid JSON can be edited: an invalid value may have been cut off by the grid.
    let editable = doc.on_save.is_some() && formatted.is_some();
    let copy_text = formatted.unwrap_or_else(|| doc.text.clone());
    let tab_doc = doc.clone();
    let problem = draft.read().as_ref().and_then(|d| compact(d).err());
    let mut close = move || {
        draft.set(None);
        modal.set(None);
    };
    let apply = move || {
        let (Some(text), Some(save)) = (draft.peek().clone(), modal.peek().as_ref().and_then(|d| d.on_save)) else {
            return;
        };
        if let Ok(json) = compact(&text) {
            // Closed first: a save that fails reopens the modal (`JsonDoc.error`).
            let (mut draft, mut modal) = (draft, modal);
            draft.set(None);
            modal.set(None);
            save.call(json);
        }
    };

    rsx! {
        div {
            class: "json-backdrop",
            // While editing, a stray click outside must not throw the edit away.
            onclick: move |_| {
                if draft.peek().is_none() {
                    close();
                }
            },
            onkeydown: move |e: KeyboardEvent| {
                if e.key() == Key::Escape {
                    if draft.peek().is_some() {
                        draft.set(None);
                    } else {
                        close();
                    }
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
                    if draft.read().is_some() {
                        button {
                            class: "btn",
                            title: "Pretty-print the JSON being edited",
                            disabled: problem.is_some(),
                            onclick: move |_| {
                                let formatted = draft.peek().as_deref().and_then(|d| pretty(d).ok());
                                if let Some(f) = formatted {
                                    draft.set(Some(f));
                                }
                            },
                            Icon { icon: LdWandSparkles }
                            "Format"
                        }
                        button {
                            class: "btn",
                            title: "Discard the edit (Esc)",
                            onclick: move |_| draft.set(None),
                            "Cancel"
                        }
                        button {
                            class: "btn btn-primary",
                            title: "Use this value (Ctrl+Enter); save the table's changes to write it",
                            disabled: problem.is_some(),
                            onclick: move |_| apply(),
                            Icon { icon: LdCheck }
                            "Apply"
                        }
                    } else {
                        CopyButton { text: copy_text.clone() }
                        if editable {
                            button {
                                class: "btn",
                                onclick: move |_| draft.set(Some(copy_text.clone())),
                                Icon { icon: LdPencil }
                                "Edit"
                            }
                        }
                        button {
                            class: "btn",
                            onclick: move |_| {
                                close();
                                state.open_json(tab_doc.clone());
                            },
                            Icon { icon: LdSquareArrowOutUpRight }
                            "Open in tab"
                        }
                        button {
                            class: "icon-btn",
                            title: "Close (Esc)",
                            onclick: move |_| close(),
                            Icon { icon: LdX }
                        }
                    }
                }
                if let Some(text) = draft() {
                    if let Some(e) = &doc.error {
                        div { class: "alert err json-note",
                            Icon { icon: LdTriangleAlert }
                            span { "Not saved: {e}" }
                        }
                    }
                    if let Some(e) = &problem {
                        div { class: "alert err json-note",
                            Icon { icon: LdTriangleAlert }
                            span { "Not valid JSON: {e}" }
                        }
                    }
                    textarea {
                        class: "json-edit",
                        spellcheck: false,
                        autocomplete: "off",
                        autocapitalize: "off",
                        wrap: "off",
                        value: "{text}",
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        oninput: move |e| draft.set(Some(e.value())),
                        onkeydown: move |e: KeyboardEvent| {
                            let ctrl = e.modifiers().ctrl() || e.modifiers().meta();
                            if ctrl && e.key() == Key::Enter {
                                e.prevent_default();
                                apply();
                            }
                        },
                    }
                } else {
                    div { class: "json-dialog-body",
                        JsonCode { text: doc.text.clone() }
                    }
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
        assert_eq!(compact("{\n  \"z\": 1,\n  \"a\": [true]\n}").unwrap(), r#"{"z":1,"a":[true]}"#);
        assert!(compact("{\"a\": }").unwrap_err().contains("line 1"));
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
        assert_eq!(highlight_html(r#"{"a":"<b>&"}"#), r#"<span class="js-punct">{</span><span class="js-key">"a"</span><span class="js-punct">:</span><span class="js-str">"&lt;b&gt;&amp;"</span><span class="js-punct">}</span>"#);
    }
}
