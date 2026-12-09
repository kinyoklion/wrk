//! Wheel and trackpad scrolling for the whole window.
//!
//! A wheel and a trackpad want different handling, and platforms report them
//! differently:
//!
//! * Linux and Windows send a wheel notch as lines (three) and a touchpad as
//!   pixels.
//! * macOS sends a trackpad (or Magic Mouse) as pixels with a gesture phase
//!   (fingers down, then momentum). A plain wheel comes as a fraction of a
//!   line that grows with acceleration; a smooth-scrolling mouse, or a wheel
//!   over Screen Sharing or VNC, as precise pixels with **no** phase, often a
//!   single pixel a notch. gpui only says "lines or pixels", so
//!   [`kind_of`] asks AppKit about the event (`macos::scroll_source`).
//!
//! [`normalize`] turns each event into the window's scroll: a wheel notch is
//! three lines everywhere, times `wheel_scroll`; a trackpad moves the content
//! with the fingers (pixels 1:1, as native apps do), times `trackpad_scroll`.
//! The terminal and the image viewer read the wheel through [`wheel`]; gpui's
//! own scroll containers scroll by the raw event, so each of ours is topped
//! up to the evened-out amount ([`EvenScroll`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui::{
    Div, InteractiveElement, Point, ScrollDelta, ScrollHandle, Stateful,
    StatefulInteractiveElement, px,
};

/// Lines a wheel notch scrolls at 1×.
pub const LINES_PER_NOTCH: f32 = 3.0;

/// Pixels AppKit counts as a line of a precise wheel's delta: a phaseless
/// pixel event of this size is one notch.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const PIXELS_PER_NOTCH: f32 = 10.0;

/// A phaseless precise event this long (seconds) after the previous one
/// starts a new turn of the wheel, and scrolls at least a notch. Closer ones
/// are a smooth wheel's stream (60 Hz or faster) and scroll by their pixels.
/// A fast spin over Screen Sharing sends its notches 7–35 ms apart, so some
/// of them land inside a turn.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const TURN_GAP: f64 = 0.02;

/// The speeds the settings' Slower / Faster buttons step through.
pub const STEPS: [f32; 13] = [
    0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 7.5, 10.0,
];

pub const MIN_SPEED: f32 = 0.1;
pub const MAX_SPEED: f32 = 10.0;

/// Whether a wheel's line deltas are a Mac's (fractions of a notch, with
/// acceleration) rather than whole notches already counted in lines.
const MAC_LINES: bool = cfg!(target_os = "macos");

/// What produced a scroll event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// A mouse wheel (notched or smooth, local or remote).
    Wheel,
    /// A trackpad or Magic Mouse gesture, including its momentum.
    Trackpad,
}

/// One event's [`Source`], and for a wheel whether it starts a turn (and so
/// scrolls at least a notch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    pub source: Source,
    pub new_turn: bool,
}

impl Kind {
    pub const NOTCH: Kind = Kind {
        source: Source::Wheel,
        new_turn: true,
    };
    pub const TRACKPAD: Kind = Kind {
        source: Source::Trackpad,
        new_turn: false,
    };
}

/// The window's speeds, from gui.toml.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speeds {
    pub wheel: f32,
    pub trackpad: f32,
}

impl Default for Speeds {
    fn default() -> Self {
        Speeds {
            wheel: 1.0,
            trackpad: 1.0,
        }
    }
}

thread_local! {
    /// The window's speeds, set as it renders.
    static SPEEDS: Cell<Speeds> = Cell::new(Speeds::default());
    /// The last phaseless precise event: its timestamp and whether it started
    /// a turn (an event read twice gets the same answer).
    static LAST_WHEEL: Cell<(f64, bool)> = const { Cell::new((f64::NEG_INFINITY, false)) };
    /// The scroll containers' offsets, by name, so they last across frames.
    static HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::new(HashMap::new());
}

pub fn set_speeds(speeds: Speeds) {
    SPEEDS.set(speeds);
}

/// A scroll event's delta evened out and scaled by the window's speeds.
pub fn wheel(delta: ScrollDelta) -> ScrollDelta {
    normalize(delta, kind_of(delta), SPEEDS.get(), MAC_LINES)
}

