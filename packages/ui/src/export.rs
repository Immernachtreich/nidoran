//! Exporting the whole config (connections, projects, pins, saved queries, history)
//! as a JSON file in the same format as the app's own config file.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCircleAlert, LdCircleCheck, LdClipboardCopy, LdTriangleAlert, LdX},
    Icon,
};
#[cfg(feature = "desktop")]
use dioxus_free_icons::icons::ld_icons::LdDownload;

use crate::{app::AppState, store};

/// Dialog with export options. `open` closes it.
#[component]
pub fn ExportDialog(open: Signal<bool>) -> Element {
    let state = use_context::<AppState>();
    let mut passwords = use_signal(|| false);
    let mut history = use_signal(|| true);
    // Outcome of the last export: Ok(message) or Err(error).
    let mut result = use_signal(|| None::<Result<String, String>>);
    let mut open = open;

    let data = state.data.read();
    let counts = [
        (data.connections.len(), "connection"),
        (data.projects.len(), "project"),
        (data.queries.len(), "saved query"),
        (data.pins.len(), "pinned table"),
        (if history() { data.history.len() } else { 0 }, "history entry"),
    ];
    let summary = counts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| match (*n, *what) {
            (1, w) => format!("1 {w}"),
            (n, "saved query") => format!("{n} saved queries"),
            (n, "history entry") => format!("{n} history entries"),
            (n, w) => format!("{n} {w}s"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    drop(data);

    let json = move || {
        let out = store::export(&state.data.peek(), passwords(), history());
        serde_json::to_string_pretty(&out).map_err(|e| e.to_string())
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| open.set(false) }
        div {
            class: "modal export-modal",
            role: "dialog",
            aria_label: "Export config",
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
                span { class: "modal-title", "Export config" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| open.set(false),
                    Icon { icon: LdX }
                }
            }
            p { class: "muted export-summary",
                if summary.is_empty() {
                    "Nothing saved yet."
                } else {
                    "{summary}"
                }
            }
            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: history(),
                    onchange: move |e| history.set(e.checked()),
                }
                "Include query history"
            }
            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: passwords(),
                    onchange: move |e| passwords.set(e.checked()),
                }
                "Include passwords"
            }
            if passwords() {
                div { class: "alert err",
                    Icon { icon: LdTriangleAlert }
                    span {
                        "Passwords are written in plain text. Keep the file private and don't commit or share it."
                    }
                }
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
                button {
                    class: "btn",
                    title: "Copy the JSON to the clipboard",
                    onclick: move |_| {
                        match json() {
                            Ok(text) => {
                                let arg = serde_json::to_string(&text).unwrap_or_default();
                                let _ = document::eval(&format!("{}({arg})", crate::table::COPY_TEXT));
                                result.set(Some(Ok("Copied to the clipboard.".into())));
                            }
                            Err(e) => result.set(Some(Err(e))),
                        }
                    },
                    Icon { icon: LdClipboardCopy }
                    "Copy JSON"
                }
                span { class: "spacer" }
                SaveFileButton { passwords: passwords(), history: history(), result }
            }
        }
    }
}

/// "Save to file…" with a native save dialog (desktop only).
#[cfg(feature = "desktop")]
#[component]
fn SaveFileButton(passwords: bool, history: bool, result: Signal<Option<Result<String, String>>>) -> Element {
    let state = use_context::<AppState>();
    let mut busy = use_signal(|| false);
    let mut result = result;

    rsx! {
        button {
            class: "btn btn-primary",
            disabled: busy(),
            onclick: move |_| {
                let data = store::export(&state.data.peek(), passwords, history);
                busy.set(true);
                spawn(async move {
                    let name = format!("nidoran-config-{}.json", today());
                    let picked = rfd::AsyncFileDialog::new()
                        .set_title("Export Nidoran config")
                        .set_file_name(&name)
                        .add_filter("JSON", &["json"])
                        .save_file()
                        .await;
                    busy.set(false);
                    // None: the dialog was cancelled.
                    if let Some(file) = picked {
                        let path = file.path().to_path_buf();
                        result
                            .set(
                                Some(
                                    store::export_to(&path, &data)
                                        .map(|()| format!("Saved to {}", path.display())),
                                ),
                            );
                    }
                });
            },
            Icon { icon: LdDownload }
            "Save to file…"
        }
    }
}

/// Android has no save dialog here; the clipboard button covers it.
#[cfg(not(feature = "desktop"))]
#[component]
fn SaveFileButton(passwords: bool, history: bool, result: Signal<Option<Result<String, String>>>) -> Element {
    let _ = (passwords, history, result);
    rsx! {}
}

/// Today's date (UTC) as YYYY-MM-DD, for suggested file and backup names.
pub(crate) fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    date_from_days(days)
}

/// Days since 1970-01-01 to YYYY-MM-DD (Howard Hinnant's civil-from-days).
pub(crate) fn date_from_days(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_from_days() {
        assert_eq!(super::date_from_days(0), "1970-01-01");
        assert_eq!(super::date_from_days(11_016), "2000-02-29");
        assert_eq!(super::date_from_days(20_784), "2026-11-27");
    }
}
