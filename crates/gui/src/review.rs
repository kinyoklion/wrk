//! The code review (`wrk review start`): a full-window document with the file
//! list on the left and the side-by-side diff on the right. State and keys are
//! the core's `ReviewSession` (j/k, c to comment, D to delete, Enter to reveal,
//! q to close), so comments reach `wrk review end` exactly as in the TUI. The
//! mouse selects files, puts the cursor on a line and side, and reveals
//! collapsed context.

use crate::scroll::EvenScroll;
use gpui::{
    AnyElement, ClickEvent, Context, Font, FontFeatures, FontStyle, FontWeight, MouseButton,
    MouseDownEvent, ScrollStrategy, SharedString, UniformListScrollHandle, Window, div, prelude::*,
    px, uniform_list,
};
use wrk::review::diff::RowKind;
use wrk::review::{ReviewFocus, Side, VisualLine, display_text};

use crate::chrome::{keycap, popover_shadow, window_button};
use crate::sidebar::caret;
use crate::theme::{MONO_FONT, Panel, Theme};
use crate::workspace::{HEADER_HEIGHT, Workspace};

const ROW_HEIGHT: f32 = 21.0;
const GUTTER: f32 = 48.0;

thread_local! {
    static SCROLL: UniformListScrollHandle = UniformListScrollHandle::new();
}

fn scroll_handle() -> UniformListScrollHandle {
    SCROLL.with(|s| s.clone())
}

fn mono() -> Font {
    Font {
        family: MONO_FONT.into(),
        features: FontFeatures::disable_ligatures(),
        fallbacks: None,
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    }
}

impl Workspace {
    /// Keep the review's cursor line in view after a key moved it.
    pub fn review_follow_cursor(&mut self) {
        if let Some(fs) = self.app.review.as_ref().and_then(|r| r.current()) {
            scroll_handle().scroll_to_item(fs.cursor, ScrollStrategy::Center);
        }
    }

