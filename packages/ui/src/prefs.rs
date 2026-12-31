//! User preferences: a theme preset, colour overrides on top of it, and text size.
//! Saved in `Data.prefs`; applied as CSS custom properties that override `:root` in app.css.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_free_icons::{
    icons::ld_icons::{LdCheck, LdKeyboard, LdPalette, LdRotateCcw, LdSettings2, LdX},
    Icon,
};
use serde::{Deserialize, Serialize};

use crate::app::AppState;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Id of a [`PRESETS`] entry; with `follow_system`, the one used in dark mode.
    pub theme: String,
    /// Use `light_theme` while the system is in light mode and `theme` in dark mode. On for
    /// new installs; `false` when missing from an older file, which keeps the theme picked.
    #[serde(default)]
    pub follow_system: bool,
    /// The theme used in light mode when `follow_system` is on.
    pub light_theme: String,
    /// Whether the system is in dark mode, as last detected (`system_dark` in app.rs). Not saved.
    #[serde(skip)]
    pub system_dark: bool,
    /// Colour token (without `--`) to `#rrggbb`, overriding the preset.
    pub colors: BTreeMap<String, String>,
    /// Text and UI size, in percent.
    pub text_size: u32,
    /// Connections sidebar width in px, as last dragged; 0 means the default.
    pub sidebar_width: f64,
    /// Reopen the tabs that were open last time (connecting what they need) at startup.
    pub restore_tabs: bool,
    /// The theme the Phosphor boot screen last played for: it plays once per theme picked,
    /// not on every launch.
    pub booted: String,
    /// The AI assistant (ai.rs) is opt-in; its Anthropic API key, kept like saved passwords.
    pub ai: bool,
    pub ai_key: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: PRESETS[0].id.into(),
            follow_system: true,
            light_theme: LIGHT_DEFAULT.into(),
            system_dark: false,
            colors: BTreeMap::new(), text_size: 100, sidebar_width: 0.0, restore_tabs: true, booted: String::new(), ai: false, ai_key: String::new() }
    }
}

/// The light theme paired with the default dark one when following the system.
const LIGHT_DEFAULT: &str = "instrument-paper";

pub const TEXT_SIZES: std::ops::RangeInclusive<u32> = 80..=150;

/// Editable colour tokens of app.css, with labels, by group.
pub const TOKENS: [(&str, &[(&str, &str)]); 4] = [
    (
        "Surfaces",
        &[
            ("bg", "Background"),
            ("panel", "Panels"),
            ("card", "Cards and menus"),
            ("input", "Inputs"),
            ("border", "Borders"),
            ("navy", "Strong borders"),
        ],
    ),
    ("Text", &[("text", "Text"), ("muted", "Secondary text"), ("faint", "Faint text")]),
    (
        "Accents",
        &[
            ("coral", "Accent"),
            ("peach", "Highlight"),
            ("plum", "Selection"),
            ("rose", "Types and tags"),
            ("err", "Errors"),
        ],
    ),
    ("Code", &[("sx-fn", "Functions and keys"), ("sx-num", "Numbers"), ("sx-param", "Parameters")]),
];

/// A theme's look beyond its colours.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Skin {
    /// app.css alone.
    Plain,
    /// A CRT terminal: phosphor.css, the boot screen, the ASCII banner.
    Phosphor,
    /// Studio hardware: instrument.css (numbered panels, keys, LEDs, dot grid).
    Instrument,
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub light: bool,
    /// The look beyond colours: plain app.css, or a skin stylesheet on top of it.
    pub skin: Skin,
    /// Shows the black-and-white logo (assets/logo-mono.svg).
    pub mono_logo: bool,
    /// Every token in [`TOKENS`], in that order.
    pub colors: [&'static str; 17],
}

