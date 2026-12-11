//! Running the window's commands (menu items and their shortcuts, see
//! `shortcuts`), and keeping the menu bar and key bindings in step with the
//! chosen shortcut scheme.

use gpui::{Context, Window};
use wrk::frontend;
use wrk::keymap::{GlobalAction, KeyMap};
use wrk::pane::Focus;

use crate::config::{DEFAULT_FONT_SIZE, Shortcuts};
use crate::shortcuts::{self, Command};
use crate::workspace::Workspace;

impl Workspace {
    /// Something on screen takes the keyboard for itself (a dialog, the
    /// review, an image viewer, the hook offer).
    fn overlay_has_keyboard(&self) -> bool {
        self.hooks_offer
            || self.image_view.is_some()
            || self.app.modal.is_some()
            || self.app.review.is_some()
            || self.app.image_viewer.is_some()
    }

    /// The add-project dialog is up.
    pub fn add_dialog_open(&self) -> bool {
        matches!(self.app.modal, Some(wrk::ui::ModalState::Add(_)))
    }

    pub fn run_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.app.info = None;
        // ⌘O (Open document's chord) is Browse… while the add dialog is up;
        // Browse… does nothing anywhere else.
        if matches!(cmd, Command::OpenDocument | Command::BrowseFolder) && self.add_dialog_open() {
            self.browse_for_project_dir(cx);
            return;
        }
        if cmd == Command::BrowseFolder {
            return;
        }
        if !cmd.works_over_overlays() && self.overlay_has_keyboard() {
            return;
        }
        // A widget on screen keeps the keyboard, bar the keys the core lets
        // through to it (its own toggle, the notification keys).
        if self.app.widgets.shown.is_some()
            && !cmd.works_over_overlays()
            && !matches!(
                cmd,
                Command::Widgets | Command::OpenNotification | Command::ClearNotification
            )
        {
            return;
        }

