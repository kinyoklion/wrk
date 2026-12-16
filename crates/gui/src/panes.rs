//! The main area: the shown project's tab chips over its panes (agent and
//! shell side by side in Split, one at a time in Tabs), and the terminals'
//! mouse handling.

use crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollDelta, ScrollWheelEvent, Window, div, prelude::*, px,
    relative, svg,
};
use wrk::menu::MenuTarget;
use wrk::pane::Focus;
use wrk::pane::terminal::SelectBy;
use wrk::store::LayoutMode;
use wrk::{ClaudeTab, Tab};

use crate::chrome::{bounds_probe, close_tab_button, status_dot};
use crate::platform::{is_context_click, link_modifier};
use crate::terminal::{TermColors, TermPaint, terminal_element};
use crate::theme::{Panel, Theme};
use crate::workspace::{Drag, PaneTarget, TABS_HEIGHT, Workspace};

/// A mouse report for a program that asked for them.
#[derive(Clone, Copy, Debug)]
pub enum Report {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Wheel { up: bool },
}

fn ct_button(b: MouseButton) -> crossterm::event::MouseButton {
    match b {
        MouseButton::Right => crossterm::event::MouseButton::Right,
        MouseButton::Middle => crossterm::event::MouseButton::Middle,
        _ => crossterm::event::MouseButton::Left,
    }
}

fn ct_modifiers(m: Modifiers) -> KeyModifiers {
    let mut out = KeyModifiers::empty();
    if m.shift {
        out |= KeyModifiers::SHIFT;
    }
    if m.alt {
        out |= KeyModifiers::ALT;
    }
    if m.control {
        out |= KeyModifiers::CONTROL;
    }
    out
}

