//! Window keystrokes → the TUI's key events.
//!
//! The core handles keys as crossterm `KeyEvent`s (its keymap, modals, review,
//! and `key_to_bytes` for panes all take them). Translating here, once, is
//! what gives the GUI every TUI binding unchanged.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use gpui::Keystroke;

/// How the desktop's modifier keys reach the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyOptions {
    /// macOS conventions: ⌘ belongs to the app (its menu keys), never to a
    /// pane, and Option either sends Meta or types a character.
    pub mac: bool,
    /// On a Mac, whether the Option key now held sends Meta (`Alt+b`) rather
    /// than the character it composes (`∫`). Always true in the standard
    /// scheme, so the TUI's `Alt+…` bindings work.
    pub option_is_meta: bool,
}

impl KeyOptions {
    /// Linux, Windows: the key events the TUI gets from a terminal.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub const PLAIN: KeyOptions = KeyOptions {
        mac: false,
        option_is_meta: true,
    };
}

/// On a Mac, the ⌘ chords that edit a text field — ⌘A selects all, ⌘←/⌘→
/// go to the ends, ⌘⌫ deletes to the start — as the `SUPER` key events
/// `TextInput::handle_key` takes. `None` for any other stroke. Only for while
/// a text field has the keyboard: elsewhere ⌘ stays the menu's
/// (`to_key_event` drops it).
pub fn mac_text_edit_key(stroke: &Keystroke) -> Option<KeyEvent> {
    let m = stroke.modifiers;
    if !m.platform || m.control || m.alt || m.shift || m.function {
        return None;
    }
    let code = match stroke.key.as_str() {
        "a" => KeyCode::Char('a'),
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "backspace" => KeyCode::Backspace,
        _ => return None,
    };
    Some(event(code, KeyModifiers::SUPER))
}

