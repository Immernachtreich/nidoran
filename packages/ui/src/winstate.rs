//! Remembers the desktop window between runs: maximized or not, plus the normal
//! (un-maximized) size and position. dioxus-desktop only does this in debug builds.
//!
//! Saved to `window.json` next to `connections.json`. The launcher applies it to the
//! `WindowBuilder` (`restore_window`); `use_window_state` in `App` tracks changes.

use dioxus::desktop::tao::dpi::{PhysicalPosition, PhysicalSize};
use dioxus::desktop::tao::event::{Event, WindowEvent};
use dioxus::desktop::{use_wry_event_handler, window, WindowBuilder};
use dioxus::prelude::*;
use serde::{Deserialize, Serialize};

const FILE: &str = "window.json";

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize, Deserialize)]
struct WinState {
    maximized: bool,
    /// Inner size and outer position while not maximized, in physical pixels.
    size: Option<(u32, u32)>,
    position: Option<(i32, i32)>,
}

fn path() -> Option<std::path::PathBuf> {
    crate::store::dir().map(|d| d.join(FILE))
}

fn load() -> WinState {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save(state: &WinState) {
    let Some(path) = path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string(state) {
        let _ = std::fs::write(path, json);
    }
}

/// Applies the saved window state, if any, to the launcher's window.
pub fn restore_window(builder: WindowBuilder) -> WindowBuilder {
    let state = load();
    let mut builder = builder.with_maximized(state.maximized);
    if let Some((w, h)) = state.size.filter(|&(w, h)| w >= 200 && h >= 200) {
        builder = builder.with_inner_size(PhysicalSize::new(w, h));
    }
    if let Some((x, y)) = state.position {
        builder = builder.with_position(PhysicalPosition::new(x, y));
    }
    builder
}

/// The window's state now; `prev`'s size and position are kept while maximized.
fn snapshot(w: &dioxus::desktop::DesktopContext, prev: WinState) -> WinState {
    let mut next = prev;
    next.maximized = w.is_maximized();
    if !next.maximized {
        let size = w.inner_size();
        next.size = Some((size.width, size.height));
        next.position = w.outer_position().ok().map(|p| (p.x, p.y));
    }
    next
}

/// Saves the window state half a second after it last changed.
pub(crate) fn use_window_state() {
    let mut current = use_signal(load);
    let mut generation = use_signal(|| 0u64);

    // A position saved on a monitor that's since gone would open the window off-screen;
    // bring it back to the primary monitor.
    use_hook(|| {
        let w = window();
        let Ok(pos) = w.outer_position() else { return };
        let size = w.outer_size();
        let visible = w.available_monitors().any(|m| {
            let (mp, ms) = (m.position(), m.size());
            pos.x < mp.x + ms.width as i32
                && pos.x + size.width as i32 > mp.x
                && pos.y < mp.y + ms.height as i32
                && pos.y + size.height as i32 > mp.y
        });
        if !visible {
            if let Some(m) = w.primary_monitor() {
                let maximized = w.is_maximized();
                if maximized {
                    w.set_maximized(false);
                }
                w.set_outer_position(PhysicalPosition::new(m.position().x + 50, m.position().y + 50));
                if maximized {
                    w.set_maximized(true);
                }
            }
        }
        // The window manager may have placed the window before the handler below exists.
        let now = snapshot(&w, *current.peek());
        current.set(now);
    });

    use_wry_event_handler(move |event, _| {
        let Event::WindowEvent { event: WindowEvent::Resized(_) | WindowEvent::Moved(_), window_id, .. } = event
        else {
            return;
        };
        let w = window();
        // Minimized windows sit at (-32000, -32000) on Windows; keep the last real state.
        if *window_id != w.id() || w.is_minimized() {
            return;
        }
        let next = snapshot(&w, *current.peek());
        if next != *current.peek() {
            current.set(next);
        }
    });

    use_effect(move || {
        let state = current();
        let mine = {
            let mut g = generation.write();
            *g += 1;
            *g
        };
        spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if *generation.peek() == mine {
                save(&state);
            }
        });
    });
}