/// What produced the event being handled. Linux reports a touchpad in pixels
/// and a wheel in lines.
#[cfg(not(target_os = "macos"))]
pub fn kind_of(delta: ScrollDelta) -> Kind {
    match delta {
        ScrollDelta::Lines(_) => Kind::NOTCH,
        ScrollDelta::Pixels(_) => Kind::TRACKPAD,
    }
}

/// What produced the event being handled, from AppKit: a gesture phase means
/// a trackpad; none means a wheel, which starts a turn after a pause.
#[cfg(target_os = "macos")]
pub fn kind_of(delta: ScrollDelta) -> Kind {
    let Some(event) = crate::macos::scroll_source() else {
        return match delta {
            ScrollDelta::Lines(_) => Kind::NOTCH,
            ScrollDelta::Pixels(_) => Kind::TRACKPAD,
        };
    };
    if event.is_gesture() {
        return Kind::TRACKPAD;
    }
    let (last, last_new) = LAST_WHEEL.get();
    let new_turn = if event.timestamp == last {
        last_new
    } else {
        starts_turn(event.timestamp, last)
    };
    LAST_WHEEL.set((event.timestamp, new_turn));
    Kind {
        source: Source::Wheel,
        new_turn,
    }
}

/// Whether a phaseless event at `now` starts a new turn of the wheel after
/// one at `last` (seconds).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn starts_turn(now: f64, last: f64) -> bool {
    now - last > TURN_GAP
}

/// `delta` as the window scrolls it, for an event of `kind`.
///
/// * A trackpad's delta is scaled by `speeds.trackpad`: pixels stay pixels,
///   so the content follows the fingers.
/// * A wheel's line delta is a notch: with `mac_lines` (a Mac's fractions)
///   at least [`LINES_PER_NOTCH`], a larger accelerated one keeping its size;
///   otherwise (Linux, already three lines) as it is.
/// * A wheel's pixel delta (a Mac's smooth or remote wheel) is a notch for
///   each [`PIXELS_PER_NOTCH`], at least one, when it starts a turn; inside
///   a turn it scrolls by its pixels.
///
/// Wheel results are then scaled by `speeds.wheel`.
pub fn normalize(delta: ScrollDelta, kind: Kind, speeds: Speeds, mac_lines: bool) -> ScrollDelta {
    let clamp = |s: f32| s.clamp(MIN_SPEED, MAX_SPEED);
    let notch = |d: f32| {
        if d == 0.0 {
            0.0
        } else {
            d.signum() * d.abs().max(1.0) * LINES_PER_NOTCH
        }
    };
    match (kind.source, delta) {
        (Source::Trackpad, delta) => scale(delta, clamp(speeds.trackpad)),
        (Source::Wheel, ScrollDelta::Lines(p)) => {
            let s = clamp(speeds.wheel);
            let even = |d: f32| if mac_lines { notch(d) } else { d };
            ScrollDelta::Lines(Point {
                x: even(p.x) * s,
                y: even(p.y) * s,
            })
        }
        (Source::Wheel, ScrollDelta::Pixels(p)) if kind.new_turn => {
            let s = clamp(speeds.wheel);
            let lines = |d: gpui::Pixels| notch(f32::from(d) / PIXELS_PER_NOTCH) * s;
            ScrollDelta::Lines(Point {
                x: lines(p.x),
                y: lines(p.y),
            })
        }
        (Source::Wheel, delta) => scale(delta, clamp(speeds.wheel)),
    }
}

