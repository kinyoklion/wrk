//! `~/.config/wrk/gui.toml`: the window's own settings. Everything else
//! (projects, harnesses, plugins, keys) is shared with the TUI through
//! `projects.toml` and `settings.toml`, which the GUI never rewrites.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::theme::{Appearance, Glass, MONO_FONT, Panel, Preset};

pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// Which keys run wrk's commands (see docs/gui-macos.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shortcuts {
    /// ⌘ runs wrk's commands, with Mac conventions (⌘T, ⌘W, ⇧⌘[ …) and the
    /// menu bar; Option belongs to the terminal.
    Mac,
    /// The TUI's keys: `Alt+…`, `Ctrl+Space`, `F12`, and `[keys.global]`.
    Standard,
}

impl Default for Shortcuts {
    fn default() -> Self {
        if cfg!(target_os = "macos") {
            Shortcuts::Mac
        } else {
            Shortcuts::Standard
        }
    }
}

impl Shortcuts {
    pub const ALL: [Shortcuts; 2] = [Shortcuts::Mac, Shortcuts::Standard];

    pub fn label(self) -> &'static str {
        match self {
            Shortcuts::Mac => "Mac",
            Shortcuts::Standard => "wrk (Alt)",
        }
    }
}

/// With [`Shortcuts::Mac`], which Option keys send Meta (an `ESC` prefix:
/// readline's word motion, Claude Code's Option+Enter) instead of typing
/// characters (é, ∫, ˜).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionAsAlt {
    None,
    #[default]
    Left,
    Right,
    Both,
}

impl OptionAsAlt {
    pub const ALL: [OptionAsAlt; 4] = [
        OptionAsAlt::None,
        OptionAsAlt::Left,
        OptionAsAlt::Right,
        OptionAsAlt::Both,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OptionAsAlt::None => "Neither",
            OptionAsAlt::Left => "Left",
            OptionAsAlt::Right => "Right",
            OptionAsAlt::Both => "Both",
        }
    }

    /// Whether Option sends Meta with these sides held.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn is_meta(self, left: bool, right: bool) -> bool {
        match self {
            OptionAsAlt::None => false,
            OptionAsAlt::Left => left,
            OptionAsAlt::Right => right,
            OptionAsAlt::Both => left || right,
        }
    }
}

/// The largest window blur, in points, that `blur = 1.0` means.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const MAX_BLUR_RADIUS: f32 = 60.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuiConfig {
    pub appearance: Appearance,
    pub terminal_font: String,
    pub terminal_font_size: f32,
    /// Per-panel glass, keyed by panel (`chrome`, `sidebar`, `agent`, `shell`,
    /// `documents`, `dialogs`). Missing panels use the Glass preset.
    pub panel: BTreeMap<Panel, Glass>,
    /// The window's last size, restored at launch.
    pub window_width: f32,
    pub window_height: f32,
    /// The window's last position (top-left, in points), restored at launch
    /// when it is still on screen.
    pub window_x: Option<f32>,
    pub window_y: Option<f32>,
    /// Which keys run wrk's commands. Default: `mac` on macOS, else `standard`.
    pub shortcuts: Shortcuts,
    /// With `shortcuts = "mac"`: which Option keys send Meta to the terminal.
    pub option_as_alt: OptionAsAlt,
    /// How strongly the desktop behind see-through panels is blurred, 0–1.
    /// macOS draws it; elsewhere the compositor decides and this is unused.
    pub blur: f32,
    /// How far a mouse wheel scrolls, everywhere in the window: at 1 a notch
    /// is three lines on every platform (see `scroll.rs`).
    pub wheel_scroll: f32,
    /// How far a trackpad scrolls: at 1 the content follows the fingers, as
    /// in native apps.
    pub trackpad_scroll: f32,
    /// Documents fill their pane (`true`) or keep to a page-like column.
    pub document_full_width: bool,
}

impl Default for GuiConfig {
    fn default() -> Self {
        GuiConfig {
            appearance: Appearance::System,
            terminal_font: MONO_FONT.to_string(),
            terminal_font_size: DEFAULT_FONT_SIZE,
            panel: BTreeMap::new(),
            window_width: 1280.0,
            window_height: 800.0,
            window_x: None,
            window_y: None,
            shortcuts: Shortcuts::default(),
            option_as_alt: OptionAsAlt::default(),
            blur: 0.35,
            wheel_scroll: 1.0,
            trackpad_scroll: 1.0,
            document_full_width: false,
        }
    }
}

impl GuiConfig {
    pub fn glass(&self, panel: Panel) -> Glass {
        self.panel
            .get(&panel)
            .copied()
            .unwrap_or_else(|| Preset::Glass.glass(panel))
            .clamped()
    }

    pub fn set_glass(&mut self, panel: Panel, glass: Glass) {
        self.panel.insert(panel, glass.clamped());
    }

