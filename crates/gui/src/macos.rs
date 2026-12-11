//! AppKit calls gpui 0.2.2 doesn't make: the Dock icon and app name of an
//! unbundled binary, the standard About panel, dragging the window by wrk's
//! header, an adjustable window blur, and which Option key is held. Every
//! `unsafe` Objective-C call in the window lives here.

// objc 0.2's `msg_send!` checks a `cargo-clippy` feature this crate lacks.
#![allow(unexpected_cfgs)]

use cocoa::base::{NO, id, nil};
use cocoa::foundation::{NSRect, NSString};
use objc::{class, msg_send, sel, sel_impl};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    // Private but long-stable: Terminal.app, iTerm2, kitty and Ghostty all set
    // their window blur this way. (gpui uses it too, on macOS before 12.)
    fn CGSMainConnectionID() -> i32;
    fn CGSSetWindowBackgroundBlurRadius(connection: i32, window: isize, radius: i64) -> i32;
}

/// `NX_DEVICELALTKEYMASK` / `NX_DEVICERALTKEYMASK`: the device-dependent bits
/// of an event's modifier flags that say which Option key is down.
const LEFT_OPTION: u64 = 0x20;
const RIGHT_OPTION: u64 = 0x40;

fn ns_string(s: &str) -> id {
    unsafe { NSString::alloc(nil).init_str(s) }
}

fn ns_app() -> id {
    unsafe { msg_send![class!(NSApplication), sharedApplication] }
}

/// The `NSWindow` behind a gpui window.
fn ns_window(window: &gpui::Window) -> Option<id> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    let view = appkit.ns_view.as_ptr() as id;
    let ns_window: id = unsafe { msg_send![view, window] };
    (ns_window != nil).then_some(ns_window)
}

/// Whether the left and right Option keys are held, from the event being
/// handled (the key-down). gpui's `Modifiers` only says "alt", and
/// `option_as_alt` treats the two sides differently.
pub fn option_keys() -> (bool, bool) {
    let flags: u64 = unsafe {
        let event: id = msg_send![ns_app(), currentEvent];
        if event == nil {
            return (false, false);
        }
        msg_send![event, modifierFlags]
    };
    (flags & LEFT_OPTION != 0, flags & RIGHT_OPTION != 0)
}

/// What AppKit says about the scroll event being handled, which gpui's
/// `ScrollWheelEvent` leaves out: a trackpad (or Magic Mouse) gesture has a
/// `phase` while fingers are down and a `momentum` phase while it coasts; a
/// wheel has neither, whether its deltas are precise or not.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollSource {
    /// `NSEvent.phase` (an `NSEventPhase` bit set; 0 = none).
    pub phase: u64,
    /// `NSEvent.momentumPhase` (0 = none).
    pub momentum: u64,
    pub precise: bool,
    /// The raw `scrollingDeltaY` and the line-unit `deltaY`.
    pub delta_y: f64,
    pub raw_delta_y: f64,
    /// When it happened, in seconds since startup (`NSEvent.timestamp`).
    pub timestamp: f64,
}

impl ScrollSource {
    /// Part of a trackpad-style gesture (fingers down, or coasting after).
    pub fn is_gesture(&self) -> bool {
        self.phase != 0 || self.momentum != 0
    }
}

/// [`ScrollSource`] for the event being handled, if it is a scroll.
pub fn scroll_source() -> Option<ScrollSource> {
    const NS_SCROLL_WHEEL: u64 = 22;
    unsafe {
        let event: id = msg_send![ns_app(), currentEvent];
        if event == nil {
            return None;
        }
        let kind: u64 = msg_send![event, type];
        if kind != NS_SCROLL_WHEEL {
            return None;
        }
        let precise: cocoa::base::BOOL = msg_send![event, hasPreciseScrollingDeltas];
        Some(ScrollSource {
            phase: msg_send![event, phase],
            momentum: msg_send![event, momentumPhase],
            precise: precise == cocoa::base::YES,
            delta_y: msg_send![event, scrollingDeltaY],
            raw_delta_y: msg_send![event, deltaY],
            timestamp: msg_send![event, timestamp],
        })
    }
}

/// Before gpui starts AppKit: the name the menu bar, ⌘Tab and the About
/// panel show for an unbundled binary (otherwise its file name, `wrk-gui`).
/// AppKit reads `CFBundleName` from the main bundle's info dictionary, which
/// for a bare executable is an empty, mutable one.
pub fn set_app_name(name: &str) {
    unsafe {
        let bundle: id = msg_send![class!(NSBundle), mainBundle];
        let info: id = msg_send![bundle, infoDictionary];
        let mutable: cocoa::base::BOOL =
            msg_send![info, isKindOfClass: class!(NSMutableDictionary)];
        if info != nil && mutable == cocoa::base::YES {
            let _: () =
                msg_send![info, setObject: ns_string(name) forKey: ns_string("CFBundleName")];
        }
        let process: id = msg_send![class!(NSProcessInfo), processInfo];
        let _: () = msg_send![process, setProcessName: ns_string(name)];
    }
}