pub const PRESETS: [Preset; 11] = [
    Preset {
        id: "phosphor",
        name: "Phosphor amber",
        light: false,
        skin: Skin::Phosphor,
        mono_logo: false,
        colors: [
            "#0a0702", "#0d0904", "#120c05", "#070502", "#3a2608", "#6b4510", "#ffb000", "#d08f14", "#86600f",
            "#ffd25e", "#ffe7a3", "#5c3b06", "#ff9a3c", "#ff5f3a", "#ffc94a", "#ff8c2e", "#fff0c2",
        ],
    },
    Preset {
        id: "phosphor-green",
        name: "Phosphor green",
        light: false,
        skin: Skin::Phosphor,
        mono_logo: false,
        colors: [
            "#020a04", "#030d06", "#051308", "#010603", "#0f3a1b", "#1f6b35", "#33ff66", "#22c24d", "#178a37",
            "#a6ffbd", "#dcffe5", "#0c4a20", "#7dffa0", "#ff5c5c", "#8dffb0", "#c6ff6b", "#e4ffeb",
        ],
    },
    Preset {
        id: "matte-terminal",
        name: "Matte terminal",
        light: false,
        skin: Skin::Phosphor,
        mono_logo: true,
        colors: [
            "#0a0a0a", "#0d0d0d", "#121212", "#070707", "#262626", "#3d3d3d", "#d9d6cf", "#8f8c86", "#5a5853",
            "#f2efe8", "#ffffff", "#333333", "#b5b0a6", "#e86a5f", "#cfcac0", "#b8b2a6", "#eae6de",
        ],
    },
    Preset {
        id: "instrument",
        name: "Instrument",
        light: false,
        skin: Skin::Instrument,
        mono_logo: true,
        colors: [
            "#1b1a18", "#211f1d", "#292724", "#141312", "#38352f", "#55514a", "#ece7dc", "#aaa498", "#716c62",
            "#ff5a1f", "#f2c14e", "#3b3833", "#8fb8c9", "#ff4d4d", "#f2c14e", "#7fc8a9", "#9db4ff",
        ],
    },
    Preset {
        id: "instrument-paper",
        name: "Instrument paper",
        light: true,
        skin: Skin::Instrument,
        mono_logo: true,
        colors: [
            "#e9e6df", "#dedad2", "#f3f1ec", "#faf9f6", "#c9c4b9", "#a9a397", "#1d1c1a", "#5e5a52", "#8c867b",
            "#ff5a1f", "#b07a00", "#d3cec4", "#2f6f8a", "#d43a2a", "#a8650a", "#1f7a55", "#3b5bd6",
        ],
    },
    Preset {
        id: "matte",
        name: "Matte",
        light: false,
        skin: Skin::Plain,
        mono_logo: true,
        colors: [
            "#0b0b0c", "#101011", "#151516", "#080809", "#232325", "#343437", "#e6e4e0", "#9a9893", "#64625e",
            "#f4f2ee", "#d6d2ca", "#2c2c30", "#a8998a", "#e0706a", "#a9b8c8", "#c4b0c8", "#a8c4b4",
        ],
    },
    Preset {
        id: "nidoran",
        name: "Nidoran classic",
        light: false,
        skin: Skin::Plain,
        mono_logo: false,
        colors: [
            "#0e141c", "#121a25", "#16202d", "#0c1118", "#233144", "#355070", "#eee7e4", "#a39aae", "#6c6a80",
            "#e56b6f", "#eaac8b", "#6d597a", "#b56576", "#f08487", "#8fb3d9", "#d7a8e0", "#8fd9c4",
        ],
    },
    Preset {
        id: "midnight",
        name: "Midnight",
        light: false,
        skin: Skin::Plain,
        mono_logo: false,
        colors: [
            "#0d1117", "#11161d", "#161b22", "#0b0f14", "#232a33", "#30394a", "#e6edf3", "#9aa5b1", "#6b7480",
            "#4f8ff7", "#e3b341", "#5a4f9a", "#c06c9a", "#f47067", "#79c0ff", "#d2a8ff", "#7ee2c4",
        ],
    },
    Preset {
        id: "forest",
        name: "Forest",
        light: false,
        skin: Skin::Plain,
        mono_logo: false,
        colors: [
            "#0f1512", "#131b17", "#18221d", "#0b100d", "#24322b", "#34493e", "#e6ede8", "#9fb0a6", "#6b7d72",
            "#5fbf8a", "#e0b872", "#4d6b5c", "#b07a8a", "#ef7b7b", "#8cc7e0", "#d4b0e0", "#a0e0b0",
        ],
    },
    Preset {
        id: "ember",
        name: "Ember",
        light: false,
        skin: Skin::Plain,
        mono_logo: false,
        colors: [
            "#15110f", "#1b1613", "#221c18", "#100c0a", "#33291f", "#4a3a2c", "#f0e6dc", "#b3a493", "#7d6f61",
            "#f0883e", "#f2c46d", "#7a5c4a", "#c96b5a", "#f07a7a", "#8fb8d9", "#e0a8c8", "#9fd9b8",
        ],
    },
    Preset {
        id: "daylight",
        name: "Daylight",
        light: true,
        skin: Skin::Plain,
        mono_logo: false,
        colors: [
            "#f6f7f9", "#eef0f4", "#ffffff", "#ffffff", "#d9dee6", "#b8c2d1", "#1d2430", "#5b6575", "#8a93a3",
            "#d9485f", "#b8621b", "#8e6bb8", "#a8436a", "#c4314b", "#2b6cb0", "#8a3fa0", "#1f8a70",
        ],
    },
];

