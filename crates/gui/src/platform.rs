//! What differs between the desktops wrk-gui runs on.
//!
//! X11 and Wayland have a *primary selection* (select to copy, middle-click to
//! paste) beside the clipboard; macOS and Windows don't, and gpui only offers
//! it on the free desktops. These wrap it so callers need no `cfg`. The
//! pointer conventions differ too (which modifier opens a link, Ctrl+click).

use gpui::{App, ClipboardItem, Modifiers, MouseButton, MouseDownEvent};

/// Whether `m` holds the modifier that makes a click open a link: ⌘ on macOS
/// (as Terminal and iTerm2 do; Ctrl+click is a right-click there), Ctrl
/// elsewhere.
pub fn link_modifier(m: &Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        m.platform
    } else {
        m.control
    }
}

/// Whether `e` asks for a context menu: a right-click, or on macOS a
/// Ctrl+click, which AppKit delivers as the left button with Ctrl held.
pub fn is_context_click(e: &MouseDownEvent) -> bool {
    e.button == MouseButton::Right
        || (cfg!(target_os = "macos") && e.button == MouseButton::Left && e.modifiers.control)
}

/// Puts `item` in the primary selection; nothing where there is none.
#[allow(unused_variables)]
pub fn write_to_primary(cx: &mut App, item: ClipboardItem) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    cx.write_to_primary(item);
}

/// The primary selection's text, or `None` where there is none.
#[allow(unused_variables)]
pub fn read_from_primary(cx: &mut App) -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    return cx.read_from_primary().and_then(|i| i.text());
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    None
}
