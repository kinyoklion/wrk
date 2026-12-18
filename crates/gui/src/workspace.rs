//! The window: wrk's [`App`] driven by a 16 ms tick and drawn with GPUI.
//!
//! Behaviour lives in the core. This view translates window input into the
//! calls the TUI makes (keys go through the TUI's own handler), sizes each
//! pane's PTY to the element it is painted in, and draws the state. The pieces
//! of the drawing are in sibling modules: `chrome` (header, status bar,
//! controls), `sidebar`, `panes` (tabs, terminals), `document` (markdown),
//! `dialogs` (the core's modals, settings), `review` and `overlay`.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gpui::{
    Bounds, ClipboardItem, Context, Decorations, ExternalPaths, FocusHandle, KeyDownEvent,
    MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Subscription, Window,
    WindowBackgroundAppearance, div, prelude::*, px,
};
use ratatui::layout::Rect;
use wrk::frontend::{self, Runtime};
use wrk::notifications::DesktopEvent;
use wrk::pane::Focus;
use wrk::pane::terminal::PtyPane;
use wrk::{App, Tab};

use crate::config::{self, DEFAULT_FONT_SIZE, GuiConfig};
use crate::document::DocCache;
use crate::notify::Shown;
use crate::overlay::ImageView;
use crate::terminal::CellMetrics;
use crate::theme::{Panel, Theme, UI_FONT};

pub const HEADER_HEIGHT: f32 = 44.0;
pub const STATUS_HEIGHT: f32 = 28.0;
pub const TABS_HEIGHT: f32 = 36.0;
/// Pixels per sidebar "column": the core keeps the sidebar's width in
/// columns (Alt+[ / Alt+] step it by 2), as the TUI does.
pub const SIDEBAR_COLUMN: f32 = 10.0;
const TICK: Duration = Duration::from_millis(16);
/// Repaint at least this often, so status dots and ages stay current.
const IDLE_REPAINT: Duration = Duration::from_millis(250);

/// A terminal the mouse can act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneTarget {
    Agent,
    Shell,
    Widget,
}

impl PaneTarget {
    pub fn focus(self) -> Option<Focus> {
        match self {
            PaneTarget::Agent => Some(Focus::Claude),
            PaneTarget::Shell => Some(Focus::Shell),
            PaneTarget::Widget => None,
        }
    }
}

/// What a held mouse button is doing.
#[derive(Clone, Copy, Debug)]
pub enum Drag {
    /// Selecting text in a terminal.
    Select(PaneTarget),
    /// Forwarding a drag to a program that asked for mouse reports.
    Report(PaneTarget, MouseButton),
    /// Resizing the sidebar.
    SidebarEdge,
    /// Moving the divider between the agent and shell panes.
    Split,
}