/// The crossterm event for `stroke`, or `None` for a key the TUI has no name
/// for (a bare modifier, media keys) or that isn't the core's (⌘ on a Mac).
pub fn to_key_event(stroke: &Keystroke, opts: KeyOptions) -> Option<KeyEvent> {
    let m = stroke.modifiers;
    if opts.mac && m.platform {
        // ⌘ chords are the menu's; one with no menu item does nothing, as in
        // Terminal, rather than reaching the program as a stray key.
        return None;
    }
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
    if opts.mac && m.alt && !m.control {
        if opts.option_is_meta {
            // Option as Meta: the key under it, not what Option composes
            // (`Alt+b`, not `Alt+∫`), as a terminal set to "Option as Meta"
            // sends it.
            let c = single_char(&stroke.key)?;
            return Some(event(
                KeyCode::Char(if m.shift { shifted(c) } else { c }),
                mods,
            ));
        }
        // Option types: the composed character, with no Alt. A dead key
        // (Option+N, `˜`) reports its accent followed by a space; the accent
        // alone is what lands, since the window doesn't compose (no IME).
        mods.remove(KeyModifiers::ALT);
        let c = stroke
            .key_char
            .as_deref()
            .and_then(|s| s.chars().next())
            .or_else(|| single_char(&stroke.key))?;
        return Some(event(KeyCode::Char(c), mods));
    }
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

    fn to_key_event_plain(stroke: &Keystroke) -> Option<KeyEvent> {
        to_key_event(stroke, KeyOptions::PLAIN)
    }

    const MAC_META: KeyOptions = KeyOptions {
        mac: true,
        option_is_meta: true,
    };
    const MAC_TYPES: KeyOptions = KeyOptions {
        mac: true,
        option_is_meta: false,
    };

    #[test]
    fn mac_option_as_meta_uses_the_key_under_it() {
        // Option+B composes ∫; as Meta it is Alt+b, so readline and the TUI's
        // keymap see what they expect.
        let e = to_key_event(&stroke("b", Some("∫"), alt()), MAC_META).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Default::default()
        };
        let e = to_key_event(&stroke(".", Some("˘"), alt_shift), MAC_META).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('>'), KeyModifiers::ALT));
        // Named keys keep Alt either way (Option+← is word-left).
        let e = to_key_event(&stroke("left", None, alt()), MAC_TYPES).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Left, KeyModifiers::ALT));
    }

    #[test]
    fn mac_option_that_types_sends_the_composed_character() {
        let e = to_key_event(&stroke("e", Some("´"), alt()), MAC_TYPES).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('´'), KeyModifiers::NONE));
        // A dead key: the accent, without its trailing no-break space.
        let e = to_key_event(&stroke("n", Some("˜\u{a0}"), alt()), MAC_TYPES).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('˜'), KeyModifiers::NONE));
    }

    #[test]
    fn mac_command_editing_keys_map_to_super_for_text_fields() {
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        for (key, code) in [
            ("a", KeyCode::Char('a')),
            ("left", KeyCode::Left),
            ("right", KeyCode::Right),
            ("backspace", KeyCode::Backspace),
        ] {
            let e = mac_text_edit_key(&stroke(key, None, cmd)).unwrap();
            assert_eq!(e, KeyEvent::new(code, KeyModifiers::SUPER), "⌘{key}");
            // Without a text field they stay the menu's.
            assert!(to_key_event(&stroke(key, None, cmd), MAC_META).is_none());
        }
        // Other ⌘ chords, and these keys without ⌘ or with more held, aren't.
        assert!(mac_text_edit_key(&stroke("k", Some("k"), cmd)).is_none());
        assert!(mac_text_edit_key(&stroke("left", None, Modifiers::default())).is_none());
        let cmd_shift = Modifiers {
            platform: true,
            shift: true,
            ..Default::default()
        };
        assert!(mac_text_edit_key(&stroke("left", None, cmd_shift)).is_none());
        assert!(mac_text_edit_key(&stroke("left", None, alt())).is_none());
    }

    #[test]
    fn mac_command_chords_never_reach_the_core() {
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        assert!(to_key_event(&stroke("k", Some("k"), cmd), MAC_META).is_none());
        // Elsewhere Super is passed on, as before.
        let e = to_key_event_plain(&stroke("k", Some("k"), cmd)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('k'), KeyModifiers::SUPER));
    }

    fn alt() -> Modifiers {
        Modifiers {
            alt: true,
            ..Default::default()
        }
    }

    #[test]
    fn plain_and_shifted_characters_use_what_was_typed() {
        let e = to_key_event_plain(&stroke("a", Some("a"), Modifiers::default())).unwrap();
        assert_eq!(e.code, KeyCode::Char('a'));
        assert!(e.modifiers.is_empty());
        let shifted = Modifiers {
            shift: true,
            ..Default::default()
        };
        let e = to_key_event_plain(&stroke("<", Some("<"), shifted)).unwrap();
        assert_eq!(e.code, KeyCode::Char('<'));
        assert!(e.modifiers.is_empty(), "no SHIFT on a shifted character");
    }

    #[test]
    fn alt_shortcuts_match_the_tui_keymap() {
        let e = to_key_event_plain(&stroke("n", Some("n"), alt())).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('n'), KeyModifiers::ALT));
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Default::default()
        };
        let e = to_key_event_plain(&stroke(">", Some(">"), alt_shift)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('>'), KeyModifiers::ALT));
    }

    #[test]
    fn control_keys_and_ctrl_space() {
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        let e = to_key_event_plain(&stroke("c", None, ctrl)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        let e = to_key_event_plain(&stroke("space", None, ctrl)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL));
    }

    #[test]
    fn named_keys_keep_shift() {
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let e = to_key_event_plain(&stroke("enter", None, shift)).unwrap();
        assert_eq!(e, KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        let e = to_key_event_plain(&stroke("tab", None, shift)).unwrap();
        assert_eq!(e.code, KeyCode::BackTab);
        let e = to_key_event_plain(&stroke("f12", None, Modifiers::default())).unwrap();
        assert_eq!(e.code, KeyCode::F(12));
        assert!(to_key_event_plain(&stroke("shift", None, shift)).is_none());
    }
}
