//! `~/.config/wrk/gui.toml`: the window's own settings. Everything else
//! (projects, harnesses, plugins, keys) is shared with the TUI through
//! `projects.toml` and `settings.toml`, which the GUI never rewrites.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::theme::{Appearance, Glass, MONO_FONT, Panel, Preset};

pub const DEFAULT_FONT_SIZE: f32 = 14.0;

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
}