/// Where each terminal was last painted, for sizing PTYs and mapping the
/// mouse to cells.
#[derive(Default, Clone)]
pub struct PaneBounds {
    pub agent: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub shell: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub widget: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The area both panes share (for the split divider).
    pub panes: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl PaneBounds {
    /// Forget every slot: a terminal painted this frame sets its own again,
    /// so a pane that is no longer drawn has no bounds.
    pub fn clear(&self) {
        self.agent.set(None);
        self.shell.set(None);
        self.widget.set(None);
        self.panes.set(None);
    }

    pub fn of(&self, target: PaneTarget) -> Option<Bounds<Pixels>> {
        match target {
            PaneTarget::Agent => self.agent.get(),
            PaneTarget::Shell => self.shell.get(),
            PaneTarget::Widget => self.widget.get(),
        }
    }
}

/// Where a terminal link is drawn: each viewport row it is on, with its
/// columns there.
pub type LinkSpans = Vec<(usize, std::ops::Range<usize>)>;

pub struct Workspace {
    pub app: App,
    runtime: Runtime,
    pub config: GuiConfig,
    pub focus: FocusHandle,
    pub settings_open: bool,
    /// The launch-time offer to install new agent hooks.
    pub hooks_offer: bool,
    pub metrics: Option<CellMetrics>,
    pub bounds: PaneBounds,
    /// The window in cells, as the core's `body` rect.
    pub body: Rect,
    pub drag: Option<Drag>,
    /// The terminal under the pointer, and the link in it underlined while
    /// the link modifier is held (its viewport rows, each with its columns
    /// there — a wrapped link takes several): ⌘+click on a Mac, Ctrl+click
    /// elsewhere, opens it.
    pub pointer_pane: Option<PaneTarget>,
    pub link_hover: Option<(PaneTarget, LinkSpans)>,
    /// Where the open context menu was asked for (window coordinates).
    pub menu_at: Option<gpui::Point<Pixels>>,
    /// The window's size, as last laid out.
    pub viewport: gpui::Size<Pixels>,
    pub docs: DocCache,
    pub image_view: Option<ImageView>,
    /// Pixel scroll not yet a whole line, per terminal.
    pub wheel_rest: f32,
    clipboard_rx: Receiver<(String, bool)>,
    /// Banners as desktop notifications while the window isn't focused.
    notifier: crate::notify::DesktopNotifier,
    background: Option<WindowBackgroundAppearance>,
    /// The window blur radius last set (macOS draws the blur itself).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    blur_applied: Option<u32>,
    /// What the menu bar was built from, so it is rebuilt only on change.
    pub menu_signature: Option<String>,
    /// When the window was last moved or resized, until that is saved.
    bounds_changed: Option<Instant>,
    last_generations: Vec<u64>,
    last_repaint: Instant,
    autostarted: bool,
    /// A folder chooser opened by the add dialog's Browse… is up.
    pub browsing: bool,
    _appearance: Subscription,
    _bounds: Subscription,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut app = frontend::load_app().unwrap_or_else(|e| {
            // projects.toml unreadable: run with nothing listed, say why.
            let mut app = wrk::frontend::load_app_empty();
            app.error = Some(format!("projects.toml: {e}"));
            app
        });
        let runtime = Runtime::start(&mut app);
        // `resize_panes` sizes the shown widget from where it was painted.
        app.widgets.sized_by_frontend = true;
        if let Some(e) = &runtime.socket_error {
            app.error = Some(format!(
                "IPC socket unavailable ({e}): `wrk view` and hook status won't reach this window"
            ));
        }

        // Copies in the core (a PR link, a URL, what a pane's program copied
        // with OSC 52) come here instead of the terminal's stdout.
        let (tx, clipboard_rx) = channel();
        let tx = std::sync::Mutex::new(tx);
        frontend::set_clipboard_sink(move |text, primary| {
            if let Ok(tx) = tx.lock() {
                let _ = tx.send((text.to_string(), primary));
            }
        });

        let hooks_offer =
            app.settings.offer_hook_install && frontend::hooks_outdated(&app.settings);

        // The shortcut scheme: the core's keymap hands the mac scheme's
        // commands over to the window's ⌘ bindings (see `shortcuts`).
        let config = config::load();
        crate::shortcuts::apply_to_keymap(&mut app.keymap, config.shortcuts);
        cx.bind_keys(crate::shortcuts::bindings(config.shortcuts));

