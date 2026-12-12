//! The header, status bar and notification banner, and the small controls
//! shared by every part of the window. The controls are crabcalc's, at its
//! sizes: segmented controls, switches, 32 px icon buttons, round window
//! buttons.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, BoxShadow, ClickEvent, Context, CursorStyle, Decorations, Div, ElementId,
    FontWeight, HitboxBehavior, Hsla, MouseButton, MouseDownEvent, Pixels, Point, ResizeEdge,
    SharedString, Size, Stateful, canvas, div, point, prelude::*, px, relative, svg,
};
use wrk::pane::Focus;
use wrk::prs::PrUrgency;
use wrk::store::LayoutMode;
use wrk::ui::projects::ProjectStatus;

use crate::theme::{Panel, Theme};
use crate::workspace::{HEADER_HEIGHT, STATUS_HEIGHT, Workspace};

const RESIZE_BORDER: f32 = 6.0;

/// The header's left inset on macOS: the three traffic lights (placed by
/// `TRAFFIC_LIGHTS` in main.rs) and the gap after them.
pub const TRAFFIC_LIGHTS_WIDTH: f32 = 80.0;

impl Workspace {
    pub fn render_header(
        &self,
        theme: &Theme,
        decorations: Decorations,
        maximized: bool,
        fullscreen: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let client_side = matches!(decorations, Decorations::Client { .. });
        let floating = matches!(decorations, Decorations::Client { tiling } if !tiling.is_tiled());
        let project = self
            .app
            .active_project()
            .map(|p| p.display_name().to_string());
        let tab = self
            .app
            .active_session()
            .and_then(|s| s.current())
            .map(|t| t.name().to_string());
        let open_prs = self.open_pr_summary();
        let has_widgets = !self.app.settings.widget.is_empty();

        div()
            .id("header")
            .flex()
            .flex_row()
            .items_center()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            // On macOS the traffic lights sit in the header (a transparent
            // title bar, see main.rs); leave them room, with Apple's spacing
            // before the first control. Full screen hides them.
            .pl(px(if cfg!(target_os = "macos") && !fullscreen {
                TRAFFIC_LIGHTS_WIDTH
            } else {
                14.0
            }))
            .pr(px(8.0))
            .gap(px(4.0))
            .bg(theme.panel(Panel::Chrome))
            .border_b_1()
            .border_color(theme.edge)
            .when(cfg!(target_os = "macos"), |header| {
                // The whole header moves the window, not only the native
                // title bar's top 28 pt, and a double-click does what System
                // Settings says (zoom, minimize or nothing). Buttons stop
                // their own mouse-downs, so they still click.
                header.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        #[cfg(target_os = "macos")]
                        crate::macos::start_window_drag(window);
                    }
                })
            })
            .when(client_side, |header| {
                header.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
                    match resize_edge(event.position, window.viewport_size()) {
                        Some(edge) => window.start_window_resize(edge),
                        None if event.click_count == 2 => window.zoom_window(),
                        None => window.start_window_move(),
                    }
                })
            })
            .child(
                icon_button(
                    "toggle-sidebar",
                    "icons/sidebar.svg",
                    !self.app.sidebar_hidden,
                    theme,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.app.sidebar_hidden = !this.app.sidebar_hidden;
                    if this.app.sidebar_hidden && this.app.focus == Focus::Projects {
                        this.app.focus = Focus::Claude;
                    }
                    cx.notify();
                })),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(8.0))
                    .ml(px(6.0))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(project.clone().unwrap_or_else(|| "wrk".into())),
                    )
                    .when_some(tab.filter(|_| project.is_some()), |row, tab| {
                        row.child(
                            div()
                                .text_size(px(13.5))
                                .text_color(theme.text_muted)
                                .child(tab),
                        )
                    }),
            )
            .child(div().flex_1())
            .when(self.app.active_session().is_some(), |header| {
                header.child(segmented(
                    "layout",
                    &[(LayoutMode::Split, "Split"), (LayoutMode::Tabbed, "Tabs")],
                    self.app.layout_mode,
                    theme,
                    cx,
                    |this, mode, cx| {
                        wrk::frontend::set_layout_mode(&mut this.app, mode);
                        if mode == LayoutMode::Tabbed && this.app.focus == Focus::Projects {
                            this.app.focus = Focus::Claude;
                        }
                        cx.notify();
                    },
                ))
            })
            .child(div().w(px(6.0)))
            .when(self.app.prs.enabled, |header| {
                header.child(
                    icon_button("prs", "icons/pr.svg", false, theme)
                        .w_auto()
                        .px(px(7.0))
                        .gap(px(5.0))
                        .when_some(open_prs, |b, (count, urgency)| {
                            b.child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(urgency_ink(urgency, theme))
                                    .child(count.to_string()),
                            )
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            wrk::frontend::open_pr_list(&mut this.app);
                            cx.notify();
                        })),
                )
            })
            .when(has_widgets, |header| {
                header.child(
                    icon_button(
                        "widgets",
                        "icons/widgets.svg",
                        self.app.widgets.shown.is_some(),
                        theme,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.send_key(
                            crossterm::event::KeyCode::Char('e'),
                            crossterm::event::KeyModifiers::ALT,
                            cx,
                        );
                    })),
                )
            })
            .child(
                icon_button("settings", "icons/sliders.svg", self.settings_open, theme).on_click(
                    cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    }),
                ),
            )
            .when(floating, |header| {
                header
                    .child(div().w(px(1.0)).h(px(16.0)).mx(px(6.0)).bg(theme.edge))
                    .child(
                        window_button("minimize", "icons/minimize.svg", theme)
                            .on_click(|_, window, _| window.minimize_window()),
                    )
                    .child(
                        window_button(
                            "maximize",
                            if maximized {
                                "icons/restore.svg"
                            } else {
                                "icons/maximize.svg"
                            },
                            theme,
                        )
                        .on_click(|_, window, _| window.zoom_window()),
                    )
                    .child(
                        window_button("close", "icons/close.svg", theme).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                wrk::frontend::request_quit(&mut this.app);
                                cx.notify();
                            },
                        )),
                    )
            })
    }

    /// Open pull requests, and the most urgent one's urgency.
    fn open_pr_summary(&self) -> Option<(usize, PrUrgency)> {
        if !self.app.prs.enabled {
            return None;
        }
        let rows = self.app.pr_rows();
        let open: Vec<_> = rows.iter().filter(|r| !r.pr.state.is_finished()).collect();
        let urgency = open.iter().map(|r| wrk::prs::urgency(&r.pr)).max()?;
        Some((open.len(), urgency))
    }

    pub fn render_status(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let (message, color) = if let Some(e) = &self.app.error {
            (e.clone(), theme.ink.red)
        } else if let Some(i) = &self.app.info {
            (i.clone(), theme.text)
        } else {
            // The longest hint that fits, as the TUI picks one.
            let width = f32::from(self.body.width) * 8.0;
            let budget = (width / 6.6) as usize;
            let tiers = wrk::frontend::hint_tiers(&self.app);
            let hint = tiers
                .iter()
                .find(|t| t.chars().count() <= budget)
                .or(tiers.last())
                .cloned()
                .unwrap_or_default();
            (hint, theme.text_muted)
        };
        let focus = match self.app.focus {
            Focus::Projects => "sidebar",
            Focus::Claude if self.active_tab_is_document() => "document",
            Focus::Claude => "agent",
            Focus::Shell => "shell",
        };
        let has_error = self.app.error.is_some();

        div()
            .id("status")
            .flex()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .h(px(STATUS_HEIGHT))
            .px(px(14.0))
            .gap(px(12.0))
            .bg(theme.panel(Panel::Chrome))
            .border_t_1()
            .border_color(theme.edge)
            .text_size(px(12.5))
            .child(
                div()
                    .text_color(theme.text_muted)
                    .whitespace_nowrap()
                    .flex_shrink_0()
                    .child(focus),
            )
            .when(self.app.shell_passthrough, |bar| {
                bar.child(chip("passthrough · F12", theme.ink.amber))
            })
            .when(self.app.inbox_open_count() > 0, |bar| {
                bar.child(
                    div()
                        .id("inbox-chip")
                        .cursor_pointer()
                        .child(chip(
                            format!("inbox {}", self.app.inbox_open_count()),
                            theme.ink.red,
                        ))
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.app.open_inbox_scoped(wrk::ui::inbox::Scope::All);
                            cx.notify();
                        })),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(color)
                    .child(message),
            )
            .when(has_error, |bar| {
                bar.child(
                    text_button("dismiss-error", "Dismiss", theme).on_click(cx.listener(
                        |this, _: &ClickEvent, _, cx| {
                            this.app.error = None;
                            cx.notify();
                        },
                    )),
                )
            })
    }

    /// The newest notification, across the top under the header.
    pub fn render_banner(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.app.notifications.newest()?;
        let more = self.app.notifications.len().saturating_sub(1);
        Some(
            div()
                .absolute()
                .top(px(HEADER_HEIGHT + 8.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("banner")
                        .occlude()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .max_w(px(720.0))
                        .pl(px(14.0))
                        .pr(px(6.0))
                        .py(px(6.0))
                        .rounded(px(12.0))
                        .bg(theme.panel(Panel::Dialogs))
                        .border_1()
                        .border_color(theme.popover_edge)
                        .shadow(popover_shadow(theme))
                        .cursor_pointer()
                        .child(
                            svg()
                                .path("icons/bell.svg")
                                .size(px(16.0))
                                .text_color(theme.ink.amber),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(13.5))
                                .child(n.text()),
                        )
                        .when(more > 0, |b| {
                            b.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(format!("+{more}")),
                            )
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            wrk::frontend::open_notification(&mut this.app, this.body);
                            cx.notify();
                        }))
                        .child(
                            window_button("banner-close", "icons/close.svg", theme).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.app.notifications.pop_newest();
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}

pub fn popover_shadow(theme: &Theme) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: theme.shadow,
        offset: point(px(0.0), px(14.0)),
        blur_radius: px(36.0),
        spread_radius: px(0.0),
    }]
}

