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

/// A grid cell holding JSON. Double-click: view (and edit) in a modal. Its button: open in
/// a new tab. With `on_edit`, Enter edits the value in the grid.
#[component]
pub fn JsonCell(doc: JsonDoc, #[props(default)] class: String, on_edit: Option<EventHandler<()>>) -> Element {
    let state = use_context::<AppState>();
    let mut modal = state.json_modal;
    let tab_doc = doc.clone();
    let preview: String = doc.text.chars().take(PREVIEW_CHARS).collect();

    rsx! {
        td {
            class: "json-cell {class}",
            // The cell shows (and copies) only a preview.
            "data-cut": doc.text.chars().nth(PREVIEW_CHARS).is_some(),
            title: if on_edit.is_some() { "Double-click to view or edit, Enter to edit here" } else { "Double-click to view" },
            tabindex: if on_edit.is_some() { "0" } else { "-1" },
            // A single click only picks the cell, like any other.
            ondoubleclick: move |_| {
                // The double-click also selected a word of the preview.
                document::eval("window.getSelection().removeAllRanges()");
                modal.set(Some(doc.clone()));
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
    // Some(text) while editing; `seed` is what the editor opened with.
    let mut draft = use_signal(|| None::<String>);
    let mut seed = use_signal(String::new);
    // Parsed once per value, not on every render (each keystroke while editing re-renders).
    let formatted = use_memo(move || modal.read().as_ref().map(|d| pretty(&d.text).ok()));
    // Reopened after a failed save: straight back to editing the text that failed.
    use_effect(move || {
        let failed = modal.read().as_ref().filter(|d| d.error.is_some()).map(|d| d.text.clone());
        if let Some(text) = failed {
            seed.set(text.clone());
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
                            disabled: problem.is_some(),
                            title: "Pretty-print the JSON being edited (Ctrl+Shift+F)",
                            onclick: move |_| format_draft(draft),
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
                                onclick: move |_| {
                                    seed.set(copy_text.clone());
                                    draft.set(Some(copy_text.clone()));
                                },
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
                if draft.read().is_some() {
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
                    JsonEditor {
                        initial: seed(),
                        draft,
                        on_apply: move |_| apply(),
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

/// The id of the JSON modal's text box (only one modal is open at a time).
const EDITOR_ID: &str = "json-edit-input";

/// Replaces the whole text of the editor, as one undoable edit.
fn replace_all(text: &str) {
    let arg = serde_json::to_string(text).unwrap_or_default();
    let _ = document::eval(&format!("window.nidoranJsonReplace?.({EDITOR_ID:?}, {arg})"));
}

/// Pretty-prints the text being edited, if it parses (undoable, like any edit).
fn format_draft(draft: Signal<Option<String>>) {
    if let Some(f) = draft.peek().as_deref().and_then(|d| pretty(d).ok()) {
        replace_all(&f);
    }
}

/// Editing keys for the JSON text box. Every change goes through `execCommand('insertText')`,
/// so the browser's own undo and redo (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y) cover them.
/// - Tab / Shift+Tab (and Ctrl+] / Ctrl+[): indent or outdent by two spaces, every selected line.
/// - Enter keeps the line's indent, one more after `{` or `[`, and opens `{}`/`[]` onto three lines.
/// - `{`, `[` and `"` close themselves (or wrap a selection); typing the closer steps over it,
///   Backspace between an empty pair deletes both, and in leading spaces goes back two.
/// - Ctrl+D duplicates, Ctrl+Shift+K deletes, Alt+Up/Down moves the selected lines.
/// - Home goes to the first non-space character, then to the line start.
/// - Ctrl+Shift+F formats and Ctrl+Enter applies (sent to Rust as `format` / `apply`).
///
/// `__ID__` is replaced with the text box's id.
const JSON_EDITOR_JS: &str = r#"
window.nidoranJsonReplace ??= (id, text) => {
  const ta = document.getElementById(id);
  if (!ta) return;
  ta.focus();
  ta.setSelectionRange(0, ta.value.length);
  if (!document.execCommand('insertText', false, text)) {
    ta.setRangeText(text, 0, ta.value.length, 'end');
    ta.dispatchEvent(new Event('input', { bubbles: true }));
  }
  ta.setSelectionRange(0, 0);
  ta.closest('.json-editor')?.scrollTo(0, 0);
};
let ta;
while (!(ta = document.getElementById(__ID__))) await new Promise((r) => setTimeout(r, 20));
const IND = '  ';
// Replace [from, to) with text as one undoable edit, then place the selection.
const put = (from, to, text, selFrom, selTo) => {
  ta.setSelectionRange(from, to);
  const ok = text === '' ? from === to || document.execCommand('delete') : document.execCommand('insertText', false, text);
  if (!ok) {
    ta.setRangeText(text, from, to, 'end');
    ta.dispatchEvent(new Event('input', { bubbles: true }));
  }
  if (selFrom !== undefined) ta.setSelectionRange(selFrom, selTo ?? selFrom);
};
const lineStart = (v, i) => v.lastIndexOf('\n', i - 1) + 1;
const lineEnd = (v, i) => { const n = v.indexOf('\n', i); return n < 0 ? v.length : n; };
// The whole lines the selection touches; one that ends at a line start leaves that line out.
const block = () => {
  const v = ta.value, s = ta.selectionStart, e = ta.selectionEnd;
  const from = lineStart(v, s);
  const to = lineEnd(v, e > s && v[e - 1] === '\n' ? e - 1 : e);
  return { v, s, e, from, to, text: v.slice(from, to) };
};
const indent = (out) => {
  const { v, s, e, from, to, text } = block();
  if (!out && s === e) {
    const col = s - lineStart(v, s);
    put(s, e, ' '.repeat(IND.length - (col % IND.length)));
    return;
  }
  const lines = text.split('\n');
  const deltas = [];
  const next = lines.map((l) => {
    if (out) {
      const m = l.match(/^( {1,2}|\t)/);
      const d = m ? m[0].length : 0;
      deltas.push(-d);
      return l.slice(d);
    }
    if (!l.trim() && lines.length > 1) { deltas.push(0); return l; }
    deltas.push(IND.length);
    return IND + l;
  }).join('\n');
  if (next === text) return;
  const sum = deltas.reduce((a, b) => a + b, 0);
  const ns = Math.max(from, s + deltas[0]);
  put(from, to, next, ns, s === e ? ns : Math.max(ns, e + sum));
};
const enter = () => {
  const v = ta.value, s = ta.selectionStart, e = ta.selectionEnd;
  const head = v.slice(lineStart(v, s), s);
  const ind = head.match(/^[ \t]*/)[0];
  const last = head.trimEnd().slice(-1);
  const next = v.slice(e).match(/^[ \t]*(.?)/)[1];
  const opens = last === '{' || last === '[';
  if ((last === '{' && next === '}') || (last === '[' && next === ']')) {
    put(s, e, '\n' + ind + IND + '\n' + ind, s + 1 + ind.length + IND.length);
  } else {
    const text = '\n' + ind + (opens ? IND : '');
    put(s, e, text, s + text.length);
  }
};
const PAIRS = { '{': '}', '[': ']', '"': '"' };
const typed = (k) => {
  const v = ta.value, s = ta.selectionStart, e = ta.selectionEnd;
  if (s !== e && PAIRS[k]) {
    put(s, e, k + v.slice(s, e) + PAIRS[k], s + 1, e + 1);
    return true;
  }
  // Step over the closer that is already there.
  if ((k === '}' || k === ']' || k === '"') && v[s] === k && s === e) {
    ta.setSelectionRange(s + 1, s + 1);
    return true;
  }
  if (!PAIRS[k]) return false;
  const after = v[s] ?? '';
  if (after && !/[\s}\],:]/.test(after)) return false;
  if (k === '"' && /[\w"\\]/.test(v[s - 1] ?? '')) return false;
  put(s, s, k + PAIRS[k], s + 1);
  return true;
};
const backspace = () => {
  const v = ta.value, s = ta.selectionStart;
  if (s !== ta.selectionEnd || s === 0) return false;
  if (PAIRS[v[s - 1]] && PAIRS[v[s - 1]] === v[s]) {
    put(s - 1, s + 1, '', s - 1);
    return true;
  }
  const head = v.slice(lineStart(v, s), s);
  if (head.length && !head.trim()) {
    const n = ((head.length - 1) % IND.length) + 1;
    put(s - n, s, '', s - n);
    return true;
  }
  return false;
};
const duplicate = () => {
  const { s, e, to, text } = block();
  const shift = text.length + 1;
  put(to, to, '\n' + text, s + shift, e + shift);
};
const removeLines = () => {
  const { v, from, to } = block();
  if (to < v.length) put(from, to + 1, '', from);
  else if (from === 0) put(0, to, '', 0);
  else put(from - 1, to, '', lineStart(v, from - 1));
};
const move = (down) => {
  const { v, s, e, from, to, text } = block();
  if (!down && from > 0) {
    const prev = lineStart(v, from - 1);
    const line = v.slice(prev, from - 1);
    put(prev, to, text + '\n' + line, s - line.length - 1, e - line.length - 1);
  } else if (down && to < v.length) {
    const end = lineEnd(v, to + 1);
    const line = v.slice(to + 1, end);
    put(from, end, line + '\n' + text, s + line.length + 1, e + line.length + 1);
  }
};
const home = (extend) => {
  const v = ta.value, end = ta.selectionDirection === 'backward' ? ta.selectionStart : ta.selectionEnd;
  const ls = lineStart(v, end);
  const first = ls + v.slice(ls, lineEnd(v, ls)).match(/^[ \t]*/)[0].length;
  const to = end === first ? ls : first;
  if (!extend) { ta.setSelectionRange(to, to); return; }
  const anchor = ta.selectionDirection === 'backward' ? ta.selectionEnd : ta.selectionStart;
  if (to < anchor) ta.setSelectionRange(to, anchor, 'backward');
  else ta.setSelectionRange(anchor, to, 'forward');
};
ta.addEventListener('keydown', (e) => {
  if (e.isComposing) return;
  const mod = e.ctrlKey || e.metaKey;
  const key = e.key.toLowerCase();
  let done = true;
  if (e.key === 'Tab' && !mod && !e.altKey) indent(e.shiftKey);
  else if (mod && (e.key === ']' || e.key === '[')) indent(e.key === '[');
  else if (mod && e.key === 'Enter') dioxus.send('apply');
  else if (e.key === 'Enter' && !mod && !e.altKey && !e.shiftKey) enter();
  else if (mod && e.shiftKey && key === 'f') dioxus.send('format');
  else if (mod && !e.shiftKey && key === 'y') document.execCommand('redo');
  else if (mod && e.shiftKey && key === 'z') document.execCommand('redo');
  else if (mod && !e.shiftKey && key === 'z') document.execCommand('undo');
  else if (mod && !e.shiftKey && key === 'd') duplicate();
  else if (mod && e.shiftKey && key === 'k') removeLines();
  else if (e.altKey && !mod && (e.key === 'ArrowUp' || e.key === 'ArrowDown')) move(e.key === 'ArrowDown');
  else if (e.key === 'Home' && !mod && !e.altKey) home(e.shiftKey);
  else if (e.key === 'Backspace' && !mod && !e.altKey) done = backspace();
  else if (!mod && !e.altKey && e.key.length === 1) done = typed(e.key);
  else done = false;
  if (done) {
    e.preventDefault();
    e.stopPropagation();
  }
});
"#;

/// The JSON modal's editor: a transparent text box over the highlighted text, with line
/// numbers (as in the SQL editor). The browser owns the text; `draft` follows each input.
#[component]
fn JsonEditor(initial: String, draft: Signal<Option<String>>, on_apply: EventHandler<()>) -> Element {
    let mut draft = draft;
    use_future(move || async move {
        let mut bridge = document::eval(&JSON_EDITOR_JS.replace("__ID__", &format!("{EDITOR_ID:?}")));
        while let Ok(msg) = bridge.recv::<String>().await {
            match msg.as_str() {
                "format" => format_draft(draft),
                "apply" => on_apply.call(()),
                _ => {}
            }
        }
    });
    // Highlighted once per change of the text; one string, not a node per token.
    let html = use_memo(move || highlight_html(draft.read().as_deref().unwrap_or_default()));
    let numbers = use_memo(move || {
        let lines = draft.read().as_deref().map_or(1, |t| t.matches('\n').count() + 1);
        (1..=lines).map(|n| n.to_string()).collect::<Vec<_>>().join("\n")
    });
    rsx! {
        div { class: "json-editor",
            div { class: "json-stack",
                pre { class: "json-gutter", aria_hidden: "true", "{numbers}" }
                pre { class: "json-hl", aria_hidden: "true",
                    span { dangerous_inner_html: "{html}" }
                    // Keeps a trailing empty line as tall as the text box's.
                    "\n "
                }
                textarea {
                    id: EDITOR_ID,
                    class: "json-input",
                    spellcheck: false,
                    autocomplete: "off",
                    autocapitalize: "off",
                    wrap: "off",
                    // Set once; the browser owns the text (and its undo history) from here on.
                    initial_value: "{initial}",
                    onmounted: move |e| async move {
                        let _ = e.set_focus(true).await;
                    },
                    oninput: move |e| draft.set(Some(e.value())),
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
