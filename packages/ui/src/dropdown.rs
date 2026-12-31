//! Themed dropdowns. `Select` replaces the native `<select>`, whose open list GTK draws in its
//! own colours whatever the theme. The open list is drawn once, by `DropdownLayer` at the app's
//! root: dialogs are centred with a transform, which would make a `position: fixed` list inside
//! them place itself against the dialog and get clipped by it.

use std::rc::Rc;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCheck, LdChevronDown, LdSearch},
    Icon,
};

/// One choice of a [`Select`].
#[derive(Clone, PartialEq, Debug)]
pub struct Opt {
    pub value: String,
    pub label: String,
}

impl Opt {
    pub fn new(value: impl ToString, label: impl ToString) -> Self {
        Self { value: value.to_string(), label: label.to_string() }
    }

    /// A choice that is its own label.
    pub fn plain(value: impl ToString) -> Self {
        let value = value.to_string();
        Self { label: value.clone(), value }
    }
}

/// Lists longer than this get a search box.
const SEARCH_FROM: usize = 10;
/// Tallest the list grows, in px.
const MAX_HEIGHT: f64 = 320.0;

/// The list that is open, where its button is (viewport px), and who to tell.
#[derive(Clone, PartialEq)]
struct Open {
    /// Which `Select` opened it, so it closes if that one goes away.
    owner: u64,
    /// Bumped per opening, so each one starts with a fresh search and cursor.
    seq: u64,
    options: Vec<Opt>,
    value: String,
    left: f64,
    top: f64,
    bottom: f64,
    width: f64,
    viewport: f64,
    /// Called with the picked value, or None when closed without a pick.
    on_pick: Callback<Option<String>>,
}

/// The open dropdown, shared by every `Select` and the layer (provided by `App`).
#[derive(Clone, Copy)]
pub struct Dropdowns(Signal<Option<Open>>);

