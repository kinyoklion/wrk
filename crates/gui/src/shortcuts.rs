//! The window's commands: one table behind the menu bar, the key bindings of
//! both shortcut schemes, the hints the status bar shows and the settings'
//! keyboard list (see docs/gui-macos.md).
//!
//! Each command is a gpui action. The `mac` scheme binds them to ⌘ chords
//! (gpui runs a bound action before the key reaches `on_key_down`, so a ⌘
//! chord never reaches a pane) and unbinds the core's `Alt+…` keys so Option
//! belongs to the terminal. The `standard` scheme keeps the core's keymap and
//! binds only the macOS system basics (⌘Q, ⌘H, ⌘M, ⌘C, ⌘V …), which nothing
//! in it uses. Commands that are a core [`GlobalAction`] run through
//! `frontend::run_global`, as the core's own key would.

use gpui::{
    Action, Context, Div, InteractiveElement, KeyBinding, Menu, MenuItem, Stateful, SystemMenuType,
    actions,
};
use wrk::keymap::GlobalAction;

use crate::config::Shortcuts;
use crate::workspace::Workspace;

pub const APP_NAME: &str = "wrk";
pub const REPOSITORY: &str = "https://github.com/kinyoklion/wrk";

macro_rules! commands {
    ($($name:ident),* $(,)?) => {
        actions!(wrk, [$($name),*]);

        /// A window command; each has a same-named gpui action.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Command {
            $($name),*
        }

        impl Command {
            pub const ALL: &'static [Command] = &[$(Command::$name),*];

            pub fn action(self) -> Box<dyn Action> {
                match self {
                    $(Command::$name => Box::new($name)),*
                }
            }

            fn binding(self, keys: &str) -> KeyBinding {
                match self {
                    $(Command::$name => KeyBinding::new(keys, $name, None)),*
                }
            }
        }

        /// Routes every command's action to [`Workspace::run_command`].
        pub fn on_actions(el: Stateful<Div>, cx: &mut Context<Workspace>) -> Stateful<Div> {
            el$(.on_action(cx.listener(|this, _: &$name, window, cx| {
                this.run_command(Command::$name, window, cx)
            })))*
        }
    };
}

commands![
    About,
    OpenSettings,
    InstallHooks,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    NewSession,
    AddProject,
    BrowseFolder,
    OpenDocument,
    SendFiles,
    CloseSession,
    EditCopy,
    EditPaste,
    SelectMode,
    FilterProjects,
    ToggleSidebar,
    ToggleLayout,
    FocusSidebar,
    FocusAgent,
    FocusShell,
    ShrinkAgent,
    GrowAgent,
    ShrinkSidebar,
    GrowSidebar,
    FontBigger,
    FontSmaller,
    FontReset,
    ShellPassthrough,
    ToggleFullScreen,
    ScrollLineUp,
    ScrollLineDown,
    ScrollPageUp,
    ScrollPageDown,
    ScrollToTop,
    ScrollToBottom,
    PrevSession,
    NextSession,
    ShowSession1,
    ShowSession2,
    ShowSession3,
    ShowSession4,
    ShowSession5,
    ShowSession6,
    ShowSession7,
    ShowSession8,
    ShowSession9,
    PullRequests,
    ReceivedFiles,
    Inbox,
    Plugins,
    Widgets,
    OpenLink,
    OpenNotification,
    ClearNotification,
    DumpGrid,
    Minimize,
    Zoom,
    HelpRepository,
    HelpShortcuts,
];

impl Command {
    /// The core action this command runs, if it is one.
    pub fn global(self) -> Option<GlobalAction> {
        use Command as C;
        use GlobalAction as G;
        Some(match self {
            C::Quit => G::Quit,
            C::NewSession => G::NewClaudeTab,
            C::OpenDocument => G::OpenMarkdown,
            C::SendFiles => G::SendFiles,
            C::CloseSession => G::CloseClaudeTab,
            C::SelectMode => G::EnterSelectMode,
            C::ToggleSidebar => G::ToggleSidebar,
            C::ToggleLayout => G::ToggleLayout,
            C::FocusSidebar => G::FocusProjects,
            C::FocusAgent => G::FocusClaude,
            C::FocusShell => G::FocusShell,
            C::ShrinkAgent => G::ShrinkClaude,
            C::GrowAgent => G::GrowClaude,
            C::ShrinkSidebar => G::ShrinkSidebar,
            C::GrowSidebar => G::GrowSidebar,
            C::ShellPassthrough => G::ToggleShellPassthrough,
            C::PrevSession => G::PrevClaudeTab,
            C::NextSession => G::NextClaudeTab,
            C::PullRequests => G::PullRequests,
            C::ReceivedFiles => G::ReceivedFiles,
            C::Inbox => G::Inbox,
            C::Plugins => G::Plugins,
            C::Widgets => G::Widgets,
            C::OpenLink => G::OpenLinkPicker,
            C::OpenNotification => G::OpenNotification,
            C::ClearNotification => G::ClearNotification,
            C::DumpGrid => G::DumpGrid,
            _ => return None,
        })
    }