impl Workspace {
    pub fn render_main(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.app.active_session().is_none() {
            return self.render_empty(theme).into_any_element();
        }
        let tabbed = self.app.layout_mode == LayoutMode::Tabbed;
        let show_shell = tabbed && self.app.focus == Focus::Shell;

        let agent_pane = (!tabbed || !show_shell).then(|| self.render_primary(theme, window, cx));
        let shell_pane = (!tabbed || show_shell).then(|| self.render_shell(theme, cx));
        let pct = self.app.claude_pct.clamp(10, 90) as f32 / 100.0;
        let split_drag = matches!(self.drag, Some(Drag::Split));

        let panes = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .child(bounds_probe(self.bounds.panes.clone()))
            .map(|row| match (agent_pane, shell_pane) {
                (Some(agent), Some(shell)) => row
                    .child(div().h_full().w(relative(pct)).flex().child(agent))
                    .child(div().h_full().flex_1().min_w_0().flex().child(shell))
                    // Last, so it is above both terminals.
                    .child(
                        crate::chrome::resize_handle("split", split_drag, theme)
                            .left(relative(pct))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.drag = Some(Drag::Split);
                                }),
                            ),
                    ),
                (Some(only), None) | (None, Some(only)) => row.child(only),
                (None, None) => row,
            });

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(self.render_tab_chips(theme, cx))
            .child(panes)
            .into_any_element()
    }

    fn render_empty(&self, theme: &Theme) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .bg(theme.panel(Panel::Agent))
            .child(
                div()
                    .text_size(px(22.0))
                    .font_weight(FontWeight::LIGHT)
                    .child("No project open"),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(theme.text_muted)
                    .child("Double-click a project in the sidebar, or select it and press Enter."),
            )
    }

    fn render_tab_chips(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.app.active_session();
        let project = self.app.active_project_name.clone().unwrap_or_default();
        let tabbed = self.app.layout_mode == LayoutMode::Tabbed;
        let shell_shown = tabbed && self.app.focus == Focus::Shell;
        let chips: Vec<AnyElement> = session
            .map(|s| {
                s.tabs
                    .iter()
                    .enumerate()
                    .map(|(i, tab)| {
                        let shown = i == s.active_tab && !shell_shown;
                        let status = wrk::frontend::tab_status(&self.app, &project, tab);
                        let icon = match tab {
                            Tab::Markdown(_) => svg()
                                .path("icons/doc.svg")
                                .size(px(13.0))
                                .text_color(theme.text_faint)
                                .into_any_element(),
                            Tab::Claude(_) => status_dot(status, theme).into_any_element(),
                        };
                        div()
                            .id(("tab", i))
                            .group("tab-chip")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(7.0))
                            .h(px(26.0))
                            .pl(px(10.0))
                            .pr(px(5.0))
                            .rounded(px(7.0))
                            .max_w(px(220.0))
                            .text_size(px(13.0))
                            .cursor_pointer()
                            .when(shown, |c| {
                                c.bg(theme.selected)
                                    .text_color(theme.text)
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .when(!shown, |c| {
                                c.text_color(theme.text_muted).hover(|s| s.bg(theme.hover))
                            })
                            .child(icon)
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(tab.name().to_string()),
                            )
                            .child(
                                close_tab_button(("tab-close", i), "tab-chip", shown, theme)
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        wrk::frontend::show_tab(&mut this.app, i);
                                        wrk::frontend::close_active_tab(&mut this.app);
                                        cx.notify();
                                    })),
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                wrk::frontend::show_tab(&mut this.app, i);
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                    wrk::frontend::show_tab(&mut this.app, i);
                                    wrk::frontend::close_active_tab(&mut this.app);
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(MouseButton::Right, {
                                let project = project.clone();
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    let target = MenuTarget::Session(project.clone(), i);
                                    this.open_menu(target, e.position, Vec::new(), cx);
                                })
                            })
                            .on_mouse_down(MouseButton::Left, {
                                let project = project.clone();
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    if is_context_click(e) {
                                        cx.stop_propagation();
                                        let target = MenuTarget::Session(project.clone(), i);
                                        this.open_menu(target, e.position, Vec::new(), cx);
                                    }
                                })
                            })
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .h(px(TABS_HEIGHT))
            .flex_shrink_0()
            .px(px(8.0))
            .bg(theme.panel(Panel::Chrome))
            .border_b_1()
            .border_color(theme.edge)
            .overflow_hidden()
            .children(chips)
            .child(
                div()
                    .id("new-tab")
                    .size(px(26.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.hover))
                    .child(
                        svg()
                            .path("icons/plus.svg")
                            .size(px(15.0))
                            .text_color(theme.text_muted),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        wrk::frontend::new_tab(&mut this.app, this.body);
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .when(tabbed, |row| {
                row.child(
                    div()
                        .id("shell-chip")
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .h(px(26.0))
                        .px(px(10.0))
                        .rounded(px(7.0))
                        .text_size(px(13.0))
                        .cursor_pointer()
                        .when(shell_shown, |c| c.bg(theme.selected).text_color(theme.text))
                        .when(!shell_shown, |c| {
                            c.text_color(theme.text_muted).hover(|s| s.bg(theme.hover))
                        })
                        .child(
                            svg()
                                .path("icons/terminal.svg")
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .child("Shell")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.app.focus = if this.app.focus == Focus::Shell {
                                Focus::Claude
                            } else {
                                Focus::Shell
                            };
                            cx.notify();
                        })),
                )
            })
    }

    /// The primary pane: the shown tab's terminal, document, or placeholder.
    fn render_primary(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.app.focus == Focus::Claude && self.app.widgets.shown.is_none();
        let current = self.app.active_session().and_then(|s| s.current());
        match current {
            Some(Tab::Markdown(_)) => self.render_document_pane(theme, focused, window, cx),
            Some(Tab::Claude(tab)) => {
                let strip = self.app.inbox_strip();
                let pane = if tab.pane.is_some() {
                    self.render_terminal(PaneTarget::Agent, Panel::Agent, focused, None, theme, cx)
                } else if let Some((_, exited)) = wrk::frontend::shown_exited_agent(&self.app) {
                    let caption = exited.how.clone();
                    self.render_terminal(
                        PaneTarget::Agent,
                        Panel::Agent,
                        focused,
                        Some(caption),
                        theme,
                        cx,
                    )
                } else {
                    let text = wrk::frontend::agent_placeholder(&self.app, tab);
                    let failed = matches!(tab.plugin_attach, wrk::PluginAttach::Failed(_));
                    placeholder(text, failed, Panel::Agent, focused, theme, tab_hint(tab))
                };
                match strip {
                    Some(strip) => self.with_inbox_strip(strip, pane, theme, cx),
                    None => pane,
                }
            }
            None => placeholder(
                "No tabs. Press Alt+n or + for a new one.".into(),
                false,
                Panel::Agent,
                focused,
                theme,
                None,
            ),
        }
    }

    /// `pane` under a slim bar listing its session's open inbox items, so
    /// they stay in sight; clicking the bar opens the inbox on the session.
    fn with_inbox_strip(
        &self,
        strip: wrk::inbox::app::InboxStrip,
        pane: AnyElement,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let text = strip.text();
        let scope = wrk::ui::inbox::Scope::Session(strip.project, strip.session_id);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("inbox-strip")
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(4.0))
                    .mb(px(4.0))
                    .bg(theme.panel_solid(Panel::Agent))
                    .border_l_4()
                    .border_color(theme.ink.red)
                    .text_color(theme.ink.red)
                    .text_size(px(12.5))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .cursor_pointer()
                    .child(text)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.app.open_inbox_scoped(scope.clone());
                        cx.notify();
                    })),
            )
            .child(div().flex_1().min_h_0().child(pane))
            .into_any_element()
    }

    fn render_shell(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.app.focus == Focus::Shell && self.app.widgets.shown.is_none();
        if self.app.active_shell().is_some() {
            self.render_terminal(PaneTarget::Shell, Panel::Shell, focused, None, theme, cx)
        } else {
            placeholder(
                wrk::frontend::shell_placeholder(&self.app),
                false,
                Panel::Shell,
                focused,
                theme,
                None,
            )
        }
    }

    pub fn term_colors(&self, theme: &Theme, panel: Panel) -> TermColors {
        TermColors {
            palette: theme.terminal,
            solid_bg: theme.panel_solid(panel),
            selection: theme.selection,
            link: theme.terminal.indexed(12, &[None; 16]),
        }
    }

    /// A terminal pane: the grid on the panel's glass, with the mouse wired.
    pub fn render_terminal(
        &self,
        target: PaneTarget,
        panel: Panel,
        focused: bool,
        caption: Option<String>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(pane) = self.pane(target) else {
            return div().into_any_element();
        };
        let Some(metrics) = self.metrics.clone() else {
            return div().into_any_element();
        };
        let snapshot = pane.snapshot();
        let scrolled = snapshot.display_offset;
        let history = snapshot.history;
        let slot = match target {
            PaneTarget::Agent => self.bounds.agent.clone(),
            PaneTarget::Shell => self.bounds.shell.clone(),
            PaneTarget::Widget => self.bounds.widget.clone(),
        };
        let paint = TermPaint {
            snapshot,
            metrics,
            colors: self.term_colors(theme, panel),
            focused,
            bounds_out: slot,
            faded: caption.is_some(),
            link: self
                .link_hover
                .as_ref()
                .filter(|(t, _)| *t == target)
                .map(|(_, spans)| spans.clone())
                .unwrap_or_default(),
        };
        let on_link = !paint.link.is_empty();
        let id = match target {
            PaneTarget::Agent => "agent-pane",
            PaneTarget::Shell => "shell-pane",
            PaneTarget::Widget => "widget-pane",
        };
        div()
            .id(id)
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme.panel(panel))
            .when(target != PaneTarget::Widget, |d| {
                d.border_t_2().border_color(if focused {
                    theme.edge_focus
                } else {
                    gpui::transparent_black()
                })
            })
            .map(|d| if on_link { d.cursor_pointer() } else { d.cursor_text() })
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                this.terminal_hover(target, e.position, link_modifier(&e.modifiers), cx)
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if !*hovered {
                    this.terminal_leave(target, cx)
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pl(px(10.0))
                    .pr(px(6.0))
                    .pt(px(6.0))
                    .child(terminal_element(paint)),
            )
            .when(scrolled > 0, |d| d.child(scroll_marker(scrolled, history, theme)))
            .when_some(caption, |d, caption| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px(px(12.0))
                        .py(px(6.0))
                        .border_t_1()
                        .border_color(theme.edge)
                        .text_size(px(12.5))
                        .text_color(theme.ink.red)
                        .child(format!("Agent {caption}. Alt+w closes the tab; reopening the project restarts it.")),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| this.terminal_down(target, e, cx)),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| this.terminal_down(target, e, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| this.terminal_down(target, e, cx)),
            )
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, window, cx| {
                this.terminal_wheel(target, e, window, cx)
            }))
            .into_any_element()
    }

    fn focus_target(&mut self, target: PaneTarget) {
        if let Some(focus) = target.focus() {
            self.app.focus = focus;
        }
    }

    fn terminal_down(&mut self, target: PaneTarget, e: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.focus_target(target);
        let Some(bounds) = self.bounds.of(target) else {
            return;
        };
        let Some(metrics) = self.metrics.clone() else {
            return;
        };
        let Some(pane) = self.pane(target) else {
            return;
        };
        let grid = pane.size();
        let (col, row) = metrics.cell_at(bounds, e.position, grid);
        let reporting = pane.mouse_mode().any() && !e.modifiers.shift;

        if e.button == MouseButton::Left
            && link_modifier(&e.modifiers)
            && let Some(url) = pane.url_at(col, row)
        {
            match target.focus() {
                Some(from) => wrk::frontend::open_link(&mut self.app, &url, from),
                None => wrk::frontend::open_url(&url),
            }
            return;
        }
        // A right-click (Ctrl+click on a Mac) is the context menu, unless the
        // program asked for mouse reports (Shift overrides that, as for
        // selecting).
        if is_context_click(e) && !reporting {
            self.open_terminal_menu(target, e.position, cx);
            return;
        }
        if reporting {
            self.terminal_report(target, Report::Down(e.button), e.position, e.modifiers);
            self.drag = Some(Drag::Report(target, e.button));
        } else if e.button == MouseButton::Left {
            let by = match e.click_count {
                1 => SelectBy::Cell,
                2 => SelectBy::Word,
                _ => SelectBy::Line,
            };
            pane.selection_anchor_by(col, row, by);
            self.drag = Some(Drag::Select(target));
        } else if e.button == MouseButton::Middle {
            // Middle click pastes the primary selection, as X terminals do.
            if let Some(text) = crate::platform::read_from_primary(cx)
                && let Some(pane) = self.pane_mut(target)
            {
                wrk::frontend::paste_into(pane, &text);
            }
        }
        cx.notify();
    }

    pub fn terminal_select_to(&mut self, target: PaneTarget, position: Point<Pixels>) {
        let (Some(bounds), Some(metrics)) = (self.bounds.of(target), self.metrics.clone()) else {
            return;
        };
        let Some(pane) = self.pane(target) else {
            return;
        };
        // Dragging past the top or bottom scrolls the scrollback.
        if position.y < bounds.origin.y {
            pane.scroll(1);
        } else if position.y > bounds.origin.y + bounds.size.height {
            pane.scroll(-1);
        }
        let (col, row) = metrics.cell_at(bounds, position, pane.size());
        pane.selection_update(col, row);
    }

    pub fn terminal_report(
        &mut self,
        target: PaneTarget,
        report: Report,
        position: Point<Pixels>,
        modifiers: Modifiers,
    ) {
        let (Some(bounds), Some(metrics)) = (self.bounds.of(target), self.metrics.clone()) else {
            return;
        };
        let Some(pane) = self.pane_mut(target) else {
            return;
        };
        let (col, row) = metrics.cell_at(bounds, position, pane.size());
        let kind = match report {
            Report::Down(b) => MouseEventKind::Down(ct_button(b)),
            Report::Up(b) => MouseEventKind::Up(ct_button(b)),
            Report::Drag(b) => {
                let mode = pane.mouse_mode();
                if !(mode.drag || mode.motion) {
                    return;
                }
                MouseEventKind::Drag(ct_button(b))
            }
            Report::Wheel { up: true } => MouseEventKind::ScrollUp,
            Report::Wheel { up: false } => MouseEventKind::ScrollDown,
        };
        let event = MouseEvent {
            kind,
            column: col as u16,
            row: row as u16,
            modifiers: ct_modifiers(modifiers),
        };
        wrk::frontend::forward_mouse(pane, event, col as u16 + 1, row as u16 + 1);
    }

    fn terminal_wheel(
        &mut self,
        target: PaneTarget,
        e: &ScrollWheelEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let line = self
            .metrics
            .as_ref()
            .map_or(18.0, |m| f32::from(m.line_height));
        // To tune scrolling: RUST_LOG=wrk_gui::panes=trace.
        #[cfg(target_os = "macos")]
        log::trace!(
            "wheel: {:?} phase {:?} source {:?}",
            e.delta,
            e.touch_phase,
            crate::macos::scroll_source()
        );
        let lines = match crate::scroll::wheel(e.delta) {
            ScrollDelta::Lines(p) => p.y,
            ScrollDelta::Pixels(p) => f32::from(p.y) / line,
        };
        self.wheel_rest += lines;
        let whole = self.wheel_rest.trunc() as i32;
        if whole == 0 {
            return;
        }
        self.wheel_rest -= whole as f32;
        log::trace!("wheel: scrolled {whole} lines");
        let _ = window;
        let reporting =
            self.pane(target).is_some_and(|p| p.mouse_mode().any()) && !e.modifiers.shift;
        if reporting {
            for _ in 0..whole.unsigned_abs() {
                self.terminal_report(
                    target,
                    Report::Wheel { up: whole > 0 },
                    e.position,
                    e.modifiers,
                );
            }
        } else if let Some(pane) = self.pane(target) {
            pane.scroll(whole);
        }
        // What's under the pointer scrolled.
        self.terminal_hover(target, e.position, link_modifier(&e.modifiers), cx);
        cx.notify();
    }

    /// The pointer moved over a terminal (or the link modifier changed while
    /// it is over one): with it held (⌘ on macOS, else Ctrl), underline the
    /// link under it, as a click with it would open it.
    pub fn terminal_hover(
        &mut self,
        target: PaneTarget,
        position: Point<Pixels>,
        ctrl: bool,
        cx: &mut Context<Self>,
    ) {
        self.pointer_pane = Some(target);
        let link = if ctrl && self.drag.is_none() {
            self.link_under(target, position)
                .map(|spans| (target, spans))
        } else {
            None
        };
        if link != self.link_hover {
            self.link_hover = link;
            cx.notify();
        }
    }

    /// The pointer left a terminal.
    fn terminal_leave(&mut self, target: PaneTarget, cx: &mut Context<Self>) {
        if self.pointer_pane == Some(target) {
            self.pointer_pane = None;
        }
        if self.link_hover.as_ref().is_some_and(|(t, _)| *t == target) {
            self.link_hover = None;
            cx.notify();
        }
    }

    /// The viewport rows and columns of the link at `position` in a
    /// terminal (several rows when it wraps).
    fn link_under(
        &self,
        target: PaneTarget,
        position: Point<Pixels>,
    ) -> Option<Vec<(usize, std::ops::Range<usize>)>> {
        let bounds = self.bounds.of(target)?;
        if !bounds.contains(&position) {
            return None;
        }
        let metrics = self.metrics.as_ref()?;
        let pane = self.pane(target)?;
        let (col, row) = metrics.cell_at(bounds, position, pane.size());
        pane.link_at(col, row)
            .map(|link| link.spans)
            .filter(|spans| !spans.is_empty())
    }
}

