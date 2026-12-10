//! Sidebar: saved connections grouped into projects. Projects can be created, renamed,
//! deleted, collapsed and reordered; connections can be dragged between projects.
//!
//! Dragging uses plain mouse events, not HTML drag-and-drop: the desktop webview's native
//! file-drop handler swallows HTML drag events. Touch has no mouse drag, so the form's
//! Project picker covers moving connections on phones.

use dioxus::{html::input_data::MouseButton, prelude::*};
use dioxus_free_icons::{
    icons::ld_icons::{
        LdDownload, LdUpload, LdChevronRight, LdCircleAlert, LdFolder, LdFolderOpen, LdFolderPlus,
        LdBan, LdCircleArrowUp, LdLoaderCircle, LdScrollText, LdSettings2, LdPalette, LdPencil, LdPlus, LdTrash2, LdUnplug,
    },
    Icon,
};

use crate::{
    app::{engine_icon, AppState, Collapse, SearchBox, COLORS},
    browser::{DatabaseList, ObjectsPanel},
    db::ConnConfig,
    store::Project,
    update,
};

/// What is being dragged.
#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Conn(u64),
    Project(u64),
}

/// Where a drop would land, for highlighting.
#[derive(Clone, Copy, PartialEq)]
enum Over {
    /// Into a project (`None` = ungrouped), at the end.
    Group(Option<u64>),
    /// Before this connection.
    Conn(u64),
    /// Before this project.
    Project(u64),
}

/// Pixels the mouse must move after a press before it counts as a drag, not a click.
const DRAG_THRESHOLD: f64 = 4.0;

/// Mouse-driven drag state for the connections pane.
#[derive(Clone, Copy, PartialEq)]
struct Dnd {
    /// Pressed item and where, until the mouse moves far enough to start dragging.
    pending: Signal<Option<(Drag, f64, f64)>>,
    drag: Signal<Option<Drag>>,
    over: Signal<Option<Over>>,
    /// Set when a drag ends, so the click the browser fires after mouseup is ignored.
    suppress_click: Signal<bool>,
}

impl Dnd {
    fn press(mut self, e: &MouseEvent, what: Drag) {
        if e.trigger_button() == Some(MouseButton::Primary) {
            let p = e.client_coordinates();
            self.pending.set(Some((what, p.x, p.y)));
            self.suppress_click.set(false);
        }
    }

    /// Start the drag once the mouse has moved far enough. Returns what is being dragged.
    fn track(mut self, e: &MouseEvent) -> Option<Drag> {
        let current = *self.drag.peek();
        if current.is_some() {
            return current;
        }
        let (what, x, y) = (*self.pending.peek())?;
        let p = e.client_coordinates();
        if (p.x - x).hypot(p.y - y) < DRAG_THRESHOLD {
            return None;
        }
        self.drag.set(Some(what));
        Some(what)
    }

    fn hover(mut self, target: Option<Over>) {
        if *self.over.peek() != target {
            self.over.set(target);
        }
    }

    fn cancel(mut self) {
        self.pending.set(None);
        if self.drag.peek().is_some() {
            self.drag.set(None);
        }
        self.hover(None);
    }

    /// Mouse released: apply the drop, if any.
    fn finish(mut self, state: AppState) {
        let dropped = (*self.drag.peek(), *self.over.peek());
        self.cancel();
        let (Some(drag), Some(over)) = dropped else { return };
        self.suppress_click.set(true);
        match (drag, over) {
            (Drag::Conn(c), Over::Group(project)) => {
                state.update(|d| d.move_connection(c, project, None));
            }
            (Drag::Conn(c), Over::Conn(target)) => {
                let project = state.data.peek().connections.iter().find(|x| x.id == target).and_then(|x| x.project);
                state.update(|d| d.move_connection(c, project, Some(target)));
            }
            (Drag::Project(p), Over::Project(target)) => {
                state.update(|d| d.move_project(p, Some(target)));
            }
            _ => {}
        }
    }

    /// True once right after a drag, for the click that follows the mouseup.
    fn swallow_click(mut self) -> bool {
        let swallow = *self.suppress_click.peek();
        if swallow {
            self.suppress_click.set(false);
        }
        swallow
    }
}

