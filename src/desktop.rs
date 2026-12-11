//! Notification banners as desktop notifications, from the TUI: while the
//! host terminal reports that it lost focus (focus reporting, `CSI ? 1004 h`),
//! each banner posted is also written as the terminal's own notification
//! sequence, which the terminal turns into a desktop notification. It travels
//! with the rest of the output, so it works over SSH too. Without focus
//! reports wrk can't tell it's in the background, so it never sends one.
//!
//! The window (`wrk-gui`) uses the platform's notification service instead;
//! both drain the same [`DesktopEvent`]s from the banner list.

use std::collections::HashSet;
use std::time::Duration;

use base64::Engine;

use crate::notifications::DesktopEvent;

/// Which notification sequence the host terminal takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalProtocol {
    /// `OSC 9 ; text` (iTerm2, and most others): one line of text.
    Osc9,
    /// `OSC 777 ; notify ; title ; body` (foot, Ghostty, WezTerm, urxvt,
    /// Contour): a title and a body.
    Osc777,
    /// kitty's `OSC 99`: a title and a body, an expiry, and withdrawal.
    Kitty,
}

impl TerminalProtocol {
    /// The `[notifications] terminal` setting: `None` when it doesn't parse;
    /// `"auto"` detects ([`Self::detect`]).
    pub fn from_setting(value: &str) -> Option<Option<Self>> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => Some(None),
            "osc9" | "9" => Some(Some(Self::Osc9)),
            "osc777" | "777" => Some(Some(Self::Osc777)),
            "kitty" | "osc99" | "99" => Some(Some(Self::Kitty)),
            _ => None,
        }
    }

    /// Guess from the environment: kitty by `TERM`/`KITTY_WINDOW_ID`, iTerm2
    /// by `TERM_PROGRAM`/`LC_TERMINAL` (which ssh passes on by default), and
    /// OSC 777 otherwise, the most widely taken form with a separate title.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let term = var("TERM").unwrap_or_default();
        if term == "xterm-kitty" || var("KITTY_WINDOW_ID").is_some() {
            return Self::Kitty;
        }
        let program = var("TERM_PROGRAM").unwrap_or_default();
        if program == "iTerm.app" || var("LC_TERMINAL").as_deref() == Some("iTerm2") {
            return Self::Osc9;
        }
        Self::Osc777
    }

    /// From the setting, detecting for `"auto"` or one that doesn't parse.
    pub fn resolve(setting: Option<&str>) -> Self {
        setting
            .and_then(Self::from_setting)
            .flatten()
            .unwrap_or_else(|| Self::detect(|k| std::env::var(k).ok()))
    }
}

/// Text that can't end the sequence early: control characters (ESC, BEL, a
/// newline) become spaces.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// kitty identifies a notification by an id the program picks; prefixing the
/// process keeps two wrk instances in one kitty apart.
fn kitty_id(id: u64) -> String {
    format!("wrk{}-{id}", std::process::id())
}

/// The sequence that shows a notification.
pub fn show_sequence(
    protocol: TerminalProtocol,
    id: u64,
    title: &str,
    body: Option<&str>,
    ttl: Option<Duration>,
) -> String {
    let title = clean(title);
    let body = body.map(clean).filter(|b| !b.trim().is_empty());
    match protocol {
        TerminalProtocol::Osc9 => match body {
            Some(body) => format!("\x1b]9;{title}: {body}\x07"),
            None => format!("\x1b]9;{title}\x07"),
        },
        // `;` separates the title from the body, so none in the title.
        TerminalProtocol::Osc777 => format!(
            "\x1b]777;notify;{};{}\x07",
            title.replace(';', ","),
            body.unwrap_or_default()
        ),
        TerminalProtocol::Kitty => {
            let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s.as_bytes());
            let id = kitty_id(id);
            let expire = ttl.map_or(String::new(), |t| format!(":w={}", t.as_millis()));
            match body {
                // `d=0`: more (the body) follows under the same id.
                Some(body) => format!(
                    "\x1b]99;i={id}:d=0:e=1{expire};{}\x1b\\\x1b]99;i={id}:p=body:e=1;{}\x1b\\",
                    b64(&title),
                    b64(&body)
                ),
                None => format!("\x1b]99;i={id}:e=1{expire};{}\x1b\\", b64(&title)),
            }
        }
    }
}

/// The sequence that withdraws a notification, where the protocol has one.
pub fn close_sequence(protocol: TerminalProtocol, id: u64) -> Option<String> {
    match protocol {
        TerminalProtocol::Kitty => Some(format!("\x1b]99;i={}:p=close;\x1b\\", kitty_id(id))),
        TerminalProtocol::Osc9 | TerminalProtocol::Osc777 => None,
    }
}

/// tmux passes a sequence through to the terminal outside it only wrapped
/// (and with `allow-passthrough on`): `DCS tmux; <ESCs doubled> ST`.
fn tmux_wrap(seq: &str) -> String {
    format!("\x1bPtmux;{}\x1b\\", seq.replace('\x1b', "\x1b\x1b"))
}

/// The TUI's side: follows the terminal's focus reports and turns banner
/// events into notification sequences.
#[derive(Debug)]
pub struct TerminalNotifier {
    protocol: TerminalProtocol,
    tmux: bool,
    /// The terminal reported losing focus and hasn't reported regaining it.
    unfocused: bool,
    /// Banners shown as notifications and not yet withdrawn.
    shown: HashSet<u64>,
}