/// "↑ 120 lines" while a terminal is scrolled back, at its bottom right.
fn scroll_marker(offset: usize, history: usize, theme: &Theme) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(10.0))
        .right(px(14.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(8.0))
        .bg(theme.panel_solid(Panel::Dialogs))
        .border_1()
        .border_color(theme.popover_edge)
        .text_size(px(12.0))
        .text_color(theme.text_muted)
        .child(format!("↑ {offset} of {history} lines · type to return"))
}

/// What to say under a tab's placeholder.
fn tab_hint(tab: &ClaudeTab) -> Option<&'static str> {
    match tab.plugin_attach {
        wrk::PluginAttach::Failed(_) => Some("Reopen the project to try again."),
        _ => None,
    }
}

/// A caption centred on a pane's glass.
fn placeholder(
    text: String,
    error: bool,
    panel: Panel,
    focused: bool,
    theme: &Theme,
    hint: Option<&'static str>,
) -> AnyElement {
    div()
        .flex_1()
        .h_full()
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(px(24.0))
        .bg(theme.panel(panel))
        .border_t_2()
        .border_color(if focused {
            theme.edge_focus
        } else {
            gpui::transparent_black()
        })
        .child(
            div()
                .max_w(px(560.0))
                .text_center()
                .text_size(px(14.0))
                .line_height(relative(1.5))
                .text_color(if error {
                    theme.ink.red
                } else {
                    theme.text_muted
                })
                .child(text),
        )
        .when_some(hint, |d, hint| {
            d.child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme.text_faint)
                    .child(hint),
            )
        })
        .into_any_element()
}