    /// The `mac` scheme's chord (gpui keystroke syntax). gpui reports a
    /// shifted symbol as the symbol (`cmd-{` is ⇧⌘[); a shifted letter
    /// keeps `shift`.
    pub fn mac_keys(self) -> Option<&'static str> {
        use Command as C;
        Some(match self {
            C::OpenSettings => "cmd-,",
            C::Hide => "cmd-h",
            C::HideOthers => "alt-cmd-h",
            C::Quit => "cmd-q",
            C::NewSession => "cmd-t",
            C::AddProject => "cmd-shift-n",
            C::OpenDocument => "cmd-o",
            C::SendFiles => "cmd-shift-p",
            C::CloseSession => "cmd-w",
            C::EditCopy => "cmd-c",
            C::EditPaste => "cmd-v",
            C::SelectMode => "cmd-shift-s",
            C::FilterProjects => "cmd-f",
            C::ToggleSidebar => "ctrl-cmd-s",
            C::ToggleLayout => "cmd-shift-t",
            C::FocusSidebar => "alt-cmd-1",
            C::FocusAgent => "alt-cmd-2",
            C::FocusShell => "alt-cmd-3",
            C::ShrinkAgent => "ctrl-cmd-left",
            C::GrowAgent => "ctrl-cmd-right",
            C::ShrinkSidebar => "ctrl-cmd-[",
            C::GrowSidebar => "ctrl-cmd-]",
            C::FontBigger => "cmd-=",
            C::FontSmaller => "cmd--",
            C::FontReset => "cmd-0",
            C::ShellPassthrough => "f12",
            C::ToggleFullScreen => "ctrl-cmd-f",
            C::ScrollLineUp => "cmd-up",
            C::ScrollLineDown => "cmd-down",
            C::ScrollPageUp => "cmd-pageup",
            C::ScrollPageDown => "cmd-pagedown",
            C::ScrollToTop => "cmd-home",
            C::ScrollToBottom => "cmd-end",
            C::PrevSession => "cmd-{",
            C::NextSession => "cmd-}",
            C::ShowSession1 => "cmd-1",
            C::ShowSession2 => "cmd-2",
            C::ShowSession3 => "cmd-3",
            C::ShowSession4 => "cmd-4",
            C::ShowSession5 => "cmd-5",
            C::ShowSession6 => "cmd-6",
            C::ShowSession7 => "cmd-7",
            C::ShowSession8 => "cmd-8",
            C::ShowSession9 => "cmd-9",
            C::PullRequests => "cmd-shift-g",
            C::ReceivedFiles => "cmd-shift-j",
            C::Inbox => "cmd-i",
            C::Plugins => "cmd-shift-i",
            C::Widgets => "cmd-shift-e",
            C::OpenLink => "cmd-shift-u",
            C::OpenNotification => "cmd-shift-o",
            C::ClearNotification => "cmd-shift-k",
            C::DumpGrid => "cmd-shift-x",
            C::Minimize => "cmd-m",
            // ⌘O, shared with Open document: see `BROWSE_MAC_KEYS`.
            C::BrowseFolder
            | C::About
            | C::InstallHooks
            | C::ShowAll
            | C::Zoom
            | C::HelpRepository
            | C::HelpShortcuts => return None,
        })
    }

    /// macOS's own keys, bound in both schemes on a Mac: nothing in the
    /// standard (`Alt`) scheme uses ⌘.
    fn is_system(self) -> bool {
        use Command as C;
        matches!(
            self,
            C::OpenSettings
                | C::Hide
                | C::HideOthers
                | C::Quit
                | C::EditCopy
                | C::EditPaste
                | C::Minimize
                | C::ToggleFullScreen
        )
    }

    /// The tab a `ShowSessionN` command shows (0-based).
    pub fn session_index(self) -> Option<usize> {
        use Command as C;
        [
            C::ShowSession1,
            C::ShowSession2,
            C::ShowSession3,
            C::ShowSession4,
            C::ShowSession5,
            C::ShowSession6,
            C::ShowSession7,
            C::ShowSession8,
            C::ShowSession9,
        ]
        .iter()
        .position(|&c| c == self)
    }

    /// Commands that still run while a dialog, the review or the image
    /// viewer has the keyboard: the app's and the window's, not wrk's.
    pub fn works_over_overlays(self) -> bool {
        use Command as C;
        matches!(
            self,
            C::About
                | C::OpenSettings
                | C::Hide
                | C::HideOthers
                | C::ShowAll
                | C::Quit
                | C::EditCopy
                | C::EditPaste
                | C::FontBigger
                | C::FontSmaller
                | C::FontReset
                | C::ToggleFullScreen
                | C::Minimize
                | C::Zoom
                | C::HelpRepository
                | C::HelpShortcuts
        )
    }

    /// Its keys in `scheme`, for hints and the settings list: ⌘ glyphs in
    /// the mac scheme. `None` when the scheme has no key for it.
    pub fn label(self, scheme: Shortcuts) -> Option<String> {
        match scheme {
            Shortcuts::Mac => match self {
                Command::BrowseFolder => Some(mac_label(BROWSE_MAC_KEYS)),
                _ => self.mac_keys().map(mac_label),
            },
            Shortcuts::Standard => {
                use Command as C;
                let fixed = match self {
                    C::BrowseFolder => BROWSE_STANDARD_LABEL,
                    C::EditCopy => "Ctrl+Shift+C",
                    C::EditPaste => "Ctrl+Shift+V",
                    C::OpenSettings => "Ctrl+,",
                    C::FontBigger => "Ctrl+=",
                    C::FontSmaller => "Ctrl+-",
                    C::FontReset => "Ctrl+0",
                    _ => return None,
                };
                Some(fixed.to_string())
            }
        }
    }
}