        let focus = cx.focus_handle();
        window.focus(&focus);
        let bounds = cx.observe_window_bounds(window, |this: &mut Self, _, _| {
            this.bounds_changed = Some(Instant::now());
        });
        // Closing the window quits wrk, so it asks first as quitting does
        // (`confirm_quit`); the tick closes it once the core says to quit.
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = this.update(cx, |this, cx| {
                frontend::request_quit(&mut this.app);
                cx.notify();
            });
            false
        });
        let appearance = cx.observe_window_appearance(window, |this: &mut Self, _, cx| {
            this.docs.clear();
            cx.notify();
        });

        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this
                    .update_in(cx, |this, window, cx| this.tick(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Workspace {
            app,
            runtime,
            config,
            focus,
            settings_open: false,
            hooks_offer,
            metrics: None,
            bounds: PaneBounds::default(),
            body: Rect::new(0, 0, 160, 48),
            drag: None,
            pointer_pane: None,
            link_hover: None,
            menu_at: None,
            viewport: gpui::size(px(1280.0), px(800.0)),
            docs: DocCache::default(),
            image_view: None,
            wheel_rest: 0.0,
            clipboard_rx,
            notifier: crate::notify::DesktopNotifier::start(),
            background: None,
            blur_applied: None,
            menu_signature: None,
            bounds_changed: None,
            last_generations: Vec::new(),
            last_repaint: Instant::now(),
            autostarted: false,
            browsing: false,
            _appearance: appearance,
            _bounds: bounds,
        }
    }

    pub fn initial_background(config: &GuiConfig) -> WindowBackgroundAppearance {
        let theme = Theme::new(true, |p| config.glass(p));
        see_through_background(theme.any_see_through())
    }

    pub fn theme(&self, window: &Window) -> Theme {
        let dark = self.config.appearance.is_dark(window.appearance());
        Theme::new(dark, |p| self.config.glass(p))
    }

    pub fn save_config(&self) {
        config::save(&self.config);
    }

    // ------------------------------------------------------------------ tick

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.autostarted && self.metrics.is_some() {
            self.autostarted = true;
            frontend::autostart_widgets(&mut self.app, self.body);
        }
        Runtime::before_draw(&mut self.app);
        self.resize_panes();
        let mut changed = self.runtime.after_draw(&mut self.app, self.body);
        Runtime::after_input(&mut self.app, self.body);

        if self.notify_desktop(window, cx) {
            changed = true;
        }

        while let Ok((text, primary)) = self.clipboard_rx.try_recv() {
            let item = ClipboardItem::new_string(text);
            if primary {
                crate::platform::write_to_primary(cx, item);
            } else {
                cx.write_to_clipboard(item);
            }
        }

        if self.app.should_quit {
            self.save_bounds(window);
            window.remove_window();
            cx.quit();
            return;
        }
        if self
            .bounds_changed
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(500))
        {
            self.save_bounds(window);
        }
        self.refresh_menus(cx);

        if self.docs.column_changed() {
            changed = true;
        }
        let generations = self.visible_generations();
        if generations != self.last_generations {
            self.last_generations = generations;
            changed = true;
        }
        if changed || self.last_repaint.elapsed() >= IDLE_REPAINT {
            self.last_repaint = Instant::now();
            cx.notify();
        }
    }

    /// Pass banners posted while the window isn't focused on to the desktop,
    /// and take down the ones that came down; act on any activated (raise the
    /// window and open what the banner points at). Returns whether anything
    /// was opened.
    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    fn notify_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        for event in frontend::desktop_events(&mut self.app) {
            match event {
                DesktopEvent::Posted {
                    id,
                    title,
                    body,
                    ttl,
                } => {
                    if !window.is_window_active() {
                        self.notifier.show(Shown {
                            id,
                            title,
                            body,
                            ttl,
                        });
                    }
                }
                DesktopEvent::Withdrawn(id) => self.notifier.withdraw(id),
            }
        }
        let mut opened = false;
        for id in self.notifier.activated() {
            // One whose banner already came down (macOS can't withdraw it)
            // has nothing to open, so it doesn't raise the window either.
            if frontend::open_notification_id(&mut self.app, id, self.body) {
                opened = true;
                // On macOS the window only comes forward with its app.
                #[cfg(target_os = "macos")]
                cx.activate(true);
                window.activate_window();
            }
        }
        opened
    }

    /// Remembers the window's size and position for the next launch (not
    /// while maximized or full screen: the normal size is what comes back).
    fn save_bounds(&mut self, window: &Window) {
        self.bounds_changed = None;
        if window.is_maximized() || window.is_fullscreen() {
            return;
        }
        let b = window.bounds();
        self.config.window_width = f32::from(b.size.width);
        self.config.window_height = f32::from(b.size.height);
        self.config.window_x = Some(f32::from(b.origin.x));
        self.config.window_y = Some(f32::from(b.origin.y));
        self.save_config();
    }

    /// Output counters of every terminal on screen.
    fn visible_generations(&self) -> Vec<u64> {
        let mut out = Vec::new();
        if let Some(session) = self.app.active_session() {
            for tab in session.claude_tabs() {
                out.push(tab.pane.as_ref().map_or(0, PtyPane::output_generation));
            }
            out.push(session.shell.as_ref().map_or(0, PtyPane::output_generation));
            out.push(session.tabs.len() as u64);
        }
        if let Some(w) = self.app.widgets.shown() {
            out.push(w.pane.output_generation());
        }
        out
    }

    /// Size the shown project's PTYs (every agent tab, as the TUI does, and
    /// the shell) and the shown widget to where they were last painted.
    fn resize_panes(&mut self) {
        let Some(metrics) = self.metrics.clone() else {
            return;
        };
        let agent = self.bounds.agent.get().map(|b| metrics.grid_size(b));
        let shell = self.bounds.shell.get().map(|b| metrics.grid_size(b));
        if let Some(session) = self.app.active_session_mut() {
            if let Some((rows, cols)) = agent {
                for tab in session.claude_tabs_mut() {
                    if let Some(p) = tab.pane.as_mut() {
                        let _ = p.resize(rows, cols);
                    }
                }
            }
            if let (Some((rows, cols)), Some(p)) = (shell, session.shell.as_mut()) {
                let _ = p.resize(rows, cols);
            }
        }
        if let Some(b) = self.bounds.widget.get() {
            let (rows, cols) = metrics.grid_size(b);
            if let Some(w) = self.app.widgets.shown_mut() {
                let _ = w.pane.resize(rows, cols);
            }
        }
    }

    // ----------------------------------------------------------------- panes

    pub fn pane(&self, target: PaneTarget) -> Option<&PtyPane> {
        match target {
            PaneTarget::Agent => {
                let session = self.app.active_session()?;
                match session.active_claude_tab()? {
                    tab if tab.pane.is_some() => tab.pane.as_ref(),
                    tab => tab.exited.as_ref().map(|e| &e.pane),
                }
            }
            PaneTarget::Shell => self.app.active_shell(),
            PaneTarget::Widget => self.app.widgets.shown().map(|w| &w.pane),
        }
    }

    pub fn pane_mut(&mut self, target: PaneTarget) -> Option<&mut PtyPane> {
        match target {
            PaneTarget::Agent => {
                let tab = self.app.active_session_mut()?.active_claude_tab_mut()?;
                match tab.pane.as_mut() {
                    Some(p) => Some(p),
                    None => tab.exited.as_mut().map(|e| &mut e.pane),
                }
            }
            PaneTarget::Shell => self.app.active_session_mut()?.shell.as_mut(),
            PaneTarget::Widget => self.app.widgets.shown_mut().map(|w| &mut w.pane),
        }
    }

    /// The terminal keyboard input goes to now.
    pub fn focused_pane_target(&self) -> Option<PaneTarget> {
        if self.app.widgets.shown.is_some() {
            return Some(PaneTarget::Widget);
        }
        match self.app.focus {
            Focus::Claude if !self.active_tab_is_document() => Some(PaneTarget::Agent),
            Focus::Shell => Some(PaneTarget::Shell),
            _ => None,
        }
    }

    pub fn active_tab_is_document(&self) -> bool {
        self.app
            .active_session()
            .and_then(|s| s.current())
            .is_some_and(Tab::is_markdown)
    }

    // ---------------------------------------------------------------- input

    /// Send a key to the core as if typed.
    pub fn send_key(&mut self, code: KeyCode, modifiers: KeyModifiers, cx: &mut Context<Self>) {
        let key = KeyEvent::new(code, modifiers);
        if let Err(e) = frontend::key(&mut self.app, key, self.body) {
            self.app.error = Some(e.to_string());
        }
        self.app.refresh_sidebar();
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        log::debug!("key down: {stroke:?}");
        let m = stroke.modifiers;
        let key = stroke.key.as_str();
        cx.stop_propagation();
        self.app.info = None;

        if self.hooks_offer {
            match key {
                "enter" | "y" => self.install_hooks(cx),
                "escape" | "n" => {
                    self.hooks_offer = false;
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        if self.settings_open && key == "escape" {
            self.settings_open = false;
            cx.notify();
            return;
        }
        if self.image_view.is_some() {
            self.image_key(key, cx);
            return;
        }
        // The quit dialog's Quit is its default button: Return presses it,
        // as in any Mac (or desktop) dialog. The core's own keys are y / n.
        if key == "enter" && matches!(self.app.modal, Some(wrk::ui::ModalState::ConfirmQuit(_))) {
            self.send_key(KeyCode::Char('y'), KeyModifiers::NONE, cx);
            return;
        }

        // The sidebar filter is a text field: Ctrl/Cmd+V pastes into it and
        // Ctrl/Cmd+C copies a selected query (Ctrl/Cmd+A, editing keys: core).
        if (m.control || m.platform)
            && !m.alt
            && !m.shift
            && self.app.modal.is_none()
            && self.app.review.is_none()
            && self.app.widgets.shown.is_none()
            && self.app.focus == Focus::Projects
            && self.app.sidebar.filter_editing()
        {
            match key {
                "v" => {
                    self.paste_clipboard(cx);
                    cx.notify();
                    return;
                }
                "c" => {
                    self.copy_selection(cx);
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }

        // The standard scheme's window shortcuts (none collide with the
        // TUI's Alt set). The mac scheme's are ⌘ chords bound as actions
        // (`shortcuts`), and there Ctrl belongs to the terminal.
        if self.config.shortcuts == crate::config::Shortcuts::Standard && m.control && !m.alt {
            let handled = match (key, m.shift) {
                ("c", true) => {
                    self.copy_selection(cx);
                    true
                }
                ("v", true) => {
                    self.paste_clipboard(cx);
                    true
                }
                (",", false) => {
                    self.settings_open = !self.settings_open;
                    true
                }
                ("=" | "+", _) => {
                    self.set_font_size(self.config.font_size() + 1.0, window);
                    true
                }
                ("-", false) => {
                    self.set_font_size(self.config.font_size() - 1.0, window);
                    true
                }
                ("0", false) => {
                    self.set_font_size(DEFAULT_FONT_SIZE, window);
                    true
                }
                // Browse… in the add-project dialog; Ctrl+O is the pane's
                // everywhere else.
                ("o", false) if !m.platform && self.add_dialog_open() => {
                    self.browse_for_project_dir(cx);
                    true
                }
                _ => false,
            };
            if handled {
                cx.notify();
                return;
            }
        }
        let overlay = self.app.modal.is_some()
            || self.app.review.is_some()
            || self.app.widgets.shown.is_some();
        if m.shift
            && !m.control
            && !m.alt
            && matches!(key, "pageup" | "pagedown")
            && !overlay
            && let Some(target) = self.focused_pane_target()
            && let Some(pane) = self.pane(target)
        {
            let page = pane.size().0 as i32 - 1;
            pane.scroll(if key == "pageup" { page } else { -page });
            cx.notify();
            return;
        }

        // A document on screen takes its scrolling keys natively.
        if !overlay
            && self.app.focus == Focus::Claude
            && self.active_tab_is_document()
            && !m.control
            && !m.alt
            && self.document_key(key, stroke.key_char.as_deref(), cx)
        {
            return;
        }

        // A text field with the keyboard takes the Mac's ⌘ editing keys
        // (⌘A, ⌘←/→, ⌘⌫); everywhere else ⌘ never reaches the core.
        if self.key_options().mac
            && wrk::frontend::text_field_focused(&self.app)
            && let Some(e) = crate::keys::mac_text_edit_key(stroke)
        {
            self.send_key(e.code, e.modifiers, cx);
            return;
        }

        let Some(key_event) = crate::keys::to_key_event(stroke, self.key_options()) else {
            return;
        };
        // A key typed into a terminal brings it back to the live screen.
        if !overlay
            && key_event.modifiers & (KeyModifiers::ALT | KeyModifiers::SUPER)
                == KeyModifiers::empty()
            && let Some(target) = self.focused_pane_target()
            && let Some(pane) = self.pane(target)
        {
            pane.selection_clear();
            pane.scroll_to_bottom();
        }
        let review_open = self.app.review.is_some();
        self.send_key(key_event.code, key_event.modifiers, cx);
        if review_open && self.app.review.is_some() {
            self.review_follow_cursor();
        }
    }

    pub fn install_hooks(&mut self, cx: &mut Context<Self>) {
        self.hooks_offer = false;
        match frontend::install_hooks(&self.app.settings) {
            Ok(()) => self.app.info = Some("agent hooks installed".into()),
            Err(e) => self.app.error = Some(format!("installing hooks: {e}")),
        }
        cx.notify();
    }

    pub fn set_font_size(&mut self, size: f32, window: &mut Window) {
        self.config.terminal_font_size = size.clamp(8.0, 32.0);
        self.metrics = Some(CellMetrics::measure(
            &self.config.terminal_font,
            self.config.font_size(),
            window,
        ));
        self.save_config();
    }

    /// The settings' Slower / Faster buttons, for the wheel or the trackpad.
    pub fn step_scroll_speed(&mut self, source: crate::scroll::Source, faster: bool) {
        let speeds = self.config.scroll_speeds();
        match source {
            crate::scroll::Source::Wheel => {
                self.config.wheel_scroll = crate::scroll::step(speeds.wheel, faster)
            }
            crate::scroll::Source::Trackpad => {
                self.config.trackpad_scroll = crate::scroll::step(speeds.trackpad, faster)
            }
        }
        self.save_config();
    }

    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        // A sidebar filter query selected with Ctrl/Cmd+A.
        if self.app.focus == Focus::Projects
            && self.app.sidebar.filter_editing()
            && let Some(q) = self.app.sidebar.filter.as_ref()
            && q.all_selected
        {
            cx.write_to_clipboard(ClipboardItem::new_string(q.to_string()));
            return;
        }
        let target = self.focused_pane_target();
        let text = target
            .and_then(|t| self.pane(t))
            .and_then(PtyPane::selection_text);
        match text {
            Some(text) => {
                self.app.info = Some(format!("copied {} chars", text.chars().count()));
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            None => self.app.info = Some("nothing selected".into()),
        }
    }

    pub fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            frontend::paste(&mut self.app, text, self.body);
            self.app.refresh_sidebar();
        }
    }

    fn on_drop_paths(&mut self, paths: &ExternalPaths, cx: &mut Context<Self>) {
        let paths: Vec<&std::path::Path> = paths.paths().iter().map(|p| p.as_path()).collect();
        if paths.is_empty() {
            return;
        }
        // Documents dropped while no terminal has the keyboard open as tabs.
        let docs = paths.iter().all(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("md") || e.eq_ignore_ascii_case("markdown"))
        });
        if docs && self.focused_pane_target().is_none() && self.app.modal.is_none() {
            if let Some(project) = self.app.active_project_name.clone() {
                for p in &paths {
                    if let Err(e) =
                        frontend::open_document(&mut self.app, &project, p.to_path_buf())
                    {
                        self.app.error = Some(e.to_string());
                    }
                }
            } else {
                self.app.error = Some("open a project to read documents in it".into());
            }
        } else {
            // As a terminal types dropped files: a paste of their paths. The
            // core offers to send them when the pane is a plugin's.
            let text = frontend::dropped_paste(&paths);
            frontend::paste(&mut self.app, text, self.body);
        }
        self.app.refresh_sidebar();
        cx.notify();
    }

    fn on_root_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drag else {
            return;
        };
        if event.pressed_button.is_none() {
            self.drag = None;
            return;
        }
        match drag {
            Drag::Select(target) => self.terminal_select_to(target, event.position),
            Drag::Report(target, button) => self.terminal_report(
                target,
                crate::panes::Report::Drag(button),
                event.position,
                event.modifiers,
            ),
            Drag::SidebarEdge => {
                let cols = (f32::from(event.position.x) / SIDEBAR_COLUMN).round() as u16;
                let max = (self.body.width.saturating_sub(20)).max(wrk::SIDEBAR_MIN_WIDTH);
                self.app.sidebar_width = cols.clamp(wrk::SIDEBAR_MIN_WIDTH, max);
            }
            Drag::Split => {
                if let Some(b) = self.bounds.panes.get() {
                    let x = f32::from(event.position.x - b.origin.x);
                    let pct = (x / f32::from(b.size.width) * 100.0).round();
                    self.app.claude_pct = pct.clamp(10.0, 90.0) as u16;
                }
            }
        }
        cx.notify();
    }

    fn on_root_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Select(target)) => {
                if let Some(text) = self.pane(target).and_then(PtyPane::selection_text) {
                    crate::platform::write_to_primary(cx, ClipboardItem::new_string(text));
                }
            }
            Some(Drag::Report(target, button)) => self.terminal_report(
                target,
                crate::panes::Report::Up(button),
                event.position,
                event.modifiers,
            ),
            _ => {}
        }
        cx.notify();
    }

    fn sync_background(&mut self, theme: &Theme, window: &mut Window) {
        let wanted = see_through_background(theme.any_see_through());
        if self.background != Some(wanted) {
            if self.background.is_some() {
                window.set_background_appearance(wanted);
            }
            self.background = Some(wanted);
        }
        // On macOS the window draws its own blur, at the strength set in
        // settings, behind the see-through panels.
        #[cfg(target_os = "macos")]
        {
            let radius = if theme.any_see_through() {
                self.config.blur_radius()
            } else {
                0
            };
            if self.blur_applied != Some(radius) {
                crate::macos::set_blur_radius(window, radius);
                self.blur_applied = Some(radius);
            }
        }
    }

    fn update_geometry(&mut self, window: &mut Window) {
        let stale = self.metrics.as_ref().is_none_or(|m| {
            f32::from(m.font_size) != self.config.font_size()
                || m.family.as_ref() != self.config.terminal_font
        });
        if stale {
            self.metrics = Some(CellMetrics::measure(
                &self.config.terminal_font,
                self.config.font_size(),
                window,
            ));
        }
        let m = self.metrics.as_ref().expect("measured above");
        let viewport = window.viewport_size();
        self.viewport = viewport;
        let cols = f32::from(viewport.width) / f32::from(m.cell_width);
        let rows = (f32::from(viewport.height) - HEADER_HEIGHT - STATUS_HEIGHT - TABS_HEIGHT)
            / f32::from(m.line_height);
        self.body = Rect::new(0, 0, cols.max(40.0) as u16, rows.max(10.0) as u16);
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme(window);
        self.sync_background(&theme, window);
        self.update_geometry(window);
        self.bounds.clear();
        self.app.refresh_sidebar();
        crate::scroll::set_speeds(self.config.scroll_speeds());
        let decorations = window.window_decorations();

        let body = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .when(!self.app.sidebar_hidden, |row| {
                row.child(self.render_sidebar(&theme, cx))
            })
            .child(self.render_main(&theme, window, cx))
            // Last, so it is above the sidebar and the panes.
            .when(!self.app.sidebar_hidden, |row| {
                row.child(self.render_sidebar_edge(&theme, cx))
            });

        crate::shortcuts::on_actions(div().id("workspace"), cx)
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .capture_any_mouse_down(cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .on_mouse_move(cx.listener(Self::on_root_mouse_move))
            .on_modifiers_changed(cx.listener(
                |this, e: &gpui::ModifiersChangedEvent, window, cx| {
                    // Pressing or letting go of the link modifier (⌘ on a
                    // Mac, else Ctrl) over a terminal shows or hides the link
                    // under the pointer.
                    if let Some(target) = this.pointer_pane {
                        this.terminal_hover(
                            target,
                            window.mouse_position(),
                            crate::platform::link_modifier(&e.modifiers),
                            cx,
                        );
                    }
                },
            ))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_root_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_root_mouse_up))
            .on_drop(
                cx.listener(|this, paths: &ExternalPaths, _, cx| this.on_drop_paths(paths, cx)),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(UI_FONT)
            .text_color(theme.text)
            .when(!theme.any_see_through(), |root| {
                root.bg(theme.panel_solid(Panel::Chrome))
            })
            .child(self.render_header(
                &theme,
                decorations,
                window.is_maximized(),
                window.is_fullscreen(),
                cx,
            ))
            .child(body)
            .child(self.render_status(&theme, cx))
            .children(self.render_banner(&theme, cx))
            .children(self.render_widget_overlay(&theme, cx))
            .children(self.render_review(&theme, window, cx))
            .children(self.render_modal(&theme, cx))
            .children(self.render_image_view(&theme, window, cx))
            .when(self.settings_open, |root| {
                root.child(self.render_settings(&theme, cx))
            })
            .when(self.hooks_offer, |root| {
                root.child(self.render_hooks_offer(&theme, cx))
            })
            .map(|root| match decorations {
                Decorations::Client { tiling } if !tiling.is_tiled() => root
                    .child(crate::chrome::resize_handles())
                    .on_mouse_down(MouseButton::Left, |event, window, _| {
                        if let Some(edge) =
                            crate::chrome::resize_edge(event.position, window.viewport_size())
                        {
                            window.start_window_resize(edge);
                        }
                    }),
                _ => root,
            })
            .child(div().absolute().size(px(0.0)))
    }
}

/// The window background for see-through panels. The desktop's compositor
/// blurs behind a `Blurred` window on Linux; on macOS the window is plainly
/// transparent and wrk sets the blur itself (`macos::set_blur_radius`), so
/// its strength is a setting.
fn see_through_background(see_through: bool) -> WindowBackgroundAppearance {
    if !see_through {
        WindowBackgroundAppearance::Opaque
    } else if cfg!(target_os = "macos") {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Blurred
    }
}
