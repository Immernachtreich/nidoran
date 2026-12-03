//! Managing SQL snippets: the user's own (name and body, editable) and the built-in ones,
//! which can be copied to change them. Edits are kept in memory and saved on close.

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCopy, LdPlus, LdTrash2, LdX},
    Icon,
};

use crate::{
    app::AppState,
    store::{Snippet, BUILTIN_SNIPPETS},
};

#[component]
pub fn SnippetsDialog(on_close: EventHandler<()>) -> Element {
    let state = use_context::<AppState>();
    let mut list = use_signal(|| state.data.peek().snippets.clone());
    let close = move || {
        let kept: Vec<Snippet> = list.peek().iter().filter(|s| !s.name.trim().is_empty()).cloned().collect();
        state.update(|d| d.snippets = kept);
        on_close.call(());
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| close() }
        div {
            class: "modal snippets",
            role: "dialog",
            aria_label: "SQL snippets",
            tabindex: -1,
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    close();
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "SQL snippets" }
                span { class: "spacer" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| close(),
                    Icon { icon: LdX }
                }
            }
            p { class: "hint",
                "Type a snippet's name in the editor and pick it from the suggestions. Write placeholders as {{{{name}}}}: Tab selects the next one."
            }
            div { class: "snippet-list",
                for (i, s) in list.read().iter().cloned().enumerate() {
                    div { key: "{i}", class: "snippet",
                        div { class: "snippet-head",
                            input {
                                class: "snippet-name",
                                placeholder: "name",
                                value: "{s.name}",
                                spellcheck: false,
                                oninput: move |e| list.write()[i].name = e.value().split_whitespace().collect(),
                            }
                            span { class: "spacer" }
                            button {
                                class: "icon-btn",
                                title: "Delete",
                                onclick: move |_| {
                                    list.write().remove(i);
                                },
                                Icon { icon: LdTrash2 }
                            }
                        }
                        textarea {
                            class: "snippet-body",
                            rows: "{s.body.lines().count().clamp(2, 8)}",
                            spellcheck: false,
                            value: "{s.body}",
                            oninput: move |e| list.write()[i].body = e.value(),
                        }
                    }
                }
                button {
                    class: "btn",
                    onclick: move |_| {
                        list
                            .write()
                            .push(Snippet {
                                name: String::new(),
                                body: "SELECT {{columns}}\nFROM {{table}};".into(),
                            })
                    },
                    Icon { icon: LdPlus }
                    "Add snippet"
                }
            }
            div { class: "section-label", "Built in" }
            div { class: "snippet-list builtin",
                for (name, body) in BUILTIN_SNIPPETS.iter() {
                    div { key: "{name}", class: "snippet",
                        div { class: "snippet-head",
                            code { "{name}" }
                            if list.read().iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                                span { class: "muted", "replaced by yours" }
                            }
                            span { class: "spacer" }
                            button {
                                class: "icon-btn",
                                title: "Copy to your snippets to change it",
                                onclick: move |_| {
                                    list
                                        .write()
                                        .push(Snippet {
                                            name: name.to_string(),
                                            body: body.to_string(),
                                        })
                                },
                                Icon { icon: LdCopy }
                            }
                        }
                        pre { class: "snippet-preview", "{body}" }
                    }
                }
            }
        }
    }
}
