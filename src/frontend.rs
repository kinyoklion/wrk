//! The seam a frontend other than the TUI drives: the GUI (`crates/gui`).
//!
//! The TUI's event loop is `before_draw` → draw → resize → `after_draw` →
//! input → `after_input`. [`Runtime`] holds what that loop owns (the IPC
//! socket, the `projects.toml` watcher) and runs the same per-tick work for any
//! frontend, so behaviour never forks between the two. The rest of this module
//! wraps the core's input handlers and helpers that a frontend calls but that
//! are not otherwise public: keys and pastes go through exactly the handlers the
//! TUI uses.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use anyhow::Result;
use crossterm::event::{KeyEvent, MouseEvent};
use ratatui::layout::Rect;

use crate::pane::Focus;
use crate::pane::terminal::PtyPane;
use crate::settings::Settings;
use crate::store::LayoutMode;
use crate::{App, ClaudeTab, ExitedAgent, Tab, ipc, review, settings, store};

/// What the TUI's event loop owns besides the [`App`]: the IPC socket and the
/// `projects.toml` watcher. Dropping it removes the socket file.
pub struct Runtime {
    watch_rx: Option<Receiver<()>>,
    ipc_rx: Option<Receiver<ipc::Incoming>>,
    socket_path: Option<PathBuf>,
    /// Why the IPC socket couldn't be bound, if it couldn't. Non-fatal: `wrk
    /// view` falls back to the pager and hook status pushes are dropped.
    pub socket_error: Option<String>,
}

impl Runtime {
    /// Sweep stale runtime artifacts, bind this instance's socket (exported to
    /// every pane as `WRK_SOCK`), and start watching `projects.toml`.
    pub fn start(app: &mut App) -> Self {
        // Reclaim runtime artifacts leaked by instances that exited uncleanly
        // (sockets and review-comment mirrors whose owning pid is gone), so
        // stale files don't accumulate or feed a later `wrk review end` old
        // comments.
        ipc::sweep_stale_sockets();
        review::sweep_stale_mirrors();

        let (socket_path, ipc_rx, socket_error) = match ipc::serve() {
            Ok((p, rx)) => (Some(p), Some(rx), None),
            Err(e) => (None, None, Some(e.to_string())),
        };
        app.socket_path = socket_path.clone();
        app.plugins.set_wrk_sock(socket_path.as_deref());
        Runtime {
            watch_rx: crate::spawn_watcher().ok(),
            ipc_rx,
            socket_path,
            socket_error,
        }
    }

    /// What runs before each frame: plugin listings, PR polling, attaching
    /// listed tabs as they're shown, and the sidebar rebuild.
    pub fn before_draw(app: &mut App) {
        app.poll_remote();
        app.tick_prs();
        app.tick_plugin_list();
        app.ensure_remote_panes();
        app.refresh_sidebar();
    }

    /// What runs after each frame: reload `projects.toml` when it changed,
    /// drain IPC requests (`wrk view`, hooks, reviews, prompts, the API) and
    /// finished plugin jobs, and age prompts, submits, notifications and
    /// widgets. Returns whether any external event arrived, so a frontend that
    /// repaints on demand knows to.
    pub fn after_draw(&self, app: &mut App, body: Rect) -> bool {
        let mut happened = false;
        let mut reload = false;
        if let Some(rx) = &self.watch_rx {
            while rx.try_recv().is_ok() {
                reload = true;
            }
        }
        if reload {
            happened = true;
            let _ = app.reload_store();
        }
        if let Some(rx) = &self.ipc_rx {
            while let Ok(incoming) = rx.try_recv() {
                happened = true;
                app.handle_incoming(incoming, body);
            }
        }
        app.tick_prompts();
        happened |= app.tick_forwards();
        let now = Instant::now();
        happened |= app.tick_inbox(now);
        app.flush_pending_submits(now);
        app.notifications.expire(now);
        app.tick_widgets(body);
        while let Some(event) = app.plugins.try_recv() {
            happened = true;
            app.handle_plugin_event(event, body);
        }
        happened
    }