    pub fn render_review(
        &self,
        theme: &Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let review = self.app.review.as_ref()?;
        let files_focused = review.focus == ReviewFocus::Files;
        let file_rows: Vec<AnyElement> = review
            .files
            .iter()
            .enumerate()
            .map(|(i, fs)| {
                let f = &fs.file;
                let selected = i == review.selected;
                let comments = review.comments.iter().filter(|c| c.file == i).count();
                let (name, dir) = match f.path.rsplit_once('/') {
                    Some((d, n)) => (n.to_string(), Some(d.to_string())),
                    None => (f.path.clone(), None),
                };
                let status_ink = match f.status.glyph() {
                    'A' => theme.ink.sage,
                    'D' => theme.ink.red,
                    _ => theme.ink.amber,
                };
                div()
                    .id(("review-file", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .when(selected, |r| {
                        r.bg(if files_focused {
                            theme.selected
                        } else {
                            theme.track
                        })
                    })
                    .when(!selected, |r| r.hover(|s| s.bg(theme.hover)))
                    .child(
                        div()
                            .w(px(12.0))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(status_ink)
                            .child(f.status.glyph().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.0))
                                    .child(name),
                            )
                            .when_some(dir, |d, dir| {
                                d.child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_faint)
                                        .child(dir),
                                )
                            }),
                    )
                    .when(comments > 0, |r| {
                        r.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.ink.amber)
                                .child(format!("✎{comments}")),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap(px(4.0))
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .text_color(theme.ink.sage)
                                    .child(format!("+{}", f.added)),
                            )
                            .child(
                                div()
                                    .text_color(theme.ink.red)
                                    .child(format!("−{}", f.removed)),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            if let Some(r) = this.app.review.as_mut() {
                                r.selected = i;
                                r.focus = ReviewFocus::Files;
                            }
                            this.review_follow_cursor();
                            cx.notify();
                        }),
                    )
                    .into_any_element()
            })
            .collect();

        let current = review.current();
        let line_count = current.map_or(0, |fs| fs.visual_lines().len());
        let binary = current.is_some_and(|fs| fs.file.binary);
        let diff_ink = DiffInk::new(theme);
        let list = uniform_list(
            "review-lines",
            line_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                this.review_rows(range, &diff_ink, cx)
            }),
        )
        .track_scroll(scroll_handle())
        .map(|list| {
            let handle = scroll_handle().0.borrow().base_handle.clone();
            crate::scroll::even_out(list, handle)
        })
        .w_full()
        .flex_1()
        .min_h_0();

        // Under the diff: the comment being typed, or the cursor line's.
        let footer = self.review_footer(theme);
        let title = format!("Review · {} · {}", review.project, review.target.label());
        let total = review.comments.len();

        Some(
            div()
                .id("review")
                .occlude()
                .absolute()
                .top(px(HEADER_HEIGHT))
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                // Solid: it lies over the workspace, which mustn't show through.
                .bg(theme.panel_solid(Panel::Documents))
                .shadow(popover_shadow(theme))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .h(px(40.0))
                        .px(px(14.0))
                        .border_b_1()
                        .border_color(theme.edge)
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.text_muted)
                                .child(format!(
                                    "{total} comment{}",
                                    if total == 1 { "" } else { "s" }
                                )),
                        )
                        .child(div().flex_1())
                        .child(legend(
                            &[
                                ("c", "comment"),
                                ("D", "delete"),
                                ("Enter", "reveal"),
                                ("←/→", "side"),
                                ("q", "close"),
                            ],
                            theme,
                        ))
                        .child(
                            window_button("review-close", "icons/close.svg", theme).on_click(
                                cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.app.review = None;
                                    cx.notify();
                                }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .id("review-files")
                                .w(px(280.0))
                                .flex_shrink_0()
                                .h_full()
                                .even_scroll_y("review-files")
                                .p(px(6.0))
                                .border_r_1()
                                .border_color(theme.edge)
                                .bg(theme.panel(Panel::Sidebar))
                                .children(file_rows)
                                .when(review.files.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .p(px(10.0))
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child("No changes."),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .when(binary, |d| {
                                    d.child(
                                        div()
                                            .p(px(20.0))
                                            .text_color(theme.text_muted)
                                            .child("Binary file: no text diff."),
                                    )
                                })
                                .when(!binary, |d| d.child(list))
                                .children(footer),
                        ),
                )
                .into_any_element(),
        )
    }

    fn review_footer(&self, theme: &Theme) -> Option<AnyElement> {
        let review = self.app.review.as_ref()?;
        if let Some(draft) = &review.editing {
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(12.0))
                    .border_t_1()
                    .border_color(theme.edge)
                    .bg(theme.panel_solid(Panel::Dialogs))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "Comment on line {} ({}) · Enter saves · Esc cancels",
                                draft.line,
                                match draft.side {
                                    Side::Before => "before",
                                    Side::After => "after",
                                }
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .min_h(px(32.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.track)
                            .border_1()
                            .border_color(theme.edge_focus)
                            .child(draft.buffer.clone())
                            .child(caret(theme)),
                    )
                    .into_any_element(),
            );
        }
        let fs = review.current()?;
        let lines = fs.visual_lines();
        let VisualLine::Row(r) = *lines.get(fs.cursor)? else {
            return None;
        };
        let row = &fs.file.rows[r];
        let comments: Vec<(Side, String)> = [Side::Before, Side::After]
            .into_iter()
            .filter_map(|side| {
                let cell = match side {
                    Side::Before => row.left.as_ref(),
                    Side::After => row.right.as_ref(),
                }?;
                review
                    .comment_for(review.selected, side, cell.line)
                    .map(|c| (side, c.to_string()))
            })
            .collect();
        if comments.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .p(px(12.0))
                .border_t_1()
                .border_color(theme.edge)
                .bg(theme.panel_solid(Panel::Dialogs))
                .children(comments.into_iter().map(|(side, body)| {
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .child(div().text_color(theme.ink.amber).child(match side {
                            Side::Before => "✎ before",
                            Side::After => "✎ after",
                        }))
                        .child(div().flex_1().child(body))
                }))
                .into_any_element(),
        )
    }

    fn review_rows(
        &mut self,
        range: std::ops::Range<usize>,
        ink: &DiffInk,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(review) = self.app.review.as_ref() else {
            return Vec::new();
        };
        let Some(fs) = review.current() else {
            return Vec::new();
        };
        let lines = fs.visual_lines();
        let diff_focused = review.focus == ReviewFocus::Diff;
        let shift = px(fs.hscroll as f32 * 7.8);
        range
            .filter_map(|i| {
                let line = *lines.get(i)?;
                let cursor = i == fs.cursor;
                Some(match line {
                    VisualLine::Gap { count, .. } => div()
                        .id(("review-line", i))
                        .w_full()
                        .h(px(ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(ink.gap)
                        .when(cursor && diff_focused, |d| d.bg(ink.cursor))
                        .text_size(px(12.0))
                        .text_color(ink.faint)
                        .cursor_pointer()
                        .child(format!(
                            "⋯ {count} unchanged lines · click or Enter to show"
                        ))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                if let Some(r) = this.app.review.as_mut() {
                                    r.focus = ReviewFocus::Diff;
                                    if let Some(fs) = r.current_mut() {
                                        fs.cursor = i;
                                    }
                                    r.reveal_at_cursor();
                                }
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                    VisualLine::Row(r) => {
                        let row = &fs.file.rows[r];
                        let (left_bg, right_bg) = match row.kind {
                            RowKind::Equal => (None, None),
                            RowKind::Delete => (Some(ink.removed), None),
                            RowKind::Insert => (None, Some(ink.added)),
                            RowKind::Replace => (Some(ink.removed), Some(ink.added)),
                        };
                        let side_cell = |side: Side,
                                         cell: Option<&wrk::review::diff::DiffCell>,
                                         bg| {
                            let active = cursor && diff_focused && review.side == side;
                            let comment = cell
                                .and_then(|c| review.comment_for(review.selected, side, c.line))
                                .is_some();
                            div()
                                .flex()
                                .flex_row()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .when_some(bg, |d, bg| d.bg(bg))
                                .when(cell.is_none(), |d| d.bg(ink.gap))
                                .child(
                                    div()
                                        .w(px(GUTTER))
                                        .flex_shrink_0()
                                        .flex()
                                        .justify_end()
                                        .pr(px(8.0))
                                        .text_color(if active { ink.text } else { ink.faint })
                                        .when(active, |d| d.bg(ink.cursor))
                                        .child(
                                            cell.map(|c| c.line.to_string()).unwrap_or_default(),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(
                                            div().ml(-shift).child(SharedString::from(
                                                cell.map(|c| display_text(&c.text).into_owned())
                                                    .unwrap_or_default(),
                                            )),
                                        ),
                                )
                                .when(comment, |d| {
                                    d.child(div().px(px(6.0)).text_color(ink.comment).child("✎"))
                                })
                        };
                        let left = side_cell(Side::Before, row.left.as_ref(), left_bg);
                        let right = side_cell(Side::After, row.right.as_ref(), right_bg);
                        div()
                            .id(("review-line", i))
                            // A definite width, so the two halves split it
                            // evenly instead of sizing to their text.
                            .w_full()
                            .h(px(ROW_HEIGHT))
                            .flex()
                            .flex_row()
                            .font(mono())
                            .text_size(px(13.0))
                            .when(cursor && diff_focused, |d| d.bg(ink.cursor_row))
                            .child(left.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    this.review_click(i, Side::Before, e.click_count, cx)
                                }),
                            ))
                            .child(div().w(px(1.0)).h_full().bg(ink.edge))
                            .child(right.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    this.review_click(i, Side::After, e.click_count, cx)
                                }),
                            ))
                            .into_any_element()
                    }
                })
            })
            .collect()
    }

    fn review_click(&mut self, line: usize, side: Side, clicks: usize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if let Some(r) = self.app.review.as_mut() {
            if r.editing.is_some() {
                return;
            }
            r.focus = ReviewFocus::Diff;
            if let Some(fs) = r.current_mut() {
                fs.cursor = line;
            }
            r.set_side(side);
            // A double click starts a comment there, as `c` does.
            if clicks >= 2 {
                r.begin_comment();
            }
        }
        cx.notify();
    }
}

#[derive(Clone, Copy)]
struct DiffInk {
    text: gpui::Hsla,
    faint: gpui::Hsla,
    added: gpui::Hsla,
    removed: gpui::Hsla,
    gap: gpui::Hsla,
    cursor: gpui::Hsla,
    cursor_row: gpui::Hsla,
    comment: gpui::Hsla,
    edge: gpui::Hsla,
}

impl DiffInk {
    fn new(theme: &Theme) -> Self {
        DiffInk {
            text: theme.text,
            faint: theme.text_faint,
            added: theme.diff_added,
            removed: theme.diff_removed,
            gap: theme.code_bg,
            cursor: theme.selected,
            cursor_row: theme.hover,
            comment: theme.ink.amber,
            edge: theme.edge,
        }
    }
}

fn legend(items: &[(&'static str, &'static str)], theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .children(items.iter().map(|(k, what)| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(keycap(*k, theme))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child(*what),
                )
        }))
}