/// The ink a status dot is drawn in.
pub fn status_ink(status: ProjectStatus, theme: &Theme) -> Option<Hsla> {
    match status {
        ProjectStatus::Attention => Some(theme.ink.red),
        ProjectStatus::Busy => Some(theme.ink.amber),
        ProjectStatus::Waiting => Some(theme.ink.sage),
        ProjectStatus::None => None,
    }
}

pub fn urgency_ink(urgency: PrUrgency, theme: &Theme) -> Hsla {
    match urgency {
        PrUrgency::Failing => theme.ink.red,
        PrUrgency::Pending => theme.ink.amber,
        PrUrgency::Open => theme.ink.sage,
        PrUrgency::Done => theme.text_faint,
    }
}

/// A status dot: filled in its ink, or a faint ring when not running.
pub fn status_dot(status: ProjectStatus, theme: &Theme) -> Div {
    let d = div().size(px(8.0)).rounded_full().flex_shrink_0();
    match status_ink(status, theme) {
        Some(ink) => d.bg(ink),
        None => d.border_1().border_color(theme.text_faint),
    }
}

pub fn chip(label: impl Into<SharedString>, ink: Hsla) -> Div {
    div()
        .px(px(7.0))
        .py(px(1.0))
        .rounded(px(6.0))
        .bg(Hsla { a: 0.14, ..ink })
        .text_color(ink)
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .child(label.into())
}

pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    selected: T,
    theme: &Theme,
    cx: &mut Context<Workspace>,
    on_select: impl Fn(&mut Workspace, T, &mut Context<Workspace>) + Clone + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(9.0))
        .bg(theme.track)
        .children(options.iter().enumerate().map(|(index, &(value, label))| {
            let on_select = on_select.clone();
            let is_selected = value == selected;
            div()
                .id(ElementId::NamedInteger(id.into(), index as u64))
                .flex_1()
                .flex()
                .justify_center()
                .px(px(10.0))
                .py(px(3.0))
                .rounded(px(7.0))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .whitespace_nowrap()
                .map(|segment| {
                    if is_selected {
                        segment.bg(theme.selected).text_color(theme.text)
                    } else {
                        segment
                            .text_color(theme.text_muted)
                            .cursor_pointer()
                            .hover(|s| s.text_color(theme.text))
                    }
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| on_select(this, value, cx)),
                )
                .child(label)
        }))
}

/// A horizontal slider from 0 to 1. Click or drag anywhere on it; the value
/// follows the pointer.
pub fn slider(
    id: SharedString,
    value: f32,
    theme: &Theme,
    probe: Rc<Cell<Option<Bounds<Pixels>>>>,
    cx: &mut Context<Workspace>,
    on_change: impl Fn(&mut Workspace, f32, &mut Context<Workspace>) + Clone + 'static,
) -> impl IntoElement {
    let value = value.clamp(0.0, 1.0);
    let set = {
        let probe = probe.clone();
        move |position: Point<Pixels>| -> Option<f32> {
            let b = probe.get()?;
            let x = f32::from(position.x - b.origin.x) / f32::from(b.size.width).max(1.0);
            Some((x * 20.0).round() / 20.0)
        }
    };
    let on_down = on_change.clone();
    let set_down = set.clone();
    div()
        .id(id)
        .relative()
        .h(px(20.0))
        .flex_1()
        .cursor_pointer()
        .child(
            canvas(move |bounds, _, _| probe.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(
            div()
                .absolute()
                .top(px(8.0))
                .left_0()
                .right_0()
                .h(px(4.0))
                .rounded_full()
                .bg(theme.track),
        )
        .child(
            div()
                .absolute()
                .top(px(8.0))
                .left_0()
                .w(relative(value))
                .h(px(4.0))
                .rounded_full()
                .bg(theme.text_muted),
        )
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(relative(value))
                .ml(px(-8.0))
                .size(px(16.0))
                .rounded_full()
                .bg(theme.panel_solid(Panel::Dialogs))
                .border_1()
                .border_color(theme.edge_focus)
                .shadow(vec![BoxShadow {
                    color: theme.shadow,
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(3.0),
                    spread_radius: px(0.0),
                }]),
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if let Some(v) = set_down(e.position) {
                    on_down(this, v.clamp(0.0, 1.0), cx);
                }
            }),
        )
        .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
            if e.pressed_button == Some(MouseButton::Left)
                && let Some(v) = set(e.position)
            {
                on_change(this, v.clamp(0.0, 1.0), cx);
            }
        }))
}