        if let Some(index) = cmd.session_index() {
            let tabs = self.app.active_session().map_or(0, |s| s.tabs.len());
            if index < tabs {
                frontend::show_tab(&mut self.app, index);
                self.app.focus = Focus::Claude;
            }
        } else if let Some(action) = cmd.global() {
            self.run_global(action);
        } else {
            self.run_window_command(cmd, window, cx);
        }
        self.app.refresh_sidebar();
        cx.notify();
    }

    fn run_global(&mut self, action: GlobalAction) {
        match action {
            // ⌘Q with the quit dialog up confirms it, as pressing it twice
            // does in Terminal.
            GlobalAction::Quit
                if matches!(self.app.modal, Some(wrk::ui::ModalState::ConfirmQuit(_))) =>
            {
                self.app.modal = None;
                self.app.should_quit = true;
                return;
            }
            // The core's Alt+n only opens a session from the agent pane, so
            // it can't steal the key from a shell program; ⌘T is the
            // window's, so it works from anywhere.
            GlobalAction::NewClaudeTab => {
                if self.app.active_project_name.is_none() {
                    self.app.info = Some("open a project first".into());
                    return;
                }
                self.app.focus = Focus::Claude;
            }
            GlobalAction::CloseClaudeTab
            | GlobalAction::PrevClaudeTab
            | GlobalAction::NextClaudeTab
                if self.app.active_session().is_none() =>
            {
                return;
            }
            _ => {}
        }
        frontend::run_global(&mut self.app, action, self.body);
    }

    fn run_window_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        match cmd {
            Command::About => self.show_about(),
            Command::OpenSettings => self.settings_open = !self.settings_open,
            Command::HelpShortcuts => self.settings_open = true,
            Command::InstallHooks => self.install_hooks(cx),
            Command::Hide => cx.hide(),
            Command::HideOthers => cx.hide_other_apps(),
            Command::ShowAll => cx.unhide_other_apps(),
            Command::HelpRepository => cx.open_url(shortcuts::REPOSITORY),
            Command::AddProject => {
                self.app.sidebar_hidden = false;
                self.app.focus = Focus::Projects;
                wrk::frontend::add_project(&mut self.app);
                self.app.refresh_sidebar();
                cx.notify();
            }
            Command::FilterProjects => {
                self.app.sidebar_hidden = false;
                self.app.focus = Focus::Projects;
                self.app.sidebar.start_filter();
                self.app.refresh_sidebar();
                cx.notify();
            }
            Command::EditCopy => self.copy_selection(cx),
            Command::EditPaste => self.paste_clipboard(cx),
            Command::FontBigger => self.set_font_size(self.config.font_size() + 1.0, window),
            Command::FontSmaller => self.set_font_size(self.config.font_size() - 1.0, window),
            Command::FontReset => self.set_font_size(DEFAULT_FONT_SIZE, window),
            Command::ToggleFullScreen => window.toggle_fullscreen(),
            Command::Minimize => window.minimize_window(),
            Command::Zoom => window.zoom_window(),
            Command::ScrollLineUp => self.scroll_focused(|_| 1),
            Command::ScrollLineDown => self.scroll_focused(|_| -1),
            Command::ScrollPageUp => self.scroll_focused(|rows| rows - 1),
            Command::ScrollPageDown => self.scroll_focused(|rows| -(rows - 1)),
            Command::ScrollToTop => self.scroll_focused(|_| i32::MAX / 2),
            Command::ScrollToBottom => {
                if let Some(target) = self.focused_pane_target()
                    && let Some(pane) = self.pane(target)
                {
                    pane.scroll_to_bottom();
                }
            }
            // Core actions and session numbers are handled by the caller.
            _ => {}
        }
    }

    /// Scrolls the focused terminal's scrollback by `lines(rows)` lines
    /// (positive is back in time).
    fn scroll_focused(&self, lines: impl Fn(i32) -> i32) {
        if let Some(target) = self.focused_pane_target()
            && let Some(pane) = self.pane(target)
        {
            pane.scroll(lines(pane.size().0 as i32));
        }
    }

    fn show_about(&mut self) {
        let version = env!("CARGO_PKG_VERSION");
        #[cfg(target_os = "macos")]
        crate::macos::show_about_panel(
            shortcuts::APP_NAME,
            version,
            "Concurrent coding-agent sessions, one per project.",
        );
        #[cfg(not(target_os = "macos"))]
        {
            self.app.info = Some(format!("{} {version}", shortcuts::APP_NAME));
        }
    }

    /// Re-applies the shortcut scheme: the core's keymap (rebuilt from
    /// `settings.toml`, then handed over for the mac scheme), the window's
    /// key bindings, and the menu bar.
    pub fn apply_shortcuts(&mut self, cx: &mut Context<Self>) {
        let (mut keymap, _) = KeyMap::build(&self.app.settings.keys.global);
        shortcuts::apply_to_keymap(&mut keymap, self.config.shortcuts);
        self.app.keymap = keymap;
        cx.clear_key_bindings();
        cx.bind_keys(shortcuts::bindings(self.config.shortcuts));
        self.menu_signature = None;
        self.refresh_menus(cx);
    }

    /// Rebuilds the menu bar when what it lists changed (the shown project's
    /// sessions, whether PRs are tracked).
    pub fn refresh_menus(&mut self, cx: &mut Context<Self>) {
        let sessions: Vec<String> = self
            .app
            .active_session()
            .map(|s| s.tabs.iter().map(|t| t.name().to_string()).collect())
            .unwrap_or_default();
        let prs = self.app.prs.enabled;
        let signature = format!("{prs}\u{0}{}", sessions.join("\u{0}"));
        if self.menu_signature.as_deref() == Some(signature.as_str()) {
            return;
        }
        self.menu_signature = Some(signature);
        cx.set_menus(shortcuts::menus(&sessions, prs));
    }

    /// What the Option key now held means, for `keys::to_key_event`.
    pub fn key_options(&self) -> crate::keys::KeyOptions {
        #[cfg(target_os = "macos")]
        {
            let option_is_meta = match self.config.shortcuts {
                Shortcuts::Standard => true,
                Shortcuts::Mac => {
                    let (left, right) = crate::macos::option_keys();
                    self.config.option_as_alt.is_meta(left, right)
                }
            };
            crate::keys::KeyOptions {
                mac: true,
                option_is_meta,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = Shortcuts::Mac;
            crate::keys::KeyOptions::PLAIN
        }
    }
}