fn token_names() -> impl Iterator<Item = &'static str> {
    TOKENS.iter().flat_map(|(_, list)| list.iter().map(|(name, _)| *name))
}

fn preset(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or(&PRESETS[0])
}

/// `#rgb` or `#rrggbb`; anything else (e.g. from an edited or imported file) is ignored.
fn is_hex_color(v: &str) -> bool {
    v.strip_prefix('#').is_some_and(|h| matches!(h.len(), 3 | 6) && h.chars().all(|c| c.is_ascii_hexdigit()))
}

impl Prefs {
    /// The theme in use: `theme`, or `light_theme` while following a system in light mode.
    pub fn theme_id(&self) -> &str {
        if self.follow_system && !self.system_dark { &self.light_theme } else { &self.theme }
    }

    /// Picks preset `id`. While following the system it becomes the light or the dark
    /// theme, by its kind; otherwise the only one.
    pub fn pick(&mut self, id: &str) {
        if self.follow_system && preset(id).light {
            self.light_theme = id.into();
        } else {
            self.theme = id.into();
        }
        self.colors.clear();
    }

    /// Turns following the system on or off. Turning it on with a light theme picked keeps
    /// that as the light one and pairs it with the default dark theme; turning it off keeps
    /// the theme on screen.
    pub fn set_follow_system(&mut self, on: bool) {
        if !on {
            self.theme = self.theme_id().into();
        }
        if on && !self.follow_system && preset(&self.theme).light {
            self.light_theme = std::mem::replace(&mut self.theme, PRESETS[0].id.into());
        }
        if on && !preset(&self.light_theme).light {
            self.light_theme = LIGHT_DEFAULT.into();
        }
        self.follow_system = on;
    }

    /// The colour shown for `token`: the override if valid, else the preset's.
    pub fn color(&self, token: &str) -> String {
        match self.colors.get(token).filter(|v| is_hex_color(v)) {
            Some(v) => v.clone(),
            None => {
                let i = token_names().position(|t| t == token).unwrap_or(0);
                preset(self.theme_id()).colors[i].into()
            }
        }
    }