#[component]
pub fn Sidebar() -> Element {
    let state = use_context::<AppState>();
    let dnd = Dnd {
        pending: use_signal(|| None),
        drag: use_signal(|| None),
        over: use_signal(|| None),
        suppress_click: use_signal(|| false),
    };
    let mut renaming = use_signal(|| None::<u64>);
    let query = use_signal(String::new);
    let data = state.data.cloned();

    // While searching, show only matching connections, plus every connection of a
    // project whose name matches. Projects with nothing to show are hidden.
    let q = query.read().trim().to_lowercase();
    let searching = !q.is_empty();
    let groups: Vec<(Project, Vec<ConnConfig>)> = data
        .projects
        .iter()
        .filter_map(|p| {
            let name_hit = searching && p.name.to_lowercase().contains(&q);
            let conns: Vec<ConnConfig> = data
                .connections
                .iter()
                .filter(|c| c.project == Some(p.id) && (!searching || name_hit || c.matches(&q)))
                .cloned()
                .collect();
            (!searching || name_hit || !conns.is_empty()).then(|| (p.clone(), conns))
        })
        .collect();
    let ungrouped: Vec<ConnConfig> = data
        .connections
        .iter()
        .filter(|c| c.project.is_none() && (!searching || c.matches(&q)))
        .cloned()
        .collect();
    let no_matches = searching && groups.is_empty() && ungrouped.is_empty();

    // Split between the two panes: share of height for connections when both are open.
    let mut split = use_signal(|| 0.5);
    let mut splitting = use_signal(|| None::<(f64, f64)>);
    let mut aside_el = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let mut conn_open = use_signal(|| true);
    let objects_open = use_signal(|| true);
    let show_objects = state
        .selected_db
        .read()
        .as_ref()
        .is_some_and(|(conn, _)| state.sessions.read().contains_key(conn));
    let both_open = show_objects && conn_open() && objects_open();
    // A collapsed pane grows 0 (header only); flex-grow is transitioned in CSS.
    let grow = |open: bool, share: f64| match (open, both_open) {
        (false, _) => 0.0,
        (true, true) => share,
        (true, false) => 1.0,
    };
    let conn_grow = grow(conn_open(), split());
    let objects_grow = grow(objects_open(), 1.0 - split());

    // The dialogs themselves are rendered by `App`.
    let AppState { export_open: mut exporting, log_open: mut logging, mut prefs_open, import_open: mut importing_config, .. } = state;
    // Checked once at startup; failures (offline, rate limit) just hide the button.
    let latest = use_resource(update::check);
    let mut updating = use_signal(|| false);
    let mut update_error = use_signal(|| None::<String>);

    rsx! {
        aside {
            class: if splitting().is_some() { "sidebar splitting" } else { "sidebar" },
            onmounted: move |e| aside_el.set(Some(e.data())),
            onmousemove: move |e| {
                if let Some((top, height)) = splitting() {
                    split.set(((e.client_coordinates().y - top) / height).clamp(0.15, 0.85));
                }
            },
            onmouseup: move |_| splitting.set(None),
            onmouseleave: move |_| splitting.set(None),
            div { class: "sidebar-top",
                div { class: "brand", onmousedown: move |_| drag_window(),
                    img {
                        class: "brand-logo",
                        src: crate::app::logo(&state.data.read().prefs),
                        alt: "Nidoran",
                        title: "Nidoran",
                        draggable: false,
                    }
                    span { class: "spacer" }
                    if let Some(Ok(Some(release))) = latest() {
                        button {
                            class: if update_error().is_some() { "icon-btn update-btn failed" } else { "icon-btn update-btn" },
                            disabled: updating(),
                            title: match update_error() {
                                Some(e) => format!("Update failed: {e}"),
                                None if release.in_place() && cfg!(target_os = "android") => {
                                    format!("Update to {}", release.tag)
                                }
                                None if release.in_place() => format!("Update to {} and restart", release.tag),
                                None => format!("Download {}", release.tag),
                            },
                            onmousedown: move |e| e.stop_propagation(),
                            onclick: move |_| {
                                let release = release.clone();
                                // Restarting would lose unsaved grid edits; and the open tabs
                                // are saved now, not up to ten seconds later.
                                if release.in_place() {
                                    if !state.dirty_tabs.peek().is_empty() {
                                        update_error.set(Some("Save or discard the unsaved edits in your tabs first".into()));
                                        return;
                                    }
                                    state.save_open_tabs();
                                }
                                updating.set(true);
                                update_error.set(None);
                                spawn(async move {
                                    if let Err(e) = update::install(release).await {
                                        update_error.set(Some(e));
                                    }
                                    updating.set(false);
                                });
                            },
                            if updating() {
                                Icon { class: "spin", icon: LdLoaderCircle }
                            } else {
                                Icon { icon: LdCircleArrowUp }
                            }
                        }
                    }
                    button {
                        class: "icon-btn",
                        title: "Export config (connections, projects, saved queries…)",
                        // Not a window drag.
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| exporting.set(true),
                        Icon { icon: LdUpload }
                    }
                    button {
                        class: "icon-btn",
                        title: "Import connections (from Nidoran or DbGate)",
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| importing_config.set(true),
                        Icon { icon: LdDownload }
                    }
                    button {
                        class: "icon-btn",
                        title: "Query log",
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| logging.set(true),
                        Icon { icon: LdScrollText }
                    }
                    button {
                        class: "icon-btn",
                        title: "Preferences (theme, text size)",
                        onmousedown: move |e| e.stop_propagation(),
                        onclick: move |_| prefs_open.set(true),
                        Icon { icon: LdSettings2 }
                    }
                }
            }
            div {
                class: if conn_open() { "pane" } else { "pane collapsed" },
                style: "flex-grow: {conn_grow}",
                div { class: "pane-head", onclick: move |_| conn_open.toggle(),
                    span { class: if conn_open() { "chevron open" } else { "chevron" },
                        Icon { icon: LdChevronRight }
                    }
                    span { class: "section-label", "Connections" }
                    button {
                        class: "icon-btn",
                        title: "New connection",
                        onclick: move |e| {
                            e.stop_propagation();
                            state.new_connection(None);
                        },
                        Icon { icon: LdPlus }
                    }
                    button {
                        class: "icon-btn",
                        title: "New project",
                        onclick: move |e| {
                            e.stop_propagation();
                            conn_open.set(true);
                            let mut id = 0;
                            state.update(|d| id = d.add_project("New project"));
                            renaming.set(Some(id));
                        },
                        Icon { icon: LdFolderPlus }
                    }
                }
                // Body stays mounted so the pane can animate shut.
                div { class: "pane-clip",
                    div {
                        class: if dnd.drag.read().is_some() { "pane-body dragging" } else { "pane-body" },
                        // Targets below stop propagation, so reaching here means "over nothing".
                        onmousemove: move |e| {
                            if dnd.track(&e).is_some() {
                                dnd.hover(None);
                            }
                        },
                        onmouseup: move |_| dnd.finish(state),
                        onmouseleave: move |_| dnd.cancel(),
                        if !data.connections.is_empty() {
                            SearchBox {
                                value: query,
                                placeholder: "Search connections",
                            }
                        }
                        if no_matches {
                            p { class: "empty", "No connections match \"{query.read().trim()}\"" }
                        }
                        if data.projects.is_empty() && data.connections.is_empty() {
                            p { class: "empty", "Saved connections appear here." }
                        }
                        for (p, connections) in groups {
                            ProjectGroup {
                                key: "{p.id}",
                                connections,
                                force_open: searching,
                                project: p,
                                dnd,
                                renaming,
                            }
                        }
                        Ungrouped {
                            connections: ungrouped,
                            has_projects: !data.projects.is_empty() && !searching,
                            dnd,
                        }
                        if let Some(e) = state.save_error.cloned() {
                            div { class: "alert err", "{e}" }
                        }
                    }
                }
            }
            if show_objects {
                if both_open {
                    div {
                        class: "pane-divider",
                        role: "separator",
                        aria_orientation: "horizontal",
                        title: "Drag to resize, double-click to reset",
                        onmousedown: move |e| {
                            e.prevent_default();
                            let Some(el) = aside_el() else { return };
                            spawn(async move {
                                if let Ok(rect) = el.get_client_rect().await {
                                    splitting.set(Some((rect.origin.y, rect.size.height)));
                                }
                            });
                        },
                        ondoubleclick: move |_| split.set(0.5),
                    }
                }
                ObjectsPanel { open: objects_open, grow: objects_grow }
            }
            div { class: "sidebar-foot", title: "Nidoran version", "v{env!(\"CARGO_PKG_VERSION\")}" }
        }
    }
}