pub fn icon_button(
    id: &'static str,
    icon: &'static str,
    active: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.0))
        .min_w(px(32.0))
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .when(active, |b| b.bg(theme.selected))
        .hover(|s| s.bg(theme.hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(svg().path(icon).size(px(18.0)).text_color(if active {
            theme.text
        } else {
            theme.text_muted
        }))
}

pub fn window_button(id: &'static str, icon: &'static str, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(28.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|s| s.bg(theme.hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(svg().path(icon).size(px(16.0)).text_color(theme.text_muted))
}

/// A tab's small close button (on a tab chip or a sidebar session row).
/// Unless `always`, it shows only while the pointer is over the element
/// marked `.group(group)` (the chip or row it closes).
pub fn close_tab_button(
    id: impl Into<ElementId>,
    group: &'static str,
    always: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(16.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.0))
        .cursor_pointer()
        .when(!always, |b| {
            b.opacity(0.0).group_hover(group, |s| s.opacity(1.0))
        })
        .hover(|s| s.bg(theme.hover))
        .tooltip(tooltip("Close tab", theme))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            svg()
                .path("icons/close.svg")
                .size(px(10.0))
                .text_color(theme.text_muted),
        )
}

pub fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.bg(theme.hover).text_color(theme.text))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label.into())
}

