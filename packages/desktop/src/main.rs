use dioxus::desktop::{Config, WindowBuilder};

fn main() {
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            Config::new()
                // No native title bar; ui's TitleBar draws a themed one.
                .with_window(
                    WindowBuilder::new()
                        .with_title("Nidoran")
                        .with_decorations(false),
                )
                .with_menu(None),
        )
        .launch(ui::App);
}