/// Provides the shared state; call once, in `App`, before anything renders a `Select`.
pub fn provide() {
    use_context_provider(|| Dropdowns(Signal::new(None)));
}

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
fn next_id() -> u64 {
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A dropdown in the theme's colours: a button showing the chosen label, opening a list
/// (arrow keys, Home/End, Enter, Escape, letters jump; long lists have a search box).
#[component]
pub fn Select(
    #[props(into)] value: String,
    options: Vec<Opt>,
    onchange: EventHandler<String>,
    #[props(default, into)] class: String,
    #[props(default, into)] title: String,
    #[props(default)] disabled: bool,
    /// Shown when `value` isn't one of the options ("Table…").
    #[props(default, into)]
    placeholder: String,
) -> Element {
    let Dropdowns(mut layer) = use_context::<Dropdowns>();
    let id = use_hook(next_id);
    let mut button = use_signal(|| None::<Rc<MountedData>>);
    let is_open = layer.read().as_ref().is_some_and(|o| o.owner == id);
    use_drop(move || {
        if layer.try_peek().is_ok_and(|o| o.as_ref().is_some_and(|o| o.owner == id)) {
            layer.set(None);
        }
    });
    let on_pick = use_callback(move |picked: Option<String>| {
        if let Some(v) = picked {
            onchange.call(v);
        }
        spawn(async move {
            let b = button.peek().clone();
            if let Some(b) = b {
                let _ = b.set_focus(true).await;
            }
        });
    });
    let label = options
        .iter()
        .find(|o| o.value == value)
        .map_or_else(|| placeholder.clone(), |o| o.label.clone());
    let chosen = options.iter().any(|o| o.value == value);
    let mut open_list = move |options: Vec<Opt>, value: String| {
        if is_open {
            layer.set(None);
            return;
        }
        spawn(async move {
            let el = button.peek().clone();
            let Some(el) = el else { return };
            let Ok(r) = el.get_client_rect().await else { return };
            let viewport = document::eval("return window.innerHeight").await.ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
            layer.set(Some(Open {
                owner: id,
                seq: next_id(),
                options,
                value,
                left: r.origin.x,
                top: r.origin.y,
                bottom: r.origin.y + r.size.height,
                width: r.size.width,
                viewport,
                on_pick,
            }));
        });
    };
    let (click_opts, click_value) = (options.clone(), value.clone());
    let (key_opts, key_value) = (options, value);

    rsx! {
        button {
            r#type: "button",
            class: if is_open { "dropdown open {class}" } else { "dropdown {class}" },
            title,
            disabled,
            aria_haspopup: "listbox",
            aria_expanded: is_open,
            onmounted: move |e| button.set(Some(e.data())),
            onclick: move |_| open_list(click_opts.clone(), click_value.clone()),
            onkeydown: move |e: KeyboardEvent| {
                if matches!(e.key(), Key::ArrowDown | Key::ArrowUp) && !is_open {
                    e.prevent_default();
                    open_list(key_opts.clone(), key_value.clone());
                }
            },
            span { class: if chosen { "dropdown-label" } else { "dropdown-label muted" }, "{label}" }
            Icon { icon: LdChevronDown, class: "dropdown-chevron" }
        }
    }
}

/// Draws the open list, if any; rendered once at the root of `App`.
#[component]
pub fn DropdownLayer() -> Element {
    let Dropdowns(layer) = use_context::<Dropdowns>();
    let Some(open) = layer() else { return rsx! {} };
    rsx! {
        DropdownList { key: "{open.seq}", open }
    }
}

#[component]
fn DropdownList(open: Open) -> Element {
    let Dropdowns(mut layer) = use_context::<Dropdowns>();
    let on_pick = open.on_pick;
    let options = open.options.clone();
    let searchable = options.len() > SEARCH_FROM;
    let mut query = use_signal(String::new);
    // Indices into `options` that match the search (every word), in order.
    let shown: Vec<usize> = {
        let q = query.read().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        (0..options.len()).filter(|&i| words.iter().all(|w| options[i].label.to_lowercase().contains(w))).collect()
    };
    let start = options.iter().position(|o| o.value == open.value).unwrap_or(0);
    // The highlighted row, as a position in `shown`.
    let mut active = use_signal(move || start);
    let count = shown.len();
    let current = active().min(count.saturating_sub(1));
    use_effect(move || {
        let n = active();
        document::eval(&format!("document.getElementById('dd-opt-{n}')?.scrollIntoView({{block: 'nearest'}})"));
    });
    let mut close = move |picked: Option<String>| {
        layer.set(None);
        on_pick.call(picked);
    };
    let values: Vec<String> = shown.iter().map(|&i| options[i].value.clone()).collect();
    let initials: Vec<char> = shown.iter().map(|&i| options[i].label.chars().next().unwrap_or(' ').to_ascii_lowercase()).collect();
    let keys = move |e: KeyboardEvent| {
        let mut step = |by: isize| {
            if count > 0 {
                let next = (current as isize + by).clamp(0, count as isize - 1) as usize;
                active.set(next);
            }
        };
        match e.key() {
            Key::ArrowDown => step(1),
            Key::ArrowUp => step(-1),
            Key::PageDown => step(8),
            Key::PageUp => step(-8),
            Key::Home if !searchable => active.set(0),
            Key::End if !searchable => active.set(count.saturating_sub(1)),
            Key::Enter => {
                if let Some(v) = values.get(current) {
                    close(Some(v.clone()));
                }
            }
            Key::Escape | Key::Tab => close(None),
            // Without a search box, a letter jumps to the next choice starting with it.
            Key::Character(c) if !searchable && c.chars().count() == 1 && !e.modifiers().ctrl() => {
                let c = c.chars().next().unwrap_or(' ').to_ascii_lowercase();
                let hit = (1..=count).map(|k| (current + k) % count.max(1)).find(|&n| initials.get(n) == Some(&c));
                if let Some(n) = hit {
                    active.set(n);
                }
            }
            _ => return,
        }
        e.prevent_default();
        e.stop_propagation();
    };
    // Below the button, or above it when there's more room there and too little below.
    let below = open.viewport - open.bottom - 8.0;
    let above = open.top - 8.0;
    let up = below < 200.0 && above > below;
    let max_height = if up { above } else { below }.clamp(80.0, MAX_HEIGHT);
    let place = if up {
        format!("bottom: {}px;", open.viewport - open.top + 4.0)
    } else {
        format!("top: {}px;", open.bottom + 4.0)
    };
    let style = format!("{place} left: {}px; min-width: {}px; max-height: {max_height}px;", open.left, open.width);

    rsx! {
        div {
            class: "dropdown-backdrop",
            onmousedown: move |e| {
                e.prevent_default();
                close(None);
            },
            onwheel: move |_| close(None),
        }
        div {
            class: if up { "dropdown-menu up" } else { "dropdown-menu" },
            role: "listbox",
            tabindex: -1,
            style,
            onmounted: move |e| async move {
                if !searchable {
                    let _ = e.set_focus(true).await;
                }
            },
            onkeydown: keys,
            if searchable {
                div { class: "dropdown-search",
                    Icon { icon: LdSearch }
                    input {
                        placeholder: "Search…",
                        spellcheck: false,
                        autocomplete: "off",
                        value: "{query}",
                        onmounted: move |e| async move {
                            let _ = e.set_focus(true).await;
                        },
                        oninput: move |e| {
                            query.set(e.value());
                            active.set(0);
                        },
                    }
                }
            }
            div { class: "dropdown-options",
                for (n, &i) in shown.iter().enumerate() {
                    {
                        let o = &options[i];
                        let value = o.value.clone();
                        let picked = o.value == open.value;
                        rsx! {
                            button {
                                key: "{i}",
                                r#type: "button",
                                id: "dd-opt-{n}",
                                role: "option",
                                aria_selected: picked,
                                tabindex: -1,
                                class: if n == current { "dropdown-option active" } else { "dropdown-option" },
                                class: if picked { "picked" },
                                // Keep focus in the list (or its search box).
                                onmousedown: move |e| e.prevent_default(),
                                onmouseenter: move |_| active.set(n),
                                onclick: move |_| close(Some(value.clone())),
                                span { class: "dropdown-option-label", "{o.label}" }
                                if picked {
                                    Icon { icon: LdCheck }
                                }
                            }
                        }
                    }
                }
                if shown.is_empty() {
                    div { class: "dropdown-empty", "No matches" }
                }
            }
        }
    }
}
