//! One scroll speed for the whole window.
//!
//! Platforms report a wheel very differently: Linux and Windows send a notch
//! as three lines; a Mac sends a plain wheel (or one over VNC) as a fraction
//! of a line that only grows when it accelerates, so a slow turn barely moved
//! anything. [`normalize`] evens a wheel event out (a notch is three lines
//! everywhere) and scales it by `scroll_sensitivity` from gui.toml. The
//! terminal and the image viewer read their wheel through it; gpui's own
//! scroll containers scroll by the raw event, so each of ours is topped up to
//! the evened-out amount ([`EvenScroll`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui::{
    Div, InteractiveElement, Point, ScrollDelta, ScrollHandle, Stateful,
    StatefulInteractiveElement, px,
};

/// Lines a wheel notch scrolls at sensitivity 1.
pub const LINES_PER_NOTCH: f32 = 3.0;

/// The sensitivities the settings' Slower / Faster buttons step through.
pub const STEPS: [f32; 11] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0];

pub const MIN_SENSITIVITY: f32 = 0.1;
pub const MAX_SENSITIVITY: f32 = 10.0;

/// Whether a wheel's line deltas are a Mac's (fractions of a notch, with
/// acceleration) rather than whole notches already counted in lines.
const MAC_LINES: bool = cfg!(target_os = "macos");

thread_local! {
    /// The window's `scroll_sensitivity`, set as it renders.
    static SENSITIVITY: Cell<f32> = const { Cell::new(1.0) };
    /// The scroll containers' offsets, by name, so they last across frames.
    static HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
}

pub fn set_sensitivity(sensitivity: f32) {
    SENSITIVITY.set(sensitivity);
}

/// A wheel event's delta evened out and scaled by the window's sensitivity.
pub fn wheel(delta: ScrollDelta) -> ScrollDelta {
    normalize(delta, SENSITIVITY.get(), MAC_LINES)
}

/// `delta` evened out across platforms and scaled by `sensitivity`.
/// `mac_lines`: line deltas are a Mac's. There each event is one notch (a
/// plain wheel sends one per notch) worth at least [`LINES_PER_NOTCH`]; a
/// larger, accelerated one keeps its size. Pixel deltas (trackpads, smooth
/// wheels) only scale.
pub fn normalize(delta: ScrollDelta, sensitivity: f32, mac_lines: bool) -> ScrollDelta {
    let s = sensitivity.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY);
    match delta {
        ScrollDelta::Pixels(p) => ScrollDelta::Pixels(Point {
            x: p.x * s,
            y: p.y * s,
        }),
        ScrollDelta::Lines(p) => {
            let even = |d: f32| {
                if mac_lines && d != 0.0 {
                    d.signum() * d.abs().max(1.0) * LINES_PER_NOTCH
                } else {
                    d
                }
            };
            ScrollDelta::Lines(Point {
                x: even(p.x) * s,
                y: even(p.y) * s,
            })
        }
    }
}

/// The next step from `current` in [`STEPS`], faster or slower (clamped at
/// the ends). A hand-set value between steps goes to its neighbor.
pub fn step(current: f32, faster: bool) -> f32 {
    if faster {
        STEPS
            .into_iter()
            .find(|&s| s > current + 1e-3)
            .unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        STEPS
            .into_iter()
            .rev()
            .find(|&s| s < current - 1e-3)
            .unwrap_or(STEPS[0])
    }
}

/// The named container's scroll offset.
pub fn handle(name: &'static str) -> ScrollHandle {
    HANDLES.with(|h| h.borrow_mut().entry(name).or_default().clone())
}

/// Tops up gpui's own vertical scrolling of `element` (which scrolls by the
/// raw event) to [`wheel`]'s amount, through `handle`, the offset it tracks.
pub fn even_out<E: InteractiveElement>(mut element: E, handle: ScrollHandle) -> E {
    element
        .interactivity()
        .on_scroll_wheel(move |e, window, _| {
            let line = window.line_height();
            let raw = e.delta.pixel_delta(line).y;
            let even = wheel(e.delta).pixel_delta(line).y;
            if raw == px(0.0) || (even - raw).abs() < px(0.01) {
                return;
            }
            let offset = handle.offset();
            handle.set_offset(Point {
                x: offset.x,
                y: offset.y + (even - raw),
            });
            window.refresh();
        });
    element
}

pub trait EvenScroll {
    /// Scrolls vertically at the window's even, adjustable speed, keeping its
    /// offset under `name`.
    fn even_scroll_y(self, name: &'static str) -> Self;
}

impl EvenScroll for Stateful<Div> {
    fn even_scroll_y(self, name: &'static str) -> Self {
        let handle = handle(name);
        even_out(self.overflow_y_scroll().track_scroll(&handle), handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};

    fn lines(d: ScrollDelta) -> (f32, f32) {
        match d {
            ScrollDelta::Lines(p) => (p.x, p.y),
            ScrollDelta::Pixels(_) => panic!("expected lines"),
        }
    }

    #[test]
    fn linux_notches_keep_their_lines() {
        let d = normalize(ScrollDelta::Lines(point(0.0, -3.0)), 1.0, false);
        assert_eq!(lines(d), (0.0, -3.0));
    }

    #[test]
    fn a_slow_mac_notch_scrolls_a_full_notch() {
        let d = normalize(ScrollDelta::Lines(point(0.0, 0.1)), 1.0, true);
        assert_eq!(lines(d), (0.0, 3.0));
        let d = normalize(ScrollDelta::Lines(point(0.0, -0.1)), 1.0, true);
        assert_eq!(lines(d), (0.0, -3.0));
        // Acceleration still counts.
        let d = normalize(ScrollDelta::Lines(point(0.0, 4.0)), 1.0, true);
        assert_eq!(lines(d), (0.0, 12.0));
        // An axis that didn't move stays still.
        assert_eq!(
            lines(normalize(ScrollDelta::Lines(point(0.0, 1.0)), 1.0, true)).0,
            0.0
        );
    }

    #[test]
    fn sensitivity_scales_lines_and_pixels() {
        let d = normalize(ScrollDelta::Lines(point(0.0, 3.0)), 0.5, false);
        assert_eq!(lines(d), (0.0, 1.5));
        match normalize(ScrollDelta::Pixels(point(px(2.0), px(10.0))), 2.0, true) {
            ScrollDelta::Pixels(p) => assert_eq!((p.x, p.y), (px(4.0), px(20.0))),
            ScrollDelta::Lines(_) => panic!("expected pixels"),
        }
        // Out-of-range settings are clamped, never zero or negative.
        let d = normalize(ScrollDelta::Lines(point(0.0, 3.0)), 0.0, false);
        assert_eq!(lines(d).1, 3.0 * MIN_SENSITIVITY);
    }

    #[test]
    fn steps_move_to_the_neighbor() {
        assert_eq!(step(1.0, true), 1.25);
        assert_eq!(step(1.0, false), 0.75);
        assert_eq!(step(0.25, false), 0.25);
        assert_eq!(step(5.0, true), 5.0);
        assert_eq!(step(1.1, true), 1.25);
        assert_eq!(step(1.1, false), 1.0);
    }
}