#[component]
fn ProjectGroup(
    project: Project,
    connections: Vec<ConnConfig>,
    dnd: Dnd,
    renaming: Signal<Option<u64>>,
    /// Show the connections even if collapsed (search results).
    #[props(default)]
    force_open: bool,
) -> Element {
    let state = use_context::<AppState>();
    let id = project.id;
    let open = force_open || !project.collapsed;
    let count = connections.len();
    let is_renaming = renaming() == Some(id);
    let head_class = match (dnd.over)() {
        Some(Over::Group(Some(g))) if g == id => "group-head drop-into",
        Some(Over::Project(p)) if p == id => "group-head drop-before",
        _ => "group-head",
    };

    rsx! {
        div {
            class: if (dnd.drag)() == Some(Drag::Project(id)) { "group dragging" } else { "group" },
            class: if project.color.is_some() { "colored" },
            style: project.color.as_ref().map(|c| format!("--label: {c}")),
            onmousemove: move |e| {
                let Some(dragged) = dnd.track(&e) else { return };
                e.stop_propagation();
                dnd.hover(
                    Some(
                        match dragged {
                            Drag::Conn(_) => Over::Group(Some(id)),
                            Drag::Project(_) => Over::Project(id),
                        },
                    ),
                );
            },
            div {
                class: head_class,
                onmousedown: move |e| {
                    if !is_renaming {
                        e.prevent_default();
                        dnd.press(&e, Drag::Project(id));
                    }
                },
                onclick: move |_| {
                    if !dnd.swallow_click() {
                        state.update(|d| d.toggle_project(id));
                    }
                },
                span { class: if open { "chevron open" } else { "chevron" },
                    Icon { icon: LdChevronRight }
                }
                span { class: "folder",
                    if open {
                        Icon { icon: LdFolderOpen }
                    } else {
                        Icon { icon: LdFolder }
                    }
                }
                if is_renaming {
                    RenameInput { id, name: project.name.clone(), renaming }
                } else {
                    span { class: "group-name", "{project.name}" }
                    span { class: "count", "{count}" }
                    span { class: "group-actions",
                        button {
                            class: "icon-btn",
                            title: "New connection in project",
                            onclick: move |e| {
                                e.stop_propagation();
                                state.new_connection(Some(id));
                            },
                            Icon { icon: LdPlus }
                        }
                        ColorPicker { id, current: project.color.clone() }
                        button {
                            class: "icon-btn",
                            title: "Rename project",
                            onclick: move |e| {
                                e.stop_propagation();
                                renaming.set(Some(id));
                            },
                            Icon { icon: LdPencil }
                        }
                        button {
                            class: "icon-btn danger",
                            title: "Delete project (keeps its connections)",
                            onclick: move |e| {
                                e.stop_propagation();
                                state.update(|d| d.remove_project(id));
                            },
                            Icon { icon: LdTrash2 }
                        }
                    }
                }
            }
            Collapse { open,
                div { class: "group-body",
                    for c in connections {
                        ConnItem { key: "{c.id}", conn: c, dnd }
                    }
                    if count == 0 {
                        p { class: "empty", "Drag connections here" }
                    }
                }
            }
        }
    }
}