/// The add-project dialog's Browse… in the mac scheme: Open document's ⌘O,
/// which `run_command` turns into [`Command::BrowseFolder`] while that
/// dialog is up (it opens a chooser there, as ⌘O does in any Mac app).
pub const BROWSE_MAC_KEYS: &str = "cmd-o";

/// Browse… in the standard scheme. Not a key binding: `on_key_down` takes
/// Ctrl+O only while the add-project dialog is up, so the key still reaches
/// a pane's program (nano's write-out) everywhere else.
pub const BROWSE_STANDARD_LABEL: &str = "Ctrl+O";

/// The key bindings for `scheme` on this platform.
pub fn bindings(scheme: Shortcuts) -> Vec<KeyBinding> {
    let on_mac = cfg!(target_os = "macos");
    let mut out = Vec::new();
    for &cmd in Command::ALL {
        let Some(keys) = cmd.mac_keys() else {
            continue;
        };
        let bound = match scheme {
            Shortcuts::Mac => true,
            Shortcuts::Standard => on_mac && cmd.is_system(),
        };
        if bound {
            if cmd == Command::FontBigger {
                // ⌘+ as well as ⌘= (the same key, with or without Shift); the
                // later binding is the one menus show.
                out.push(cmd.binding("cmd-+"));
            }
            out.push(cmd.binding(keys));
        }
    }
    out
}

/// Hands the mac scheme's commands over from the core's keymap, so their
/// `Alt+…` keys reach the pane and hints show the ⌘ chords. The leader
/// (`Ctrl+Space`) stays the core's, relabelled.
pub fn apply_to_keymap(keymap: &mut wrk::keymap::KeyMap, scheme: Shortcuts) {
    if scheme != Shortcuts::Mac {
        return;
    }
    for &cmd in Command::ALL {
        if let (Some(global), Some(keys)) = (cmd.global(), cmd.mac_keys()) {
            keymap.hand_over(global, mac_label(keys));
        }
    }
    if let Some(key) = keymap.binding(GlobalAction::LeaderFocusProjects) {
        let label = mac_label(&gpui_keys(&wrk::keymap::display_key(&key)));
        keymap.relabel(GlobalAction::LeaderFocusProjects, label);
    }
}