/// The one strong button of a dialog (crabcalc's equals key).
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(14.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(theme.strong_bg)
        .text_color(theme.strong_fg)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label.into())
}

/// A key legend, as in crabcalc's shortcut list.
pub fn keycap(label: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .px(px(5.0))
        .rounded(px(4.0))
        .bg(theme.track)
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_muted)
        .whitespace_nowrap()
        .child(label.into())
}

pub fn resize_edge(position: Point<Pixels>, size: Size<Pixels>) -> Option<ResizeEdge> {
    let border = px(RESIZE_BORDER);
    let corner = px(RESIZE_BORDER * 3.0);
    let left = position.x < border;
    let right = position.x > size.width - border;
    let top = position.y < border;
    let bottom = position.y > size.height - border;
    let near_left = position.x < corner;
    let near_right = position.x > size.width - corner;
    let near_top = position.y < corner;
    let near_bottom = position.y > size.height - corner;
    Some(match () {
        _ if (top && near_left) || (left && near_top) => ResizeEdge::TopLeft,
        _ if (top && near_right) || (right && near_top) => ResizeEdge::TopRight,
        _ if (bottom && near_left) || (left && near_bottom) => ResizeEdge::BottomLeft,
        _ if (bottom && near_right) || (right && near_bottom) => ResizeEdge::BottomRight,
        _ if top => ResizeEdge::Top,
        _ if bottom => ResizeEdge::Bottom,
        _ if left => ResizeEdge::Left,
        _ if right => ResizeEdge::Right,
        _ => return None,
    })
}

/// Shows resize cursors along the window edges when we draw our own frame.
/// Width of a divider's grab area, centred on its 1 px line.
pub const HANDLE_WIDTH: f32 = 8.0;

/// A column-resize handle: a 1 px line in a [`HANDLE_WIDTH`] grab area. The
/// caller places it (`.left(..)` at the boundary) as the **last** child of the
/// `relative` row it divides, so it is drawn, and hit-tested, above the panes
/// on both sides; a dialog or menu drawn after the row stays above it.
pub fn resize_handle(id: &'static str, dragging: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(HANDLE_WIDTH))
        .ml(px(-HANDLE_WIDTH / 2.0))
        .flex()
        .justify_center()
        .cursor_col_resize()
        .child(div().w(px(1.0)).h_full().bg(if dragging {
            theme.edge_focus
        } else {
            theme.edge
        }))
}

pub fn resize_handles() -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        |_, hitbox, window, _| {
            let Some(edge) = resize_edge(window.mouse_position(), window.viewport_size()) else {
                return;
            };
            let cursor = match edge {
                ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
                ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
                ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
                ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
            };
            window.set_cursor_style(cursor, &hitbox);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// Records an element's bounds when it is laid out.
pub fn bounds_probe(slot: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

/// A small label shown while the pointer rests on a control, saying what it
/// does: `.tooltip(tooltip("Add project", theme))`.
pub fn tooltip(
    text: &'static str,
    theme: &Theme,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let tip = Tip {
        text,
        bg: theme.panel_solid(Panel::Dialogs),
        fg: theme.text,
        edge: theme.popover_edge,
    };
    move |_, cx| cx.new(|_| tip.clone()).into()
}

#[derive(Clone)]
struct Tip {
    text: &'static str,
    bg: Hsla,
    fg: Hsla,
    edge: Hsla,
}

impl Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(self.edge)
            .bg(self.bg)
            .text_size(px(12.0))
            .text_color(self.fg)
            .child(self.text)
    }
}
