//! Things drawn over the whole window: the image viewer (opened from a
//! document) and the shown widget.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, MouseButton, MouseDownEvent, ScrollDelta,
    ScrollWheelEvent, Window, div, img, prelude::*, px, relative,
};

use crate::chrome::{popover_shadow, window_button};
use crate::document::Picture;
use crate::theme::{Panel, Theme};
use crate::workspace::{HEADER_HEIGHT, PaneTarget, Workspace};

/// An image shown fullscreen: zoom with the wheel or `+`/`-`, pan with the
/// arrows or by dragging, `0` to fit again.
pub struct ImageView {
    pub picture: Picture,
    pub zoom: f32,
    /// Offset of the image's centre from the window's, in logical pixels.
    pub pan: (f32, f32),
    drag_from: Option<(f32, f32)>,
}

impl ImageView {
    pub fn new(picture: Picture) -> Self {
        ImageView {
            picture,
            zoom: 1.0,
            pan: (0.0, 0.0),
            drag_from: None,
        }
    }

    fn zoom_by(&mut self, factor: f32) {
        self.zoom = (self.zoom * factor).clamp(0.1, 16.0);
    }
}

impl Workspace {
    pub fn image_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(view) = self.image_view.as_mut() else {
            return;
        };
        match key {
            "escape" | "q" => self.image_view = None,
            "+" | "=" => view.zoom_by(1.25),
            "-" | "_" => view.zoom_by(0.8),
            "0" => {
                view.zoom = 1.0;
                view.pan = (0.0, 0.0);
            }
            "left" | "h" => view.pan.0 += 60.0,
            "right" | "l" => view.pan.0 -= 60.0,
            "up" | "k" => view.pan.1 += 60.0,
            "down" | "j" => view.pan.1 -= 60.0,
            _ => {}
        }
        cx.notify();
    }

    pub fn render_image_view(
        &self,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.image_view.as_ref()?;
        let p = &view.picture;
        let fit = 1.0_f32;
        let w = p.width * view.zoom * fit;
        let h = p.height * view.zoom * fit;
        Some(
            div()
                .id("image-view")
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(theme.panel_solid(Panel::Documents))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .left(px(view.pan.0))
                        .top(px(view.pan.1))
                        .child(img(p.at(w, window.scale_factor())).w(px(w)).h(px(h))),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(10.0))
                        .right(px(10.0))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(10.0))
                        .bg(theme.panel_solid(Panel::Dialogs))
                        .border_1()
                        .border_color(theme.popover_edge)
                        .text_size(px(12.5))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "{:.0}% · wheel or +/− zooms · drag pans · 0 resets",
                            view.zoom * 100.0
                        ))
                        .child(
                            window_button("image-close", "icons/close.svg", theme).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.image_view = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .on_scroll_wheel(cx.listener(|this, e: &ScrollWheelEvent, _, cx| {
                    let dy = match crate::scroll::wheel(e.delta) {
                        ScrollDelta::Lines(p) => p.y,
                        ScrollDelta::Pixels(p) => f32::from(p.y) / 40.0,
                    };
                    if let Some(v) = this.image_view.as_mut() {
                        v.zoom_by(1.15_f32.powf(dy));
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, e: &MouseDownEvent, _, _| {
                        if let Some(v) = this.image_view.as_mut() {
                            v.drag_from = Some((
                                f32::from(e.position.x) - v.pan.0,
                                f32::from(e.position.y) - v.pan.1,
                            ));
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(v) = this.image_view.as_mut() {
                        match (e.pressed_button, v.drag_from) {
                            (Some(MouseButton::Left), Some((x, y))) => {
                                v.pan = (f32::from(e.position.x) - x, f32::from(e.position.y) - y);
                                cx.notify();
                            }
                            (None, Some(_)) => v.drag_from = None,
                            _ => {}
                        }
                    }
                }))
                .into_any_element(),
        )
    }

    /// The widget on screen, floating over the window at 4/5 of its size.
    pub fn render_widget_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown = self.app.widgets.shown()?;
        let name = shown.key.0.clone();
        let title = self
            .app
            .settings
            .widget
            .get(&name)
            .and_then(|w| w.title.clone())
            .unwrap_or_else(|| name.clone());
        let exited = shown.exited.clone();
        let term = self.render_terminal(PaneTarget::Widget, Panel::Dialogs, true, None, theme, cx);
        Some(
            div()
                .absolute()
                .top(px(HEADER_HEIGHT))
                .left_0()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(24.0))
                .child(
                    div()
                        .id("widget-scrim")
                        .absolute()
                        .top(px(-HEADER_HEIGHT))
                        .left_0()
                        .size_full()
                        .bg(theme.scrim)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                wrk::frontend::hide_widget(&mut this.app);
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .id("widget")
                        .occlude()
                        .relative()
                        .flex()
                        .flex_col()
                        .w(relative(0.8))
                        .h(relative(0.8))
                        .rounded(px(14.0))
                        .overflow_hidden()
                        .bg(theme.panel(Panel::Dialogs))
                        .border_1()
                        .border_color(theme.popover_edge)
                        .shadow(popover_shadow(theme))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .h(px(36.0))
                                .px(px(14.0))
                                .border_b_1()
                                .border_color(theme.edge)
                                .child(
                                    div()
                                        .flex_1()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .when_some(exited, |row, why| {
                                    row.child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(theme.ink.red)
                                            .child(format!("{why} · any key closes")),
                                    )
                                })
                                .child(
                                    window_button("widget-close", "icons/close.svg", theme)
                                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                            wrk::frontend::hide_widget(&mut this.app);
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(div().flex_1().min_h_0().flex().child(term)),
                )
                .into_any_element(),
        )
    }
}