/// Connections outside any project. Doubles as the drop zone for taking one out of a project.
#[component]
fn Ungrouped(
    connections: Vec<ConnConfig>,
    has_projects: bool,
    dnd: Dnd,
) -> Element {
    let dragging_conn = matches!((dnd.drag)(), Some(Drag::Conn(_)));
    if connections.is_empty() && !(has_projects && dragging_conn) {
        return rsx! {};
    }
    let empty = connections.is_empty();

    rsx! {
        div {
            class: if (dnd.over)() == Some(Over::Group(None)) { "group ungrouped drop-into" } else { "group ungrouped" },
            onmousemove: move |e| {
                if matches!(dnd.track(&e), Some(Drag::Conn(_))) {
                    e.stop_propagation();
                    dnd.hover(Some(Over::Group(None)));
                }
            },
            if has_projects {
                div { class: "group-label", "Ungrouped" }
            }
            for c in connections {
                ConnItem { key: "{c.id}", conn: c, dnd }
            }
            if empty {
                p { class: "empty", "Drop here to remove from project" }
            }
        }
    }
}

/// A saved connection. Clicking connects (if needed) and shows its databases and tables.
#[component]
fn ConnItem(conn: ConnConfig, dnd: Dnd) -> Element {
    let state = use_context::<AppState>();
    let id = conn.id;
    let connected = state.sessions.read().contains_key(&id);
    let connecting = state.connecting.read().contains(&id);
    let error = state.connect_errors.read().get(&id).cloned();
    let mut expanded = use_signal(|| true);
    let mut class = String::from("conn-item");
    if connected {
        class += " active";
    }
    if (state.form_open)() && (state.editing)() == Some(id) {
        class += " selected";
    }
    if (dnd.over)() == Some(Over::Conn(id)) {
        class += " drop-before";
    }
    if (dnd.drag)() == Some(Drag::Conn(id)) {
        class += " dragging";
    }
    if conn.color.is_some() {
        class += " colored";
    }
    let icon_class = match (connected, error.is_some()) {
        (true, _) => "conn-icon on",
        (false, true) => "conn-icon err",
        _ => "conn-icon",
    };

    rsx! {
        div {
            class,
            style: conn.color.as_ref().map(|c| format!("--label: {c}")),
            role: "button",
            tabindex: 0,
            title: if connecting { "Connecting…" } else { "" },
            onmousedown: move |e| {
                e.prevent_default(); // no text selection while dragging
                dnd.press(&e, Drag::Conn(id));
            },
            // Only connection drags land here; project drags bubble up to the group.
            onmousemove: move |e| {
                if matches!(dnd.track(&e), Some(Drag::Conn(_))) {
                    e.stop_propagation();
                    dnd.hover(Some(Over::Conn(id)));
                }
            },
            onclick: {
                let conn = conn.clone();
                move |_| {
                    if !dnd.swallow_click() {
                        activate(state, conn.clone(), expanded);
                    }
                }
            },
            onkeydown: {
                let conn = conn.clone();
                move |e: KeyboardEvent| {
                    if e.key() == Key::Enter {
                        activate(state, conn.clone(), expanded);
                    }
                }
            },
            span { class: icon_class, title: "{conn.engine.label()}",
                if connecting {
                    Icon { icon: LdLoaderCircle, class: "spin" }
                } else if error.is_some() && !connected {
                    Icon { icon: LdCircleAlert }
                } else {
                    {engine_icon(conn.engine)}
                }
            }
            span { class: "conn-name", "{conn.display_name()}" }
            span { class: "item-actions",
                ColorPicker { id, current: conn.color.clone() }
                button {
                    class: "icon-btn",
                    title: "Edit connection",
                    onclick: {
                        let conn = conn.clone();
                        move |e| {
                            e.stop_propagation();
                            state.open(conn.clone());
                        }
                    },
                    Icon { icon: LdPencil }
                }
                if connected {
                    button {
                        class: "icon-btn",
                        title: "Disconnect",
                        onclick: move |e| {
                            e.stop_propagation();
                            state.disconnect(id);
                        },
                        Icon { icon: LdUnplug }
                    }
                }
            }
            if connected {
                span {
                    class: if expanded() { "chevron open" } else { "chevron" },
                    title: if expanded() { "Hide databases" } else { "Show databases" },
                    onclick: move |e| {
                        e.stop_propagation();
                        expanded.toggle();
                    },
                    Icon { icon: LdChevronRight }
                }
            }
        }
        if let (Some(e), false) = (error, connected) {
            div { class: "tree-note err conn-error", "{e}" }
        }
        if connected {
            Collapse { open: expanded(),
                DatabaseList { conn: id }
            }
        }
    }
}