fn scale(delta: ScrollDelta, s: f32) -> ScrollDelta {
    match delta {
        ScrollDelta::Pixels(p) => ScrollDelta::Pixels(Point {
            x: p.x * s,
            y: p.y * s,
        }),
        ScrollDelta::Lines(p) => ScrollDelta::Lines(Point {
            x: p.x * s,
            y: p.y * s,
        }),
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

    const ONE: Speeds = Speeds {
        wheel: 1.0,
        trackpad: 1.0,
    };

    fn pixels(d: ScrollDelta) -> (f32, f32) {
        match d {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(_) => panic!("expected pixels"),
        }
    }

    fn smooth(new_turn: bool) -> Kind {
        Kind {
            source: Source::Wheel,
            new_turn,
        }
    }

    #[test]
    fn linux_notches_keep_their_lines() {
        let d = normalize(
            ScrollDelta::Lines(point(0.0, -3.0)),
            Kind::NOTCH,
            ONE,
            false,
        );
        assert_eq!(lines(d), (0.0, -3.0));
    }

    #[test]
    fn a_slow_mac_notch_scrolls_a_full_notch() {
        let n = |y| {
            lines(normalize(
                ScrollDelta::Lines(point(0.0, y)),
                Kind::NOTCH,
                ONE,
                true,
            ))
        };
        assert_eq!(n(0.1), (0.0, 3.0));
        assert_eq!(n(-0.1), (0.0, -3.0));
        // Acceleration still counts.
        assert_eq!(n(4.0), (0.0, 12.0));
        // An axis that didn't move stays still.
        assert_eq!(n(1.0).0, 0.0);
    }

    #[test]
    fn a_remote_wheels_pixel_notch_scrolls_a_full_notch() {
        // Screen Sharing sends a notch as one precise pixel, no phase.
        let d = normalize(
            ScrollDelta::Pixels(point(px(0.0), px(1.0))),
            smooth(true),
            ONE,
            true,
        );
        assert_eq!(lines(d), (0.0, 3.0));
        // A big accelerated one keeps its size: 40 px is four notches.
        let d = normalize(
            ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            smooth(true),
            ONE,
            true,
        );
        assert_eq!(lines(d), (0.0, -12.0));
        // Inside a turn (a smooth wheel's stream) it scrolls by its pixels.
        let d = normalize(
            ScrollDelta::Pixels(point(px(0.0), px(4.0))),
            smooth(false),
            ONE,
            true,
        );
        assert_eq!(pixels(d), (0.0, 4.0));
    }

    #[test]
    fn a_trackpad_follows_the_fingers() {
        let d = normalize(
            ScrollDelta::Pixels(point(px(2.0), px(-17.0))),
            Kind::TRACKPAD,
            ONE,
            true,
        );
        assert_eq!(pixels(d), (2.0, -17.0));
    }

    #[test]
    fn each_source_has_its_own_speed() {
        let speeds = Speeds {
            wheel: 5.0,
            trackpad: 0.5,
        };
        let d = normalize(
            ScrollDelta::Lines(point(0.0, 0.1)),
            Kind::NOTCH,
            speeds,
            true,
        );
        assert_eq!(lines(d), (0.0, 15.0));
        let d = normalize(
            ScrollDelta::Pixels(point(px(0.0), px(1.0))),
            smooth(true),
            speeds,
            true,
        );
        assert_eq!(lines(d), (0.0, 15.0));
        let d = normalize(
            ScrollDelta::Pixels(point(px(0.0), px(10.0))),
            Kind::TRACKPAD,
            speeds,
            true,
        );
        assert_eq!(pixels(d), (0.0, 5.0));
        let d = normalize(
            ScrollDelta::Lines(point(0.0, 3.0)),
            Kind::NOTCH,
            speeds,
            false,
        );
        assert_eq!(lines(d), (0.0, 15.0));
        // Out-of-range settings are clamped, never zero or negative.
        let zero = Speeds {
            wheel: 0.0,
            trackpad: 0.0,
        };
        let d = normalize(
            ScrollDelta::Lines(point(0.0, 3.0)),
            Kind::NOTCH,
            zero,
            false,
        );
        assert_eq!(lines(d).1, 3.0 * MIN_SPEED);
    }

    #[test]
    fn a_pause_starts_a_new_turn() {
        assert!(starts_turn(10.0, f64::NEG_INFINITY));
        assert!(starts_turn(10.1, 10.0));
        assert!(!starts_turn(10.008, 10.0));
    }

    #[test]
    fn steps_move_to_the_neighbor() {
        assert_eq!(step(1.0, true), 1.25);
        assert_eq!(step(1.0, false), 0.75);
        assert_eq!(step(0.25, false), 0.25);
        assert_eq!(step(5.0, true), 7.5);
        assert_eq!(step(10.0, true), 10.0);
        assert_eq!(step(1.1, true), 1.25);
        assert_eq!(step(1.1, false), 1.0);
    }
}