    pub fn apply_preset(&mut self, preset: Preset) {
        for panel in Panel::ALL {
            self.panel.insert(panel, preset.glass(panel));
        }
    }

    /// The preset every panel currently matches, if any.
    pub fn preset(&self) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| {
            Panel::ALL
                .iter()
                .all(|&panel| self.glass(panel) == p.glass(panel))
        })
    }

    pub fn font_size(&self) -> f32 {
        self.terminal_font_size.clamp(8.0, 32.0)
    }

    /// The wheel and trackpad speeds, kept in a range that still scrolls.
    pub fn scroll_speeds(&self) -> crate::scroll::Speeds {
        let keep = |s: f32| {
            if s.is_finite() {
                s.clamp(crate::scroll::MIN_SPEED, crate::scroll::MAX_SPEED)
            } else {
                1.0
            }
        };
        crate::scroll::Speeds {
            wheel: keep(self.wheel_scroll),
            trackpad: keep(self.trackpad_scroll),
        }
    }

    /// The blur radius in points for [`Self::blur`].
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn blur_radius(&self) -> u32 {
        (self.blur.clamp(0.0, 1.0) * MAX_BLUR_RADIUS).round() as u32
    }
}

fn path() -> Option<PathBuf> {
    wrk::store::config_path()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("gui.toml")))
}

pub fn load() -> GuiConfig {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| toml::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(config: &GuiConfig) {
    if cfg!(test) {
        return;
    }
    let Some(path) = path() else {
        return;
    };
    let Ok(text) = toml::to_string_pretty(config) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("toml.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_fills_in_missing_panels() {
        let mut config = GuiConfig {
            appearance: Appearance::Dark,
            ..GuiConfig::default()
        };
        config.set_glass(
            Panel::Agent,
            Glass {
                transparency: 0.5,
                frost: 0.25,
            },
        );
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("[panel.agent]"), "{text}");
        let back: GuiConfig = toml::from_str(&text).unwrap();
        assert_eq!(back, config);
        assert_eq!(back.glass(Panel::Shell), Preset::Glass.glass(Panel::Shell));
    }

    #[test]
    fn an_empty_file_is_the_defaults_and_presets_are_recognised() {
        let mut config: GuiConfig = toml::from_str("").unwrap();
        assert_eq!(config.preset(), Some(Preset::Glass));
        config.apply_preset(Preset::Solid);
        assert_eq!(config.preset(), Some(Preset::Solid));
        config.set_glass(
            Panel::Chrome,
            Glass {
                transparency: 0.9,
                frost: 0.0,
            },
        );
        assert_eq!(config.preset(), None);
    }

    #[test]
    fn mac_settings_round_trip_and_default_by_platform() {
        let config: GuiConfig = toml::from_str("").unwrap();
        assert_eq!(config.shortcuts, Shortcuts::default());
        assert_eq!(config.option_as_alt, OptionAsAlt::Left);
        let config: GuiConfig =
            toml::from_str("shortcuts = \"standard\"\noption_as_alt = \"both\"\nblur = 2.0\n")
                .unwrap();
        assert_eq!(config.shortcuts, Shortcuts::Standard);
        assert_eq!(config.option_as_alt, OptionAsAlt::Both);
        assert_eq!(config.blur_radius(), MAX_BLUR_RADIUS as u32);
        let text = toml::to_string_pretty(&config).unwrap();
        assert!(text.contains("shortcuts = \"standard\""), "{text}");
    }

    #[test]
    fn option_sides() {
        assert!(OptionAsAlt::Left.is_meta(true, false));
        assert!(!OptionAsAlt::Left.is_meta(false, true));
        assert!(OptionAsAlt::Right.is_meta(false, true));
        assert!(OptionAsAlt::Both.is_meta(false, true));
        assert!(!OptionAsAlt::None.is_meta(true, true));
    }

    #[test]
    fn values_are_clamped() {
        let config: GuiConfig = toml::from_str(
            "terminal_font_size = 200\n[panel.sidebar]\ntransparency = 3\nfrost = -1\n",
        )
        .unwrap();
        assert_eq!(config.font_size(), 32.0);
        assert_eq!(
            config.glass(Panel::Sidebar),
            Glass {
                transparency: 1.0,
                frost: 0.0
            }
        );
    }

    #[test]
    fn scroll_speeds() {
        use crate::scroll::{MIN_SPEED, Speeds};
        let config: GuiConfig = toml::from_str("").unwrap();
        assert_eq!(config.scroll_speeds(), Speeds::default());
        let config: GuiConfig =
            toml::from_str("wheel_scroll = 0\ntrackpad_scroll = 2.5\n").unwrap();
        assert_eq!(
            config.scroll_speeds(),
            Speeds {
                wheel: MIN_SPEED,
                trackpad: 2.5
            }
        );
    }
}