/// The main bundle's identifier (`CFBundleIdentifier`), or `None` for an
/// unbundled binary such as a source install.
pub fn bundle_identifier() -> Option<String> {
    unsafe {
        let bundle: id = msg_send![class!(NSBundle), mainBundle];
        if bundle == nil {
            return None;
        }
        let ident: id = msg_send![bundle, bundleIdentifier];
        if ident == nil {
            return None;
        }
        let utf8 = ident.UTF8String();
        if utf8.is_null() {
            return None;
        }
        let ident = std::ffi::CStr::from_ptr(utf8)
            .to_string_lossy()
            .into_owned();
        (!ident.is_empty()).then_some(ident)
    }
}

/// Before the window opens: no AppKit window tabs (View → Show Tab Bar). wrk
/// has one window and its own tabs.
pub fn disable_window_tabbing() {
    unsafe {
        let _: () = msg_send![class!(NSWindow), setAllowsAutomaticWindowTabbing: NO];
    }
}

/// Sets the Dock and ⌘Tab icon (and the About panel's) from PNG bytes. A
/// source install has no bundle to carry an `.icns`.
pub fn set_app_icon(png: &[u8]) {
    unsafe {
        let data: id = msg_send![class!(NSData), dataWithBytes: png.as_ptr() length: png.len()];
        let image: id = msg_send![class!(NSImage), alloc];
        let image: id = msg_send![image, initWithData: data];
        if image != nil {
            let _: () = msg_send![ns_app(), setApplicationIconImage: image];
        }
    }
}

/// The standard About panel, with the app icon.
pub fn show_about_panel(name: &str, version: &str, credits: &str) {
    unsafe {
        let app = ns_app();
        let credits_text: id = msg_send![class!(NSAttributedString), alloc];
        let credits_text: id = msg_send![credits_text, initWithString: ns_string(credits)];
        let mut keys = vec![
            ns_string("ApplicationName"),
            ns_string("ApplicationVersion"),
            ns_string("Version"),
            ns_string("Credits"),
        ];
        let mut values = vec![
            ns_string(name),
            ns_string(version),
            ns_string(""),
            credits_text,
        ];
        // Without a bundle the panel would show a folder: give it the icon
        // `set_app_icon` set.
        let icon: id = msg_send![app, applicationIconImage];
        if icon != nil {
            keys.push(ns_string("ApplicationIcon"));
            values.push(icon);
        }
        let options: id = msg_send![class!(NSDictionary),
            dictionaryWithObjects: values.as_ptr()
            forKeys: keys.as_ptr()
            count: keys.len()];
        let _: () = msg_send![app, orderFrontStandardAboutPanelWithOptions: options];
        let _: () = msg_send![app, activateIgnoringOtherApps: cocoa::base::YES];
    }
}

/// Starts moving the window with the mouse-down being handled, as the native
/// title bar would. gpui's `start_window_move` does nothing on macOS, and the
/// native draggable strip is only the top 28 pt of wrk's 44 pt header.
pub fn start_window_drag(window: &gpui::Window) {
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    unsafe {
        let event: id = msg_send![ns_app(), currentEvent];
        if event != nil {
            let _: () = msg_send![ns_window, performWindowDragWithEvent: event];
        }
    }
}

/// Blurs what's behind the window by `radius` points (0 for none). The window
/// must not be opaque.
pub fn set_blur_radius(window: &gpui::Window, radius: u32) {
    let Some(ns_window) = ns_window(window) else {
        return;
    };
    unsafe {
        let number: isize = msg_send![ns_window, windowNumber];
        CGSSetWindowBackgroundBlurRadius(CGSMainConnectionID(), number, radius as i64);
    }
}

/// The main screen's visible frame (without the menu bar and Dock) in points:
/// `(x, y from the top, width, height)`.
pub fn visible_frame() -> Option<(f32, f32, f32, f32)> {
    unsafe {
        let screen: id = msg_send![class!(NSScreen), mainScreen];
        if screen == nil {
            return None;
        }
        let full: NSRect = msg_send![screen, frame];
        let visible: NSRect = msg_send![screen, visibleFrame];
        // AppKit's y grows upwards from the bottom of the screen.
        let top = full.size.height - (visible.origin.y + visible.size.height);
        Some((
            visible.origin.x as f32,
            top as f32,
            visible.size.width as f32,
            visible.size.height as f32,
        ))
    }
}
