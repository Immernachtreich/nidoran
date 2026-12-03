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
                // Dioxus would also force X11 (XWayland); see `native_wayland`.
                .with_disable_dma_buf_on_wayland(false),
        )
        .launch(ui::App);
}

/// Run on Wayland natively instead of through XWayland, which dioxus forces by default:
/// under X11 a mouse wheel only sends whole notches (scrolling jumps instead of gliding,
/// touchpads lose fine scrolling) and the cursor theme isn't the compositor's.
/// WebKitGTK's DMA-BUF renderer stays off, as dioxus has it, since it shows blank windows
/// on NVIDIA under Wayland. `NIDORAN_X11=1` goes back to XWayland.
fn native_wayland() {
    if !cfg!(target_os = "linux") || std::env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland") {
        return;
    }
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    if std::env::var("NIDORAN_X11").as_deref() == Ok("1") {
        std::env::set_var("GDK_BACKEND", "x11");
    }
}