/// A core key string (`Ctrl+Space`) in gpui's syntax (`ctrl-space`).
fn gpui_keys(core: &str) -> String {
    core.split('+')
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "super" => "cmd".to_string(),
            other => other.to_string(),
        })
        .collect::<Vec<_>>()
        .join("-")
}

/// gpui keystroke syntax (`ctrl-cmd-[`, `cmd-{`, `cmd--`) as a Mac menu
/// shows it (`⌃⌘[`, `⇧⌘[`, `⌘-`), modifiers in Apple's order ⌃⌥⇧⌘.
pub fn mac_label(keys: &str) -> String {
    // The key is the last part; a trailing `-` is the minus key.
    let (mods, key) = match keys.strip_suffix("--") {
        Some(mods) => (mods, "-"),
        None => match keys.rsplit_once('-') {
            Some((mods, key)) => (mods, key),
            None => ("", keys),
        },
    };
    let has = |m: &str| mods.split('-').any(|p| p == m);
    let (mut shift, key) = match key {
        "{" => (true, "[".to_string()),
        "}" => (true, "]".to_string()),
        "+" => (false, "+".to_string()),
        "left" => (false, "←".to_string()),
        "right" => (false, "→".to_string()),
        "up" => (false, "↑".to_string()),
        "down" => (false, "↓".to_string()),
        "pageup" => (false, "⇞".to_string()),
        "pagedown" => (false, "⇟".to_string()),
        "home" => (false, "↖".to_string()),
        "end" => (false, "↘".to_string()),
        "space" => (false, "Space".to_string()),
        "enter" => (false, "↩".to_string()),
        "tab" => (false, "⇥".to_string()),
        "escape" => (false, "⎋".to_string()),
        k if k.len() > 1 && k.starts_with('f') => (false, k.to_ascii_uppercase()),
        k => (false, k.to_uppercase()),
    };
    shift |= has("shift");
    let mut out = String::new();
    for (name, glyph) in [("ctrl", "⌃"), ("alt", "⌥"), ("", ""), ("cmd", "⌘")] {
        if name.is_empty() {
            if shift {
                out.push('⇧');
            }
        } else if has(name) {
            out.push_str(glyph);
        }
    }
    out.push_str(&key);
    out
}

