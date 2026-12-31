use dioxus::desktop::{Config, WindowBuilder};

fn main() {
    native_wayland();
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            Config::new()
                // No native title bar; ui's TitleBar draws a themed one.
                // Size, position and maximized state from the last run (see ui::winstate).
                .with_window(ui::restore_window(
                    WindowBuilder::new()
                        .with_title("Nidoran")
                        .with_decorations(false),
                ))
                .with_menu(None)
                // The theme's background, not white, while the page draws.
                .with_background_color(ui::startup_background())
                // Dioxus would also force X11 (XWayland); see `native_wayland`.
                .with_disable_dma_buf_on_wayland(false),
        )
        .launch(ui::App);
}

/// Run on Wayland natively instead of through XWayland, which dioxus forces by default:
/// under X11 a mouse wheel only sends whole notches (scrolling jumps instead of gliding,
/// touchpads lose fine scrolling) and the cursor theme isn't the compositor's.
/// WebKitGTK's DMA-BUF renderer is turned off only where it shows blank windows: when an
/// NVIDIA GPU drives the displays (see `nvidia_drives_displays`). Off, WebKit paints every
/// frame on the CPU and copies it through shared memory, which makes the whole app lag.
/// A `WEBKIT_DISABLE_DMABUF_RENDERER` already set (`1` off, `0` on) wins. `NIDORAN_X11=1`
/// goes back to XWayland.
fn native_wayland() {
    if !cfg!(target_os = "linux") || std::env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland") {
        return;
    }
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() && nvidia_drives_displays() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    if std::env::var("NIDORAN_X11").as_deref() == Ok("1") {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}

const NVIDIA: &str = "0x10de";

/// Whether the session most likely renders on NVIDIA: an NVIDIA GPU is present and no
/// connected display hangs off another GPU. Hybrid laptops whose panel is on the integrated
/// GPU (where the compositor, and so WebKit, renders) keep the GPU path.
fn nvidia_drives_displays() -> bool {
    let vendor = |card: &str| {
        std::fs::read_to_string(format!("/sys/class/drm/{card}/device/vendor")).unwrap_or_default()
    };
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return false;
    };
    let (mut nvidia, mut other_display) = (false, false);
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("card") {
            continue;
        }
        match name.split_once('-') {
            None => nvidia |= vendor(&name).trim() == NVIDIA,
            // A connector, like card1-eDP-1: its GPU is the card it belongs to.
            Some((card, _)) => {
                let connected = std::fs::read_to_string(entry.path().join("status"))
                    .is_ok_and(|s| s.trim() == "connected");
                other_display |= connected && vendor(card).trim() != NVIDIA;
            }
        }
    }
    // No display found on another GPU (or none listed at all): play safe if NVIDIA is there.
    nvidia && !other_display
}