    /// The background colour as RGBA, for the webview behind the page: it shows while
    /// WebKit redraws a window brought back from another workspace, so a dark theme doesn't
    /// flash white.
    pub fn background_rgba(&self) -> (u8, u8, u8, u8) {
        let color = self.color("bg");
        let hex = color.trim_start_matches('#');
        let hex: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        let byte = |i: usize| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).unwrap_or(0);
        (byte(0), byte(2), byte(4), 255)
    }

    /// Whether the theme is a light one.
    pub fn light(&self) -> bool {
        preset(self.theme_id()).light
    }

    pub fn skin(&self) -> Skin {
        preset(self.theme_id()).skin
    }

    /// Whether the theme draws the app as a CRT terminal.
    pub fn phosphor(&self) -> bool {
        self.skin() == Skin::Phosphor
    }

    /// Whether the theme shows the black-and-white logo.
    pub fn mono_logo(&self) -> bool {
        preset(self.theme_id()).mono_logo
    }

    pub fn text_size(&self) -> u32 {
        self.text_size.clamp(*TEXT_SIZES.start(), *TEXT_SIZES.end())
    }

    /// CSS overriding app.css's `:root` tokens.
    pub fn css(&self) -> String {
        let mut css = String::from(":root {");
        for t in token_names() {
            css += &format!(" --{t}: {};", self.color(t));
        }
        css += if preset(self.theme_id()).light { " color-scheme: light; }" } else { " color-scheme: dark; }" };
        // Desktop scales through the webview's zoom (see App); elsewhere through CSS.
        if !cfg!(feature = "desktop") {
            css += &format!(" html {{ zoom: {}%; }}", self.text_size());
        }
        css
    }
}

/// Whether the system is in dark mode, read at startup before the first render (so the
/// theme doesn't flash) where that can be done synchronously: on Linux the desktop portal's
/// `color-scheme`, else GTK's dark-theme setting. Elsewhere `false` until the webview's
/// `prefers-color-scheme` reports (see `use_system_dark`).
pub fn system_dark_at_start() -> bool {
    #[cfg(all(feature = "desktop", target_os = "linux"))]
    {
        use gtk::prelude::ObjectExt;
        if let Some(dark) = portal_dark() {
            return dark;
        }
        let Some(settings) = gtk::Settings::default() else { return false };
        let name = settings.property::<Option<String>>("gtk-theme-name").unwrap_or_default();
        settings.property::<bool>("gtk-application-prefer-dark-theme") || name.to_lowercase().ends_with("-dark")
    }
    #[cfg(not(all(feature = "desktop", target_os = "linux")))]
    false
}

/// The saved theme's background, for the launcher's window before the app first renders.
/// GTK isn't running yet, so only the desktop portal tells light from dark here.
#[cfg(feature = "desktop")]
pub fn startup_background() -> (u8, u8, u8, u8) {
    let mut prefs = crate::store::peek_prefs();
    #[cfg(target_os = "linux")]
    {
        prefs.system_dark = portal_dark().unwrap_or(true);
    }
    prefs.background_rgba()
}

/// The freedesktop appearance setting: `Some(true)` for dark, `Some(false)` for light, `None`
/// when there's no portal or no preference. GNOME, KDE and most portals provide it.
#[cfg(all(feature = "desktop", target_os = "linux"))]
fn portal_dark() -> Option<bool> {
    use gtk::{gio, glib, prelude::*};
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let reply = bus
        .call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            "Read",
            Some(&("org.freedesktop.appearance", "color-scheme").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            500,
            gio::Cancellable::NONE,
        )
        .ok()?;
    // `(v)`, the value wrapped in one more `v` by most portals.
    let mut value: glib::Variant = reply.child_value(0);
    while let Some(inner) = value.as_variant() {
        value = inner;
    }
    match value.get::<u32>()? {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Keeps `Prefs.system_dark` in step with the system while the app runs: on Linux by asking
/// the portal every few seconds, elsewhere through the webview's `prefers-color-scheme`.
pub fn use_system_dark() {
    let state = use_context::<AppState>();
    use_future(move || async move {
        let mut data = state.data;
        let mut set = move |dark: bool| {
            if data.peek().prefs.system_dark != dark {
                data.write().prefs.system_dark = dark;
            }
        };
        #[cfg(all(feature = "desktop", target_os = "linux"))]
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            if let Ok(Some(dark)) = tokio::task::spawn_blocking(portal_dark).await {
                set(dark);
            }
        }
        #[cfg(not(all(feature = "desktop", target_os = "linux")))]
        {
            let mut mode = document::eval(
                "const m = matchMedia('(prefers-color-scheme: dark)');\n\
                 dioxus.send(m.matches);\n\
                 m.addEventListener('change', e => dioxus.send(e.matches));\n\
                 await new Promise(() => {});",
            );
            while let Ok(dark) = mode.recv::<bool>().await {
                set(dark);
            }
        }
    });
}

/// Theme presets, colour overrides and text size. Changes apply live and are saved
/// when committed (a picked colour, a released slider).
/// The Preferences dialog's tabs. Kept in `AppState.prefs_tab`, so the palette and
/// Ctrl+Shift+/ can open the dialog on Shortcuts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PrefsTab {
    Theme,
    General,
    Shortcuts,
}

