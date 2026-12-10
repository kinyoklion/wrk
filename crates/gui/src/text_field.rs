//! A one-line text field's text and caret, over the core's `TextInput`: the
//! dialogs' fields and the sidebar filter.
//!
//! The caret sits at the input's cursor. While focused, the text before the
//! cursor is end-aligned in a box that may shrink, and the text after it
//! takes only the room left, so a long value scrolls to keep the caret in
//! view (its start clipped) with no measuring at render time. A click maps
//! the pointer to a cursor by shaping the text (`cursor_at`), from where the
//! text was last laid out (`FIELDS`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Bounds, Div, Pixels, SharedString, TextRun, Window, div, font, prelude::*, px, relative,
};
use wrk::ui::input::TextInput;

use crate::chrome::bounds_probe;
use crate::sidebar::caret;
use crate::theme::{Theme, UI_FONT};

type Probe = Rc<Cell<Option<Bounds<Pixels>>>>;

/// Where a field's text was last laid out: the whole row, and the box the
/// text before the cursor is end-aligned in while focused.
#[derive(Clone, Default)]
struct Spots {
    row: Probe,
    before: Probe,
}

thread_local! {
    static FIELDS: RefCell<HashMap<String, Spots>> = Default::default();
}

fn spots(key: &str) -> Spots {
    FIELDS.with(|f| f.borrow_mut().entry(key.to_string()).or_default().clone())
}

/// One line of nowrap text.
fn line(text: &str) -> Div {
    div()
        .flex_shrink_0()
        .whitespace_nowrap()
        .child(SharedString::from(text.to_string()))
}

/// The field's text row, keyed `key` (unique among the fields on screen) for
/// `cursor_at`. It fills its parent's width.
pub fn text_row(
    key: &str,
    input: &TextInput,
    placeholder: Option<&str>,
    focused: bool,
    theme: &Theme,
) -> Div {
    let spots = spots(key);
    let row = div()
        .relative()
        .flex()
        .flex_row()
        .items_center()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .child(bounds_probe(spots.row));
    let placeholder = || {
        div()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_color(theme.text_faint)
            .child(SharedString::from(
                placeholder.unwrap_or_default().to_string(),
            ))
    };
    if input.is_empty() {
        spots.before.set(None);
        return row
            .when(focused, |r| r.child(caret_at_start(theme)))
            .child(placeholder());
    }
    if !focused {
        spots.before.set(None);
        return row.child(line(input));
    }
    if input.all_selected {
        // The whole text is selected: shown highlighted, end in view.
        return row.child(
            div()
                .relative()
                .flex()
                .flex_row()
                .justify_end()
                .min_w_0()
                .overflow_hidden()
                .child(bounds_probe(spots.before))
                .child(line(input).bg(theme.selection).rounded(px(2.0))),
        );
    }
    let (before, after) = input.split();
    row.child(
        div()
            .relative()
            .flex()
            .flex_row()
            .justify_end()
            .min_w_0()
            .overflow_hidden()
            .child(bounds_probe(spots.before))
            .child(line(before)),
    )
    .child(caret(theme))
    .child(
        div()
            .flex()
            .flex_row()
            .flex_grow()
            .flex_basis(relative(0.0))
            .min_w_0()
            .overflow_hidden()
            .child(line(after)),
    )
}

/// The caret before any text: no gap on its left.
fn caret_at_start(theme: &Theme) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .w(px(1.5))
        .h(px(15.0))
        .mr(px(1.0))
        .bg(theme.text)
}

/// The cursor (a byte offset into `input`) for a click at window `x` on the
/// field keyed `key`, as it was last drawn (`focused` as it was then), its
/// text `size` pixels high. `None` when it hasn't been drawn.
pub fn cursor_at(
    key: &str,
    input: &TextInput,
    focused: bool,
    size: f32,
    x: Pixels,
    window: &Window,
) -> Option<usize> {
    let spots = spots(key);
    let text = input.as_str();
    if text.is_empty() {
        return Some(0);
    }
    let run = TextRun {
        len: text.len(),
        font: font(UI_FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_string()),
        px(size),
        &[run],
        None,
    );
    // Where the text starts: the row's left edge, unless focused, when the
    // text before the cursor ends at the right of its box.
    let origin = match spots.before.get().filter(|_| focused) {
        Some(before) => {
            let end = if input.all_selected {
                text.len()
            } else {
                input.cursor()
            };
            before.right() - shaped.x_for_index(end)
        }
        None => spots.row.get()?.left(),
    };
    Some(shaped.closest_index_for_x(x - origin))
}