    /// What runs after input: hand what programs copied (OSC 52) to the
    /// clipboard, then reap exited agents in the shown project.
    pub fn after_input(app: &mut App, body: Rect) {
        crate::forward_copied(app);
        app.reap_active_session(body);
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        if let Some(p) = &self.socket_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

type ClipboardSink = Box<dyn Fn(&str, bool) + Send + Sync>;
static CLIPBOARD_SINK: OnceLock<ClipboardSink> = OnceLock::new();

/// Send clipboard writes (a copied URL or PR link, what a pane's program
/// copied with OSC 52) to `sink` instead of the host terminal. `sink` gets the
/// text and whether it is for the primary selection. Set once, at startup.
pub fn set_clipboard_sink(sink: impl Fn(&str, bool) + Send + Sync + 'static) {
    let _ = CLIPBOARD_SINK.set(Box::new(sink));
}

/// Hand `text` to the frontend's clipboard sink, if one is set.
pub(crate) fn to_clipboard_sink(text: &str, primary: bool) -> bool {
    match CLIPBOARD_SINK.get() {
        Some(sink) => {
            sink(text, primary);
            true
        }
        None => false,
    }
}

/// Load `projects.toml` and `settings.toml` into a new [`App`], as the TUI
/// does at launch. A broken `settings.toml` falls back to defaults, with the
/// reason as the app's first error.
pub fn load_app() -> Result<App> {
    let store = store::load()?;
    let (settings, warning) = match settings::load() {
        Ok(s) => (s, None),
        Err(e) => (
            Settings::default(),
            Some(format!("settings.toml: {e}; using defaults")),
        ),
    };
    let mut app = App::new(store, settings);
    if let Some(w) = warning {
        crate::push_error(&mut app.error, w);
    }
    Ok(app)
}

/// An [`App`] with no projects and default settings, for when
/// `projects.toml` can't be read (the frontend says why).
pub fn load_app_empty() -> App {
    App::new(store::ProjectStore::default(), Settings::default())
}

/// A key, exactly as the TUI handles it: modals, the review, widgets, global
/// shortcuts, the sidebar, then the focused pane.
pub fn key(app: &mut App, key: KeyEvent, body: Rect) -> Result<()> {
    crate::handle_key(app, key, body)
}

/// Whether a one-line text field (`ui::input::TextInput`) has the keyboard:
/// the focused field of an open dialog, or the sidebar filter while it is
/// being edited. Mirrors `handle_key`'s routing, so a key the frontend sends
/// while this holds reaches that field.
pub fn text_field_focused(app: &App) -> bool {
    if app.image_viewer.is_some() || app.review.is_some() {
        return false;
    }
    if let Some(modal) = &app.modal {
        return modal.text_field_focused();
    }
    app.widgets.shown.is_none() && app.focus == Focus::Projects && app.sidebar.filter_editing()
}

/// A paste, exactly as the TUI handles a bracketed paste: into a modal's
/// input, the sidebar filter, a widget, or the focused pane (offering to send
/// dropped files to a plugin's session).
pub fn paste(app: &mut App, text: String, body: Rect) {
    crate::handle_paste(app, text, body)
}

/// Encode a mouse event for the program in `pane` (`col`/`row` are 1-based
/// cells within it) and write it, when the program asked for mouse reports.
/// Returns whether it was sent.
pub fn forward_mouse(pane: &mut PtyPane, event: MouseEvent, col: u16, row: u16) -> bool {
    let mode = pane.mouse_mode();
    if !mode.any() {
        return false;
    }
    let bytes = crate::pane::mouse_to_bytes(event, col, row, mode);
    if bytes.is_empty() {
        return false;
    }
    pane.write(&bytes).is_ok()
}

/// Paste `text` straight into `pane`, bracketed when the program enabled it.
pub fn paste_into(pane: &mut PtyPane, text: &str) {
    let payload = crate::normalize_paste(text);
    let bytes = crate::paste_bytes(pane, &payload);
    let _ = pane.write(&bytes);
    pane.scroll_to_bottom();
}

/// Open the sidebar's selected row: its project, and a session row's tab.
pub fn open_selected(app: &mut App, body: Rect) {
    app.open_selected(body);
}

/// Open the add-project dialog (the sidebar's `+` beside the filter).
pub fn add_project(app: &mut App) {
    app.open_add_project();
}

/// `+` on sidebar row `index` (a group heading): a plugin's create form, or
/// adding a local project.
pub fn add_in_group(app: &mut App, index: usize) {
    app.sidebar.state.select(Some(index));
    app.add_in_selected_group();
}

/// Open project `name` (spawning what isn't running), showing tab `tab`.
pub fn open_project(app: &mut App, name: &str, tab: Option<usize>, body: Rect) {
    app.open_project(name, tab, body);
}

/// Show tab `index` of the shown project and focus the primary pane.
pub fn show_tab(app: &mut App, index: usize) {
    if let Some(session) = app.active_session_mut()
        && index < session.tabs.len()
    {
        session.active_tab = index;
        app.focus = Focus::Claude;
    }
}

/// Close the shown tab, as `Alt+w` does.
pub fn close_active_tab(app: &mut App) {
    app.close_active_tab();
}

/// Close the tab `target` names (a [`MenuTarget::Session`]), showing it
/// first, as its context menu's "Close tab" does.
///
/// [`MenuTarget::Session`]: crate::menu::MenuTarget::Session
pub fn close_tab(app: &mut App, target: &crate::menu::MenuTarget, body: Rect) {
    app.run_menu_command(target, crate::menu::MenuCommand::CloseTab, body);
}

/// Ask to quit (a confirmation dialog unless `confirm_quit = false`).
/// Run a global action as its shortcut would (a menu item, a frontend's own
/// key). Returns `false` when it didn't apply here, as the key handler would
/// then pass the key on.
pub fn run_global(app: &mut App, action: crate::keymap::GlobalAction, body: Rect) -> bool {
    crate::dispatch_global_action(app, action, body)
}

pub fn request_quit(app: &mut App) {
    app.request_quit();
}

/// Switch the shown project between Split and Tabbed (persisted per project).
pub fn set_layout_mode(app: &mut App, mode: LayoutMode) {
    app.set_layout_mode(mode);
}

/// Open `path` as a document tab in project `project`.
pub fn open_document(app: &mut App, project: &str, path: PathBuf) -> Result<()> {
    app.add_markdown_tab(project, path)
}

/// Show widget `name` (starting it if needed), or hide the one on screen.
pub fn show_widget(app: &mut App, name: &str, body: Rect) -> Result<(), String> {
    app.show_widget(name, body)
}

pub fn hide_widget(app: &mut App) {
    app.hide_widget();
}

/// Start the widgets configured to `autostart`, hidden.
pub fn autostart_widgets(app: &mut App, body: Rect) {
    app.autostart_widgets(body);
}

/// Show what the newest notification points at, and dismiss it. False when
/// there is none.
pub fn open_notification(app: &mut App, body: Rect) -> bool {
    app.open_notification(body)
}

/// Show what notification `id` points at and dismiss it, as opening its
/// banner does (its desktop notification was clicked). False when it is no
/// longer up.
pub fn open_notification_id(app: &mut App, id: u64, body: Rect) -> bool {
    app.open_notification_id(id, body)
}

/// What desktop notifications should follow since the last call: banners
/// posted and taken down. Empty while `[notifications] desktop` is off, so a
/// frontend can pass everything it gets on.
pub fn desktop_events(app: &mut App) -> Vec<crate::notifications::DesktopEvent> {
    let events = app.notifications.take_desktop_events();
    if app.settings.notifications.desktop() {
        events
    } else {
        Vec::new()
    }
}

/// Open the pull-request list (`Alt+g`).
pub fn open_pr_list(app: &mut App) {
    app.open_pr_list();
}

/// Open the tab picker for a new tab in the shown project (`Alt+n`).
pub fn new_tab(app: &mut App, body: Rect) -> bool {
    app.focus = Focus::Claude;
    crate::dispatch_global_action(app, crate::keymap::GlobalAction::NewClaudeTab, body)
}

/// The status bar's context hints, most detailed first (the TUI shows the
/// longest that fits).
pub fn hint_tiers(app: &App) -> Vec<String> {
    crate::ui::hint_tiers(app)
}

/// What the primary pane shows when the shown agent tab has no terminal:
/// starting, attaching, a failed attach, a session that ended.
pub fn agent_placeholder(app: &App, tab: &ClaudeTab) -> String {
    let project = app.active_project();
    let plugin = project.and_then(|p| p.plugin.as_deref());
    let remote = project.is_some_and(|p| p.is_remote());
    crate::ui::agent_placeholder(tab, plugin, remote)
}

/// What the shell pane shows while it has no terminal.
pub fn shell_placeholder(app: &App) -> String {
    crate::ui::shell_placeholder(app)
}

/// The shown agent tab's terminal after its process exited, and how it ended.
pub fn shown_exited_agent(app: &App) -> Option<(&ClaudeTab, &ExitedAgent)> {
    crate::ui::shown_exited_agent(app)
}

/// The status of an agent tab, as its sidebar dot shows it.
pub fn tab_status(app: &App, project: &str, tab: &Tab) -> crate::ui::projects::ProjectStatus {
    match tab {
        Tab::Claude(t) => match app.project(project) {
            Some(p) => crate::ui::agent_status(p, t),
            None => crate::ui::tab_status(t),
        },
        Tab::Markdown(_) => crate::ui::projects::ProjectStatus::None,
    }
}

/// Mirror the review's comments to disk for `wrk review end` (after a change
/// the frontend made directly, such as a mouse edit).
pub fn persist_review_comments(app: &App) {
    app.persist_review_comments();
}

/// Open `url` in the desktop's browser.
pub fn open_url(url: &str) {
    crate::open_url(url)
}

/// Open link `url` shown in the `from` pane of the active project (the
/// agent tab on screen or the shell): a sign-in link from a plugin session
/// gets its callback forwarded to that session first.
pub fn open_link(app: &mut App, url: &str, from: Focus) {
    app.open_link(url, from)
}

/// Whether `install-hooks` would change anything for an enabled harness.
pub fn hooks_outdated(settings: &Settings) -> bool {
    crate::hooks_outdated(settings)
}

/// Install hooks and skills for every enabled harness, as `wrk install-hooks`.
pub fn install_hooks(settings: &Settings) -> Result<()> {
    crate::install_hooks_for(settings)
}

/// Expand a leading `~` the way the add-project dialog does.
pub fn expand_tilde(input: &str) -> PathBuf {
    crate::expand_tilde(input)
}

/// The quoted, space-separated form of `paths` that a terminal types for
/// dropped files: what a paste of them looks like.
pub fn dropped_paste(paths: &[&Path]) -> String {
    let paths: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    crate::transfer::typed_paths(&paths)
}