/// Theme groups in the Theme tab, by skin.
const STYLES: [(Skin, &str); 3] = [(Skin::Phosphor, "Terminal"), (Skin::Instrument, "Instrument"), (Skin::Plain, "Classic")];

/// Every keyboard shortcut, by where it works, for the Shortcuts tab. Keep in step with
/// `SHORTCUTS` (app.rs), `GRID_NAV` (table.rs) and the editor bridge (query.rs).
pub const KEYS: [(&str, &[(&str, &str)]); 5] = [
    (
        "Anywhere",
        &[
            ("Ctrl+Shift+P / F1", "Command palette"),
            ("Ctrl+T", "New query on the current database"),
            ("Ctrl+W", "Close tab"),
            ("Ctrl+Shift+W", "Close all tabs"),
            ("Ctrl+Shift+T", "Reopen the last closed tab"),
            ("Ctrl+Tab / Ctrl+Shift+Tab", "Next / previous tab"),
            ("Ctrl+S", "Save (preview the SQL, then Enter to run)"),
            ("Ctrl+P", "Go to a table, view, routine, collection or key"),
            ("Ctrl+F", "Go to a column of the grid on screen"),
            ("Ctrl+\\", "Split view: the tab and its neighbour side by side"),
            ("Ctrl+B", "Hide or show the sidebar"),
            ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo grid changes"),
            ("Ctrl+Shift+/", "Keyboard shortcuts"),
            ("Escape", "Close a dialog or menu"),
        ],
    ),
    (
        "SQL editor",
        &[
            ("Ctrl+Enter", "Run the selection, or the statement at the cursor"),
            ("Ctrl+Shift+Enter", "Run every statement"),
            ("Ctrl+Space", "Autocomplete"),
            ("Tab", "Next {{placeholder}} of a snippet"),
            ("Ctrl+/", "Comment or uncomment lines"),
            ("Ctrl+Shift+F", "Format"),
            ("Ctrl+F / Ctrl+H", "Find / replace"),
            ("Ctrl+G", "Go to line"),
        ],
    ),
    (
        "JSON editor",
        &[
            ("Tab / Shift+Tab", "Indent / outdent the selected lines by two spaces"),
            ("Ctrl+] / Ctrl+[", "Indent / outdent"),
            ("Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y", "Undo / redo"),
            ("Ctrl+D", "Duplicate the lines"),
            ("Ctrl+Shift+K", "Delete the lines"),
            ("Alt+↑ / Alt+↓", "Move the lines up / down"),
            ("Home", "First non-space character, then the line start"),
            ("Ctrl+Shift+F", "Format"),
            ("Ctrl+Enter", "Apply"),
        ],
    ),
    (
        "Data grid",
        &[
            ("Arrows", "Move between cells"),
            ("Shift+Arrows / Shift+Click", "Select cells"),
            ("Ctrl+A", "Select all"),
            ("Shift+Space / Ctrl+Space", "Select whole rows / columns"),
            ("Ctrl+C", "Copy the selected cells"),
            ("F3", "View the full cell value"),
            ("F4", "Form view"),
            ("F5 / Ctrl+R", "Refresh"),
            ("Ctrl+Shift+R", "Toggle auto refresh"),
            ("Ctrl+L", "Columns panel"),
            ("Insert", "Add a row"),
            ("Ctrl+Delete", "Delete the selected rows"),
            ("Ctrl+Shift+C", "Clone the selected rows"),
            ("Ctrl+0", "Set NULL"),
            ("Ctrl+H", "Hide the column"),
            ("Ctrl+Shift+F / Ctrl+Shift+E", "Filter by the selected value / clear the filter"),
        ],
    ),
    (
        "Dialogs",
        &[
            ("Enter", "Run the previewed SQL in the save dialog"),
            ("Escape", "Cancel"),
            ("↑ / ↓", "Command history in the Redis console"),
        ],
    ),
];