/// The menu bar. `sessions` are the shown project's tab names, listed in the
/// Session menu as ⌘1–⌘9.
pub fn menus(sessions: &[String], prs: bool) -> Vec<Menu> {
    fn item(name: &str, cmd: Command) -> MenuItem {
        MenuItem::Action {
            name: name.to_string().into(),
            action: cmd.action(),
            os_action: None,
        }
    }
    use Command as C;
    let mut session_items = vec![
        item("Previous Session", C::PrevSession),
        item("Next Session", C::NextSession),
    ];
    if !sessions.is_empty() {
        session_items.push(MenuItem::separator());
        for (i, name) in sessions.iter().take(9).enumerate() {
            let cmd = C::ALL
                .iter()
                .copied()
                .find(|c| c.session_index() == Some(i))
                .expect("nine session commands");
            session_items.push(item(name, cmd));
        }
    }
    session_items.push(MenuItem::separator());
    if prs {
        session_items.push(item("Pull Requests…", C::PullRequests));
    }
    session_items.push(item("Inbox…", C::Inbox));
    session_items.push(item("Received Files…", C::ReceivedFiles));
    session_items.push(item("Plugins…", C::Plugins));
    session_items.extend([
        item("Widgets…", C::Widgets),
        item("Open Link…", C::OpenLink),
        MenuItem::separator(),
        item("Open Notification", C::OpenNotification),
        item("Clear Notification", C::ClearNotification),
    ]);

    vec![
        Menu {
            name: APP_NAME.into(),
            items: vec![
                item(&format!("About {APP_NAME}"), C::About),
                MenuItem::separator(),
                item("Settings…", C::OpenSettings),
                item("Install Agent Hooks…", C::InstallHooks),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                item(&format!("Hide {APP_NAME}"), C::Hide),
                item("Hide Others", C::HideOthers),
                item("Show All", C::ShowAll),
                MenuItem::separator(),
                item(&format!("Quit {APP_NAME}"), C::Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                item("New Session", C::NewSession),
                item("Add Project…", C::AddProject),
                item("Open Document…", C::OpenDocument),
                MenuItem::separator(),
                item("Send Files…", C::SendFiles),
                MenuItem::separator(),
                item("Close Session", C::CloseSession),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                item("Copy", C::EditCopy),
                item("Paste", C::EditPaste),
                MenuItem::separator(),
                item("Select Mode", C::SelectMode),
                item("Filter Projects", C::FilterProjects),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                item("Toggle Sidebar", C::ToggleSidebar),
                item("Toggle Split / Tabs", C::ToggleLayout),
                MenuItem::separator(),
                item("Focus Sidebar", C::FocusSidebar),
                item("Focus Agent", C::FocusAgent),
                item("Focus Shell", C::FocusShell),
                MenuItem::separator(),
                item("Narrow Agent Pane", C::ShrinkAgent),
                item("Widen Agent Pane", C::GrowAgent),
                item("Narrow Sidebar", C::ShrinkSidebar),
                item("Widen Sidebar", C::GrowSidebar),
                MenuItem::separator(),
                item("Bigger", C::FontBigger),
                item("Smaller", C::FontSmaller),
                item("Actual Size", C::FontReset),
                MenuItem::separator(),
                item("Shell Passthrough", C::ShellPassthrough),
                item("Dump Grid (debug)", C::DumpGrid),
            ],
        },
        Menu {
            name: "Session".into(),
            items: session_items,
        },
        Menu {
            name: "Window".into(),
            items: vec![
                // macOS adds its own Enter Full Screen (to View), so ⌃⌘F
                // stays a key binding without a second menu item.
                item("Minimize", C::Minimize),
                item("Zoom", C::Zoom),
            ],
        },
        Menu {
            name: "Help".into(),
            items: vec![
                item("Keyboard Shortcuts", C::HelpShortcuts),
                item(&format!("{APP_NAME} on GitHub"), C::HelpRepository),
            ],
        },
    ]
}

/// The settings panel's keyboard list: what each row does, and the command
/// whose keys it shows (a core action shows the keymap's own label, so
/// `[keys.global]` overrides appear in the standard scheme).
pub const KEY_LIST: &[(&str, &[Command])] = &[
    (
        "Sidebar / agent / shell",
        &[
            Command::FocusSidebar,
            Command::FocusAgent,
            Command::FocusShell,
        ],
    ),
    (
        "New / close session",
        &[Command::NewSession, Command::CloseSession],
    ),
    (
        "Previous / next session",
        &[Command::PrevSession, Command::NextSession],
    ),
    ("Split or tabs", &[Command::ToggleLayout]),
    ("Hide the sidebar", &[Command::ToggleSidebar]),
    ("Open a document", &[Command::OpenDocument]),
    ("Browse for a project's folder", &[Command::BrowseFolder]),
    ("Pull requests", &[Command::PullRequests]),
    ("Inbox", &[Command::Inbox]),
    ("Received files", &[Command::ReceivedFiles]),
    ("Plugins", &[Command::Plugins]),
    ("Links in the pane", &[Command::OpenLink]),
    ("Send files", &[Command::SendFiles]),
    ("Widgets", &[Command::Widgets]),
    ("Shell passthrough", &[Command::ShellPassthrough]),
    ("Copy / paste", &[Command::EditCopy, Command::EditPaste]),
    (
        "Terminal text size",
        &[
            Command::FontBigger,
            Command::FontSmaller,
            Command::FontReset,
        ],
    ),
    ("These settings", &[Command::OpenSettings]),
];

/// Several keys on one keycap: their shared modifiers once, then each key
/// (`⌘T ⌘W` → `⌘T / W`, `Ctrl+Shift+C Ctrl+Shift+V` → `Ctrl+Shift+C / V`).
pub fn compact_labels(labels: &[String]) -> String {
    let first: Vec<char> = labels
        .first()
        .map(|l| l.chars().collect())
        .unwrap_or_default();
    let mut shared = first.len();
    for label in &labels[1..] {
        shared = shared.min(
            first
                .iter()
                .zip(label.chars())
                .take_while(|(a, b)| *a == b)
                .count(),
        );
    }
    // Cut back to the end of the modifiers.
    let prefix: String = first[..shared].iter().collect();
    let cut = prefix
        .char_indices()
        .filter(|(_, c)| "+⌃⌥⇧⌘".contains(*c))
        .map(|(i, c)| i + c.len_utf8())
        .next_back()
        .unwrap_or(0);
    let prefix = &prefix[..cut];
    let keys: Vec<&str> = labels.iter().map(|l| &l[prefix.len()..]).collect();
    if labels.len() < 2 || prefix.is_empty() || keys.iter().any(|k| k.is_empty()) {
        return labels.join(" / ");
    }
    format!("{prefix}{}", keys.join(" / "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycaps_share_their_modifiers() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(compact_labels(&s(&["⌘T", "⌘W"])), "⌘T / W");
        assert_eq!(compact_labels(&s(&["⌥⌘1", "⌥⌘2", "⌥⌘3"])), "⌥⌘1 / 2 / 3");
        assert_eq!(compact_labels(&s(&["⇧⌘[", "⇧⌘]"])), "⇧⌘[ / ]");
        assert_eq!(
            compact_labels(&s(&["Ctrl+Shift+C", "Ctrl+Shift+V"])),
            "Ctrl+Shift+C / V"
        );
        assert_eq!(compact_labels(&s(&["Alt+<", "Alt+>"])), "Alt+< / >");
        assert_eq!(compact_labels(&s(&["Alt+n", "Ctrl+w"])), "Alt+n / Ctrl+w");
        assert_eq!(compact_labels(&s(&["F12"])), "F12");
    }

    #[test]
    fn mac_labels_read_as_menus_show_them() {
        assert_eq!(mac_label("cmd-t"), "⌘T");
        assert_eq!(mac_label("cmd-shift-g"), "⇧⌘G");
        assert_eq!(mac_label("cmd-{"), "⇧⌘[");
        assert_eq!(mac_label("ctrl-cmd-s"), "⌃⌘S");
        assert_eq!(mac_label("alt-cmd-1"), "⌥⌘1");
        assert_eq!(mac_label("cmd--"), "⌘-");
        assert_eq!(mac_label("ctrl-cmd-left"), "⌃⌘←");
        assert_eq!(mac_label("f12"), "F12");
        assert_eq!(mac_label("ctrl-space"), "⌃Space");
    }

    #[test]
    fn every_core_action_has_a_mac_command() {
        for &action in GlobalAction::ALL {
            if action == GlobalAction::LeaderFocusProjects {
                continue; // Ctrl+Space stays the core's in every scheme.
            }
            let cmd = Command::ALL
                .iter()
                .find(|c| c.global() == Some(action))
                .unwrap_or_else(|| panic!("{action:?} has no window command"));
            assert!(cmd.mac_keys().is_some(), "{cmd:?} has no mac keys");
        }
    }

    #[test]
    fn browse_shares_open_documents_chord() {
        assert_eq!(Command::OpenDocument.mac_keys(), Some(BROWSE_MAC_KEYS));
        assert_eq!(
            Command::BrowseFolder.label(Shortcuts::Mac).as_deref(),
            Some("⌘O")
        );
        assert_eq!(
            Command::BrowseFolder.label(Shortcuts::Standard).as_deref(),
            Some("Ctrl+O")
        );
    }

    #[test]
    fn mac_chords_are_unique_and_parse() {
        let mut seen = std::collections::HashMap::new();
        for &cmd in Command::ALL {
            if let Some(keys) = cmd.mac_keys() {
                gpui::Keystroke::parse(keys).unwrap_or_else(|e| panic!("{keys}: {e:?}"));
                if let Some(prev) = seen.insert(keys, cmd) {
                    panic!("{keys} is bound to both {prev:?} and {cmd:?}");
                }
            }
        }
    }

    #[test]
    fn the_mac_scheme_frees_alt_for_the_terminal() {
        struct Defaults;
        impl wrk::keymap::GlobalKeysSource for Defaults {
            fn get(&self, _: GlobalAction) -> Option<&str> {
                None
            }
        }
        let (mut km, _) = wrk::keymap::KeyMap::build(&Defaults);
        apply_to_keymap(&mut km, Shortcuts::Mac);
        for &action in GlobalAction::ALL {
            let key = wrk::keymap::parse_key(action.default_binding()).unwrap();
            let still = km.lookup(&key);
            if action == GlobalAction::LeaderFocusProjects {
                assert_eq!(still, Some(action));
                assert_eq!(km.display(action), "⌃Space");
            } else {
                assert_eq!(still, None, "{action:?} still bound");
            }
        }
        assert_eq!(km.display(GlobalAction::NewClaudeTab), "⌘T");

        let (mut km, _) = wrk::keymap::KeyMap::build(&Defaults);
        apply_to_keymap(&mut km, Shortcuts::Standard);
        assert_eq!(km.display(GlobalAction::NewClaudeTab), "Alt+n");
    }
}