/// Connect if needed, then show the connection's databases and its default database's tables.
fn activate(state: AppState, conn: ConnConfig, mut expanded: Signal<bool>) {
    let AppState { mut focused, mut form_open, mut selected_db, .. } = state;
    let id = conn.id;
    expanded.set(true);
    form_open.set(false);
    if state.sessions.peek().contains_key(&id) {
        focused.set(Some(id));
        let showing_other = selected_db.peek().as_ref().is_none_or(|(c, _)| *c != id);
        if let (true, Some(db)) = (showing_other, conn.default_database()) {
            selected_db.set(Some((id, db)));
        }
    } else {
        dioxus::dioxus_core::spawn_forever(async move {
            // Failures are shown under the item via `connect_errors`.
            let _ = state.connect(conn).await;
        });
    }
}

/// Inline project name editor. Enter or blur saves, Escape cancels.
/// Palette button that opens a row of colour swatches for a project or connection.
#[component]
fn ColorPicker(id: u64, current: Option<String>) -> Element {
    let state = use_context::<AppState>();
    let mut open = use_signal(|| false);
    // The native colour dialog takes the pointer away; keep the strip (and its input) mounted meanwhile.
    let mut custom = use_signal(|| false);
    let mut button = use_signal(|| None::<std::rc::Rc<MountedData>>);
    // Viewport position for the strip: right of the button, vertically centred on it.
    let mut pos = use_signal(|| (0.0, 0.0));
    let mut pick = move |color: Option<String>| {
        state.update(|d| d.set_color(id, color));
        open.set(false);
        custom.set(false);
    };
    let is_custom = current.as_deref().is_some_and(|c| !COLORS.iter().any(|(_, h)| *h == c));
    let custom_value = current.clone().unwrap_or_else(|| "#b56576".into());

    rsx! {
        span {
            class: "color-picker",
            // Keep clicks here from connecting, toggling the project or starting a drag.
            onmousedown: move |e| e.stop_propagation(),
            onclick: move |e| e.stop_propagation(),
            onmouseleave: move |_| {
                if !custom() {
                    open.set(false);
                }
            },
            button {
                class: if open() { "icon-btn on" } else { "icon-btn" },
                title: "Colour",
                onmounted: move |e| button.set(Some(e.data())),
                onclick: move |_| {
                    custom.set(false);
                    if open() {
                        open.set(false);
                        return;
                    }
                    let Some(el) = button() else { return };
                    spawn(async move {
                        if let Ok(r) = el.get_client_rect().await {
                            pos.set((
                                r.origin.x + r.size.width + 6.0,
                                r.origin.y + r.size.height / 2.0,
                            ));
                            open.set(true);
                        }
                    });
                },
                Icon { icon: LdPalette }
            }
            if open() {
                span {
                    class: "swatches",
                    role: "listbox",
                    style: "left: {pos().0}px; top: {pos().1}px",
                    for (name, hex) in COLORS {
                        button {
                            class: if current.as_deref() == Some(hex) { "swatch on" } else { "swatch" },
                            style: "background: {hex}",
                            title: "{name}",
                            onclick: move |_| pick(Some(hex.to_string())),
                        }
                    }
                    label {
                        class: if is_custom { "swatch custom on" } else { "swatch custom" },
                        style: if is_custom { "background: {custom_value}" },
                        title: "Custom colour",
                        input {
                            r#type: "color",
                            value: "{custom_value}",
                            onclick: move |_| custom.set(true),
                            onchange: move |e| pick(Some(e.value())),
                        }
                    }
                    button {
                        class: "swatch none",
                        title: "No colour",
                        onclick: move |_| pick(None),
                        Icon { icon: LdBan }
                    }
                }
            }
        }
    }
}

#[component]
fn RenameInput(id: u64, name: String, renaming: Signal<Option<u64>>) -> Element {
    let state = use_context::<AppState>();
    let mut value = use_signal(|| name.clone());

    rsx! {
        input {
            class: "rename",
            value: "{value}",
            onmounted: move |e| async move {
                let _ = e.set_focus(true).await;
            },
            onclick: move |e| e.stop_propagation(),
            onmousedown: move |e| e.stop_propagation(),
            oninput: move |e| value.set(e.value()),
            onkeydown: move |e| match e.key() {
                Key::Enter => {
                    state.update(|d| d.rename_project(id, &value.read()));
                    renaming.set(None);
                }
                Key::Escape => renaming.set(None),
                _ => {}
            },
            onblur: move |_| {
                if renaming() == Some(id) {
                    state.update(|d| d.rename_project(id, &value.read()));
                    renaming.set(None);
                }
            },
        }
    }
}

/// Undecorated desktop windows have no title bar, so the brand row moves the window.
fn drag_window() {
    #[cfg(feature = "desktop")]
    dioxus::desktop::window().drag();
}