/// A theme card's tooltip: while following the system a theme is picked for its mode.
fn card_title(p: &Preset, follow: bool) -> String {
    match (follow, p.light) {
        (false, _) => format!("Use the {} theme (resets custom colours)", p.name),
        (true, true) => format!("Use {} in light mode (resets custom colours)", p.name),
        (true, false) => format!("Use {} in dark mode (resets custom colours)", p.name),
    }
}

#[component]
pub fn PrefsDialog(open: Signal<bool>) -> Element {
    let state = use_context::<AppState>();
    let mut data = state.data;
    let prefs = data.read().prefs.clone();
    // Shown while dragging; applied on release, since zooming under the pointer moves the slider.
    let mut size = use_signal(|| prefs.text_size());
    let mut tab = state.prefs_tab;
    // The theme in use, and while following the system the other mode's theme too.
    let picked = {
        let (theme, light, follow) = (prefs.theme.clone(), prefs.light_theme.clone(), prefs.follow_system);
        move |id: &str| theme == id || (follow && light == id)
    };
    let save = move || state.update(|_| {});
    let mut close = move || {
        save();
        open.set(false);
    };

    rsx! {
        div { class: "modal-backdrop", onclick: move |_| close() }
        div {
            class: "modal prefs",
            role: "dialog",
            aria_label: "Preferences",
            tabindex: -1,
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    close();
                }
            },
            div { class: "guide-head",
                span { class: "modal-title", "Preferences" }
                button {
                    class: "icon-btn",
                    title: "Close",
                    onclick: move |_| close(),
                    Icon { icon: LdX }
                }
            }
            div { class: "segmented prefs-tabs", role: "tablist",
                button {
                    class: if tab() == PrefsTab::Theme { "seg active" } else { "seg" },
                    role: "tab",
                    onclick: move |_| tab.set(PrefsTab::Theme),
                    Icon { icon: LdPalette }
                    "Theme"
                }
                button {
                    class: if tab() == PrefsTab::General { "seg active" } else { "seg" },
                    role: "tab",
                    onclick: move |_| tab.set(PrefsTab::General),
                    Icon { icon: LdSettings2 }
                    "General"
                }
                button {
                    class: if tab() == PrefsTab::Shortcuts { "seg active" } else { "seg" },
                    role: "tab",
                    onclick: move |_| tab.set(PrefsTab::Shortcuts),
                    Icon { icon: LdKeyboard }
                    "Shortcuts"
                }
            }
            div { class: "prefs-body", hidden: tab() != PrefsTab::Theme,
                div { class: "prefs-row",
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: prefs.follow_system,
                            onchange: move |e| state.update(|d| d.prefs.set_follow_system(e.checked())),
                        }
                        "Match the system's light or dark mode"
                    }
                    if prefs.follow_system {
                        p { class: "muted small",
                            "Pick one dark and one light theme; the system's setting chooses between them. Now in "
                            if prefs.system_dark {
                                "dark"
                            } else {
                                "light"
                            }
                            " mode."
                        }
                    }
                }
                for (skin, style) in STYLES {
                    div { key: "{style}", class: "theme-style",
                        span { class: "section-label", "{style}" }
                        div { class: "theme-list",
                            for p in PRESETS.iter().filter(|p| p.skin == skin) {
                                button {
                                    key: "{p.id}",
                                    class: if picked(p.id) { "theme-card on" } else { "theme-card" },
                                    title: card_title(p, prefs.follow_system),
                                    // Picking a theme starts over from its colours.
                                    onclick: move |_| state.update(|d| d.prefs.pick(p.id)),
                                    span {
                                        class: "theme-swatches",
                                        style: "background: {p.colors[0]}",
                                        for c in [p.colors[9], p.colors[10], p.colors[11], p.colors[6]] {
                                            span { style: "background: {c}" }
                                        }
                                    }
                                    span { class: "theme-name",
                                        if picked(p.id) {
                                            Icon { icon: LdCheck }
                                        }
                                        "{p.name}"
                                    }
                                }
                            }
                        }
                    }
                }
                div { class: "prefs-row",
                    span { class: "section-label", "Colours" }
                    span { class: "spacer" }
                    button {
                        class: "btn",
                        disabled: prefs.colors.is_empty(),
                        onclick: move |_| state.update(|d| d.prefs.colors.clear()),
                        Icon { icon: LdRotateCcw }
                        "Reset to theme"
                    }
                }
                for (group, list) in TOKENS {
                    div { key: "{group}", class: "color-group",
                        span { class: "muted color-group-name", "{group}" }
                        for (token, label) in list.iter().copied() {
                            label { key: "{token}", class: "color-field",
                                input {
                                    r#type: "color",
                                    value: prefs.color(token),
                                    oninput: move |e| {
                                        data.write().prefs.colors.insert(token.into(), e.value());
                                    },
                                    onchange: move |_| save(),
                                }
                                span { "{label}" }
                                if prefs.colors.contains_key(token) {
                                    span {
                                        class: "muted",
                                        title: "Changed from the theme",
                                        "•"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "prefs-body", hidden: tab() != PrefsTab::General,
                div { class: "prefs-row",
                    span { class: "section-label", "Text size" }
                    input {
                        r#type: "range",
                        min: "{TEXT_SIZES.start()}",
                        max: "{TEXT_SIZES.end()}",
                        step: "5",
                        value: "{size}",
                        oninput: move |e| {
                            if let Ok(v) = e.value().parse() {
                                size.set(v);
                            }
                        },
                        onchange: move |_| state.update(|d| d.prefs.text_size = size()),
                    }
                    span { class: "num prefs-value", "{size}%" }
                    button {
                        class: "icon-btn",
                        title: "Reset to 100%",
                        disabled: size() == 100,
                        onclick: move |_| {
                            size.set(100);
                            state.update(|d| d.prefs.text_size = 100);
                        },
                        Icon { icon: LdRotateCcw }
                    }
                }
                div { class: "prefs-row",
                    span { class: "section-label", "Startup" }
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: prefs.restore_tabs,
                            onchange: move |e| state.update(|d| d.prefs.restore_tabs = e.checked()),
                        }
                        "Reopen the tabs from last time"
                    }
                }
                div { class: "prefs-row",
                    span { class: "section-label", "AI assistant" }
                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: prefs.ai,
                            onchange: move |e| state.update(|d| d.prefs.ai = e.checked()),
                        }
                        "Ask Claude for SQL, and to explain errors and plans, in query tabs"
                    }
                    p { class: "muted small",
                        "Sends the database's table and column names (never rows), your question, and the SQL with its error or plan to Anthropic. Off until you turn it on."
                    }
                    if prefs.ai {
                        label { class: "field",
                            span { "Anthropic API key" }
                            input {
                                r#type: "password",
                                autocomplete: "off",
                                spellcheck: false,
                                placeholder: "sk-ant-…  (empty: uses ANTHROPIC_API_KEY)",
                                value: "{prefs.ai_key}",
                                onchange: move |e| {
                                    let key = e.value().trim().to_string();
                                    state.update(|d| d.prefs.ai_key = key);
                                },
                            }
                        }
                    }
                }
            }
            div { class: "prefs-body", hidden: tab() != PrefsTab::Shortcuts,
                for (group, keys) in KEYS {
                    div { key: "{group}", class: "keys-group",
                        span { class: "section-label", "{group}" }
                        for (combo, what) in keys.iter().copied() {
                            div { key: "{combo}{what}", class: "keys-row",
                                span { class: "keys-combo",
                                    for (i, k) in combo.split(" / ").enumerate() {
                                        if i > 0 {
                                            span { class: "muted", "/" }
                                        }
                                        for part in k.split('+') {
                                            kbd { "{part}" }
                                        }
                                    }
                                }
                                span { class: "keys-what", "{what}" }
                            }
                        }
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
    fn background_is_the_bg_colour_as_rgba() {
        let mut p = Prefs { theme: "phosphor".into(), follow_system: false, ..Default::default() };
        assert_eq!(p.background_rgba(), (0x0a, 0x07, 0x02, 255));
        p.colors.insert("bg".into(), "#fa0".into());
        assert_eq!(p.background_rgba(), (0xff, 0xaa, 0x00, 255));
    }

    #[test]
    fn presets_cover_every_token_with_valid_colours() {
        assert_eq!(token_names().count(), 17);
        for p in PRESETS {
            assert!(p.colors.iter().all(|c| is_hex_color(c)), "{}", p.id);
        }
    }

    /// Preferences with one fixed theme, not following the system.
    fn fixed(theme: &str) -> Prefs {
        Prefs { theme: theme.into(), follow_system: false, ..Default::default() }
    }

    #[test]
    fn new_installs_follow_the_system_and_old_files_keep_their_theme() {
        let mut p = Prefs::default();
        assert!(p.follow_system && p.light() && !p.phosphor());
        p.system_dark = true;
        assert!(p.phosphor() && !p.light());
        // A file from before the setting existed keeps the theme it had.
        let old: Prefs = serde_json::from_str(r#"{"theme":"phosphor","text_size":100}"#).unwrap();
        assert!(!old.follow_system && old.phosphor());
        assert_eq!(old.light_theme, LIGHT_DEFAULT);
        // The detected mode is never written.
        assert!(!serde_json::to_string(&p).unwrap().contains("system_dark"));
    }

    #[test]
    fn picking_while_following_fills_the_matching_slot() {
        let mut p = Prefs::default();
        p.colors.insert("bg".into(), "#000000".into());
        p.pick("daylight");
        assert_eq!((p.theme.as_str(), p.light_theme.as_str()), ("phosphor", "daylight"));
        assert!(p.colors.is_empty());
        p.pick("midnight");
        assert_eq!((p.theme.as_str(), p.light_theme.as_str()), ("midnight", "daylight"));
        // Off keeps what's on screen (light mode here); on again keeps a light pick as the light theme.
        p.set_follow_system(false);
        assert_eq!(p.theme_id(), "daylight");
        p.pick("instrument-paper");
        p.set_follow_system(true);
        assert_eq!((p.theme.as_str(), p.light_theme.as_str()), ("phosphor", "instrument-paper"));
    }

    #[test]
    fn phosphor_is_the_default_and_classic_stays() {
        assert!(Prefs { system_dark: true, ..Default::default() }.phosphor());
        assert!(fixed("phosphor").phosphor() && !fixed("nidoran").phosphor());
        let css = fixed("phosphor").css();
        assert!(css.contains("--text: #ffb000;") && css.contains("color-scheme: dark"));
    }

    #[test]
    fn instrument_has_its_own_skin() {
        let p = fixed("instrument");
        assert_eq!(p.skin(), Skin::Instrument);
        assert!(!p.phosphor() && p.mono_logo() && !p.light());
        let paper = fixed("instrument-paper");
        assert!(paper.skin() == Skin::Instrument && paper.light());
        assert!(paper.css().contains("color-scheme: light"));
    }

    #[test]
    fn overrides_apply_and_bad_values_fall_back() {
        let mut prefs = fixed("daylight");
        assert_eq!(prefs.color("bg"), "#f6f7f9");
        prefs.colors.insert("bg".into(), "#123456".into());
        prefs.colors.insert("text".into(), "red; } body { display: none".into());
        assert_eq!(prefs.color("bg"), "#123456");
        assert_eq!(prefs.color("text"), "#1d2430");
        let css = prefs.css();
        assert!(css.contains("--bg: #123456;") && css.contains("color-scheme: light") && !css.contains("display"));
        // Unknown theme ids fall back to the first preset.
        assert_eq!(fixed("gone").color("bg"), PRESETS[0].colors[0]);
    }
}