impl TerminalNotifier {
    pub fn new(protocol: TerminalProtocol, tmux: bool) -> Self {
        Self {
            protocol,
            tmux,
            unfocused: false,
            shown: HashSet::new(),
        }
    }

    /// The terminal reported gaining (`true`) or losing focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.unfocused = !focused;
    }

    /// What to write to the terminal for `events`.
    pub fn sequences(&mut self, events: Vec<DesktopEvent>) -> Vec<String> {
        let mut out = Vec::new();
        for event in events {
            match event {
                DesktopEvent::Posted {
                    id,
                    title,
                    body,
                    ttl,
                } => {
                    if self.unfocused {
                        self.shown.insert(id);
                        out.push(show_sequence(
                            self.protocol,
                            id,
                            &title,
                            body.as_deref(),
                            ttl,
                        ));
                    }
                }
                DesktopEvent::Withdrawn(id) => {
                    if self.shown.remove(&id)
                        && let Some(seq) = close_sequence(self.protocol, id)
                    {
                        out.push(seq);
                    }
                }
            }
        }
        if self.tmux {
            out = out.iter().map(|s| tmux_wrap(s)).collect();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posted(id: u64, title: &str, body: Option<&str>) -> DesktopEvent {
        DesktopEvent::Posted {
            id,
            title: title.into(),
            body: body.map(Into::into),
            ttl: None,
        }
    }

    #[test]
    fn the_setting_parses() {
        use TerminalProtocol::*;
        assert_eq!(TerminalProtocol::from_setting("auto"), Some(None));
        assert_eq!(TerminalProtocol::from_setting("OSC9"), Some(Some(Osc9)));
        assert_eq!(TerminalProtocol::from_setting("osc777"), Some(Some(Osc777)));
        assert_eq!(TerminalProtocol::from_setting("kitty"), Some(Some(Kitty)));
        assert_eq!(TerminalProtocol::from_setting("bell"), None);
    }

    #[test]
    fn detection_reads_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        use TerminalProtocol::*;
        assert_eq!(
            TerminalProtocol::detect(env(&[("TERM", "xterm-kitty")])),
            Kitty
        );
        assert_eq!(
            TerminalProtocol::detect(env(&[("TERM", "tmux-256color"), ("KITTY_WINDOW_ID", "3")])),
            Kitty
        );
        assert_eq!(
            TerminalProtocol::detect(env(&[("TERM_PROGRAM", "iTerm.app")])),
            Osc9
        );
        assert_eq!(
            TerminalProtocol::detect(env(&[("LC_TERMINAL", "iTerm2")])),
            Osc9
        );
        assert_eq!(TerminalProtocol::detect(env(&[("TERM", "foot")])), Osc777);
        assert_eq!(TerminalProtocol::detect(env(&[])), Osc777);
    }

    #[test]
    fn sequences_carry_the_title_and_body_safely() {
        use TerminalProtocol::*;
        assert_eq!(
            show_sequence(Osc9, 1, "CI done", Some("all\x07green"), None),
            "\x1b]9;CI done: all green\x07"
        );
        assert_eq!(show_sequence(Osc9, 1, "hi", None, None), "\x1b]9;hi\x07");
        assert_eq!(
            show_sequence(Osc777, 1, "a;b\x1b]", Some("x;y"), None),
            "\x1b]777;notify;a,b ];x;y\x07"
        );
        assert_eq!(
            show_sequence(Osc777, 1, "t", Some(" "), None),
            "\x1b]777;notify;t;\x07"
        );
    }

    #[test]
    fn kitty_sends_title_body_expiry_and_close() {
        let id = kitty_id(7);
        assert_eq!(
            show_sequence(
                TerminalProtocol::Kitty,
                7,
                "hi",
                Some("there"),
                Some(Duration::from_secs(5))
            ),
            format!(
                "\x1b]99;i={id}:d=0:e=1:w=5000;aGk=\x1b\\\x1b]99;i={id}:p=body:e=1;dGhlcmU=\x1b\\"
            )
        );
        assert_eq!(
            show_sequence(TerminalProtocol::Kitty, 7, "hi", None, None),
            format!("\x1b]99;i={id}:e=1;aGk=\x1b\\")
        );
        assert_eq!(
            close_sequence(TerminalProtocol::Kitty, 7),
            Some(format!("\x1b]99;i={id}:p=close;\x1b\\"))
        );
        assert_eq!(close_sequence(TerminalProtocol::Osc777, 7), None);
    }

    #[test]
    fn only_while_unfocused_and_only_what_was_shown_is_withdrawn() {
        let mut n = TerminalNotifier::new(TerminalProtocol::Kitty, false);
        // No focus report yet: wrk can't tell, so nothing.
        assert!(n.sequences(vec![posted(1, "a", None)]).is_empty());
        n.set_focused(false);
        let out = n.sequences(vec![
            posted(2, "b", None),
            DesktopEvent::Withdrawn(1),
            DesktopEvent::Withdrawn(2),
        ]);
        assert_eq!(out.len(), 2, "shows 2, withdraws only 2: {out:?}");
        assert!(out[1].contains("p=close"));
        n.set_focused(true);
        assert!(n.sequences(vec![posted(3, "c", None)]).is_empty());
    }

    #[test]
    fn inside_tmux_it_is_wrapped() {
        let mut n = TerminalNotifier::new(TerminalProtocol::Osc9, true);
        n.set_focused(false);
        assert_eq!(
            n.sequences(vec![posted(1, "a", None)]),
            ["\x1bPtmux;\x1b\x1b]9;a\x07\x1b\\"]
        );
    }
}
