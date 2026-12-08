//! Window keystrokes → the TUI's key events.
//!
//! The core handles keys as crossterm `KeyEvent`s (its keymap, modals, review,
//! and `key_to_bytes` for panes all take them). Translating here, once, is
//! what gives the GUI every TUI binding unchanged.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use gpui::Keystroke;

/// The crossterm event for `stroke`, or `None` for a key the TUI has no name
/// for (a bare modifier, media keys).
pub fn to_key_event(stroke: &Keystroke) -> Option<KeyEvent> {
    let m = stroke.modifiers;
    let mut mods = KeyModifiers::empty();
    if m.control {
        mods |= KeyModifiers::CONTROL;
    }
    if m.alt {
        mods |= KeyModifiers::ALT;
    }
    if m.platform {
        mods |= KeyModifiers::SUPER;
    }
    let named = match stroke.key.as_str() {
        "enter" | "kp_enter" | "return" => Some(KeyCode::Enter),
        "tab" if m.shift => Some(KeyCode::BackTab),
        "tab" => Some(KeyCode::Tab),
        "backspace" => Some(KeyCode::Backspace),
        "escape" => Some(KeyCode::Esc),
        "delete" => Some(KeyCode::Delete),
        "insert" => Some(KeyCode::Insert),
        "left" => Some(KeyCode::Left),
        "right" => Some(KeyCode::Right),
        "up" => Some(KeyCode::Up),
        "down" => Some(KeyCode::Down),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pageup" => Some(KeyCode::PageUp),
        "pagedown" => Some(KeyCode::PageDown),
        "space" => Some(KeyCode::Char(' ')),
        key => key
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .filter(|n| (1..=24).contains(n))
            .map(KeyCode::F),
    };
    if let Some(code) = named {
        // Shift matters on named keys (Shift+Enter, Shift+arrows); BackTab
        // already carries it, as crossterm reports it.
        if m.shift && code != KeyCode::BackTab && code != KeyCode::Char(' ') {
            mods |= KeyModifiers::SHIFT;
        }
        return Some(event(code, mods));
    }

    // A character key. With Ctrl the typed character is a control code, so
    // the key name carries it; otherwise the typed character does (it already
    // has Shift and the keyboard layout applied, so `Alt+<` arrives as `<`, as
    // it does from the TUI's terminal with the kitty protocol).
    let typed = stroke
        .key_char
        .as_deref()
        .filter(|_| !m.control)
        .and_then(single_char);
    let c = match typed {
        Some(c) => c,
        None => {
            let c = single_char(&stroke.key)?;
            if m.shift { shifted(c) } else { c }
        }
    };
    Some(event(KeyCode::Char(c), mods))
}

fn event(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    }
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// What Shift makes of `c` on a US layout, for keys whose typed character
/// isn't reported (Ctrl held).
fn shifted(c: char) -> char {
    match c {
        'a'..='z' => c.to_ascii_uppercase(),
        '1' => '!',
        '2' => '@',
        '3' => '#',
        '4' => '$',
        '5' => '%',
        '6' => '^',
        '7' => '&',
        '8' => '*',
        '9' => '(',
        '0' => ')',
        '-' => '_',
        '=' => '+',
        '[' => '{',
        ']' => '}',
        ';' => ':',
        '\'' => '"',
        ',' => '<',
        '.' => '>',
        '/' => '?',
        '`' => '~',
        '\\' => '|',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    fn stroke(key: &str, key_char: Option<&str>, m: Modifiers) -> Keystroke {
        Keystroke {
            modifiers: m,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Default::default()
        }
    }

    #[test]
    fn plain_and_shifted_characters_use_what_was_typed() {
        let e = to_key_event(&stroke("a", Some("a"), Modifiers::default())).unwrap();
        assert_eq!(e.code, KeyCode::Char('a'));
        assert!(e.modifiers.is_empty());
        let shifted = Modifiers {
            shift: true,
            ..Default::default()
        };
        let e = to_key_event(&stroke("<", Some("<"), shifted)).unwrap();
        assert_eq!(e.code, KeyCode::Char('<'));
        assert!(e.modifiers.is_empty(), "no SHIFT on a shifted character");
    }

    #[test]
    fn alt_shortcuts_match_the_tui_keymap() {
        let e = to_key_event(&stroke("n", Some("n"), alt())).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('n'), KeyModifiers::ALT));
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Default::default()
        };
        let e = to_key_event(&stroke(">", Some(">"), alt_shift)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('>'), KeyModifiers::ALT));
    }

    #[test]
    fn control_keys_and_ctrl_space() {
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let e = to_key_event(&stroke("c", None, ctrl)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let e = to_key_event(&stroke("space", None, ctrl)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL));
    }

    #[test]
    fn named_keys_keep_shift() {
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let e = to_key_event(&stroke("enter", None, shift)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        let e = to_key_event(&stroke("tab", None, shift)).unwrap();
        assert_eq!(e.code, KeyCode::BackTab);
        let e = to_key_event(&stroke("f12", None, Modifiers::default())).unwrap();
        assert_eq!(e.code, KeyCode::F(12));
        assert!(to_key_event(&stroke("shift", None, shift)).is_none());
    }
}
