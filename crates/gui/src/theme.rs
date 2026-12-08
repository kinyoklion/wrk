//! Colour tokens.
//!
//! As in crabcalc, the window is a slab of glass: smoke in the dark, frost in
//! the light. Translucency shows hierarchy. The terminals are the clearest
//! panes (crabcalc's display), the chrome and sidebar are denser glass (its
//! keypad), documents are paper (its tape), and dialogs are solid popovers.
//! The only colours are ribbon inks: red for "needs you", amber for "working",
//! and sage for "ready".

use gpui::{Hsla, Rgba, WindowAppearance, rgb};
use serde::{Deserialize, Serialize};

pub const UI_FONT: &str = "Atkinson Calc";
pub const MONO_FONT: &str = "Atkinson Calc Mono";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "System",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }

    pub fn is_dark(self, system: WindowAppearance) -> bool {
        match self {
            Appearance::System => matches!(
                system,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }
}

/// The surfaces whose glass can be set on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Panel {
    Chrome,
    Sidebar,
    Agent,
    Shell,
    Documents,
    Dialogs,
}

impl Panel {
    pub const ALL: [Panel; 6] = [
        Panel::Chrome,
        Panel::Sidebar,
        Panel::Agent,
        Panel::Shell,
        Panel::Documents,
        Panel::Dialogs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Panel::Chrome => "Header and status bar",
            Panel::Sidebar => "Sidebar",
            Panel::Agent => "Agent terminals",
            Panel::Shell => "Shell",
            Panel::Documents => "Documents",
            Panel::Dialogs => "Dialogs",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Panel::Chrome => "chrome",
            Panel::Sidebar => "sidebar",
            Panel::Agent => "agent",
            Panel::Shell => "shell",
            Panel::Documents => "documents",
            Panel::Dialogs => "dialogs",
        }
    }
}

/// One panel's glass: how much of the desktop shows through, and how milky
/// the glass is. Both run from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glass {
    pub transparency: f32,
    pub frost: f32,
}

impl Glass {
    pub const SOLID: Glass = Glass {
        transparency: 0.0,
        frost: 0.0,
    };

    pub fn clamped(self) -> Glass {
        Glass {
            transparency: self.transparency.clamp(0.0, 1.0),
            frost: self.frost.clamp(0.0, 1.0),
        }
    }

    pub fn see_through(self) -> bool {
        self.transparency > 0.001
    }
}

/// Named sets of panel glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Solid,
    Glass,
    Clear,
}

impl Preset {
    pub const ALL: [Preset; 3] = [Preset::Solid, Preset::Glass, Preset::Clear];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Solid => "Solid",
            Preset::Glass => "Glass",
            Preset::Clear => "Clear",
        }
    }

    pub fn glass(self, panel: Panel) -> Glass {
        let (transparency, frost) = match (self, panel) {
            (Preset::Solid, _) => return Glass::SOLID,
            // crabcalc's frosted background: chrome 82% solid, the display
            // clearer, paper almost opaque, popovers solid.
            (Preset::Glass, Panel::Chrome) => (0.18, 0.35),
            (Preset::Glass, Panel::Sidebar) => (0.22, 0.45),
            (Preset::Glass, Panel::Agent) => (0.16, 0.10),
            (Preset::Glass, Panel::Shell) => (0.20, 0.10),
            (Preset::Glass, Panel::Documents) => (0.08, 0.20),
            (Preset::Glass, Panel::Dialogs) => (0.0, 0.0),
            (Preset::Clear, Panel::Chrome) => (0.45, 0.30),
            (Preset::Clear, Panel::Sidebar) => (0.50, 0.35),
            (Preset::Clear, Panel::Agent) => (0.45, 0.05),
            (Preset::Clear, Panel::Shell) => (0.50, 0.05),
            (Preset::Clear, Panel::Documents) => (0.25, 0.25),
            (Preset::Clear, Panel::Dialogs) => (0.10, 0.40),
        };
        Glass {
            transparency,
            frost,
        }
    }
}

pub fn c(hex: u32, alpha: f32) -> Hsla {
    let mut color: Hsla = rgb(hex).into();
    color.a = alpha;
    color
}

fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let a: Rgba = a.into();
    let b: Rgba = b.into();
    let l = |x: f32, y: f32| x + (y - x) * t;
    Rgba {
        r: l(a.r, b.r),
        g: l(a.g, b.g),
        b: l(a.b, b.b),
        a: l(a.a, b.a),
    }
    .into()
}

#[derive(Clone, Copy)]
pub struct Inks {
    pub red: Hsla,
    pub amber: Hsla,
    pub sage: Hsla,
}

#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    glass: [Glass; 6],
    /// Solid base colour of each panel, before glass.
    bases: [Hsla; 6],
    veil: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    /// Hairlines between panes.
    pub edge: Hsla,
    /// The focused pane's edge.
    pub edge_focus: Hsla,
    pub popover_edge: Hsla,
    pub hover: Hsla,
    /// Selected segment, the shown tab, the selected row.
    pub selected: Hsla,
    /// Segmented-control and switch tracks; input fields.
    pub track: Hsla,
    pub scrim: Hsla,
    pub shadow: Hsla,
    pub ink: Inks,
    /// The equals key of crabcalc: the one strong control (primary buttons).
    pub strong_bg: Hsla,
    pub strong_fg: Hsla,
    pub selection: Hsla,
    pub terminal: TerminalPalette,
    /// Added and removed lines in the review.
    pub diff_added: Hsla,
    pub diff_removed: Hsla,
    pub code_bg: Hsla,
}

impl Theme {
    pub fn new(dark: bool, glass: impl Fn(Panel) -> Glass) -> Self {
        let glass = Panel::ALL.map(|p| glass(p).clamped());
        if dark {
            Self::smoke(glass)
        } else {
            Self::frost(glass)
        }
    }

    fn smoke(glass: [Glass; 6]) -> Self {
        let text = c(0xF2F2EE, 1.0);
        Theme {
            dark: true,
            glass,
            bases: [
                c(0x15191E, 1.0), // chrome
                c(0x13171B, 1.0), // sidebar
                c(0x0F1216, 1.0), // agent
                c(0x111418, 1.0), // shell
                c(0x1C2026, 1.0), // documents
                c(0x21262D, 1.0), // dialogs
            ],
            veil: c(0x343B45, 1.0),
            text,
            text_muted: c(0xF2F2EE, 0.62),
            text_faint: c(0xF2F2EE, 0.36),
            edge: c(0xFFFFFF, 0.07),
            edge_focus: c(0xFFFFFF, 0.22),
            popover_edge: c(0xFFFFFF, 0.10),
            hover: c(0xFFFFFF, 0.07),
            selected: c(0xFFFFFF, 0.13),
            track: c(0xFFFFFF, 0.07),
            scrim: c(0x000000, 0.35),
            shadow: c(0x000000, 0.45),
            ink: Inks {
                red: c(0xFF6F7A, 1.0),
                amber: c(0xE7B04B, 1.0),
                sage: c(0x6FC594, 1.0),
            },
            strong_bg: c(0xF2F1EC, 1.0),
            strong_fg: c(0x15191E, 1.0),
            selection: c(0x8FB3E8, 0.32),
            terminal: TerminalPalette::smoke(),
            diff_added: c(0x6FC594, 0.14),
            diff_removed: c(0xFF6F7A, 0.14),
            code_bg: c(0xFFFFFF, 0.05),
        }
    }

    fn frost(glass: [Glass; 6]) -> Self {
        let text = c(0x16181B, 1.0);
        Theme {
            dark: false,
            glass,
            bases: [
                c(0xE6EAEE, 1.0),
                c(0xDFE4E9, 1.0),
                c(0xF5F7F8, 1.0),
                c(0xF1F3F5, 1.0),
                c(0xFCFCFA, 1.0),
                c(0xFFFFFF, 1.0),
            ],
            veil: c(0xFFFFFF, 1.0),
            text,
            text_muted: c(0x16181B, 0.60),
            text_faint: c(0x16181B, 0.36),
            edge: c(0x000000, 0.07),
            edge_focus: c(0x000000, 0.22),
            popover_edge: c(0x000000, 0.10),
            hover: c(0x000000, 0.05),
            selected: c(0xFFFFFF, 0.92),
            track: c(0x000000, 0.06),
            scrim: c(0x000000, 0.18),
            shadow: c(0x000000, 0.16),
            ink: Inks {
                red: c(0xC42B3A, 1.0),
                amber: c(0xA2650C, 1.0),
                sage: c(0x2F8A5B, 1.0),
            },
            strong_bg: c(0x16181B, 1.0),
            strong_fg: c(0xF7F7F4, 1.0),
            selection: c(0x2E62C9, 0.22),
            terminal: TerminalPalette::frost(),
            diff_added: c(0x2F8A5B, 0.12),
            diff_removed: c(0xC42B3A, 0.11),
            code_bg: c(0x000000, 0.04),
        }
    }

    pub fn glass(&self, panel: Panel) -> Glass {
        self.glass[panel as usize]
    }

    /// Whether any panel lets the desktop through (the window then asks the
    /// compositor for blur).
    pub fn any_see_through(&self) -> bool {
        self.glass.iter().any(|g| g.see_through())
    }

    /// A panel's fill. Frost pulls the tint toward the veil and diffuses the
    /// glass: at the same transparency, frostier glass lets less through.
    /// Alpha never drops below a floor that keeps text off the raw backdrop.
    pub fn panel(&self, panel: Panel) -> Hsla {
        let glass = self.glass(panel);
        let base = self.bases[panel as usize];
        let tinted = mix(base, self.veil, glass.frost * 0.55);
        let alpha = 1.0 - glass.transparency * (1.0 - glass.frost * 0.45);
        Hsla {
            a: alpha.max(0.06),
            ..tinted
        }
    }

    /// A panel's colour with no glass, for things drawn on top of it that
    /// must be solid (a cell a program painted with the default background).
    pub fn panel_solid(&self, panel: Panel) -> Hsla {
        Hsla {
            a: 1.0,
            ..self.bases[panel as usize]
        }
    }
}

/// The colours a terminal draws with.
#[derive(Clone, Copy)]
pub struct TerminalPalette {
    pub foreground: Hsla,
    pub ansi: [u32; 16],
    pub cursor: Hsla,
}

impl TerminalPalette {
    fn smoke() -> Self {
        TerminalPalette {
            foreground: c(0xE8E8E3, 1.0),
            ansi: [
                0x1C2026, 0xFF6F7A, 0x6FC594, 0xE7B04B, 0x7AA7F0, 0xD08BE8, 0x5EC8CF, 0xDCDDD8,
                0x5B636E, 0xFF8F98, 0x8FD8AE, 0xF2C877, 0x9DBFF6, 0xDFA7F0, 0x86DBE0, 0xF7F7F4,
            ],
            cursor: c(0xF2F2EE, 0.85),
        }
    }

    fn frost() -> Self {
        TerminalPalette {
            foreground: c(0x1E2125, 1.0),
            ansi: [
                0x24272B, 0xC42B3A, 0x2F8A5B, 0xA2650C, 0x2E62C9, 0x9A3FB8, 0x1A8590, 0x8A9099,
                0x6B7280, 0xD9475A, 0x3DA46F, 0xB9781A, 0x4377DE, 0xAE55CC, 0x239CA8, 0xB4B9C0,
            ],
            cursor: c(0x16181B, 0.8),
        }
    }

    /// An xterm 256-colour index.
    pub fn indexed(&self, index: u8, overrides: &[Option<(u8, u8, u8)>; 16]) -> Hsla {
        let i = index as usize;
        if i < 16 {
            return match overrides[i] {
                Some((r, g, b)) => rgb_hsla(r, g, b),
                None => c(self.ansi[i], 1.0),
            };
        }
        if i < 232 {
            let i = i - 16;
            let level = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u8 };
            return rgb_hsla(level(i / 36), level((i / 6) % 6), level(i % 6));
        }
        let grey = (8 + (i - 232) * 10) as u8;
        rgb_hsla(grey, grey, grey)
    }
}

pub fn rgb_hsla(r: u8, g: u8, b: u8) -> Hsla {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_glass_is_opaque_and_clear_glass_keeps_a_floor() {
        let solid = Theme::new(true, |_| Glass::SOLID);
        assert!(!solid.any_see_through());
        for p in Panel::ALL {
            assert_eq!(solid.panel(p).a, 1.0);
        }
        let clear = Theme::new(false, |_| Glass {
            transparency: 1.0,
            frost: 0.0,
        });
        assert!(clear.any_see_through());
        assert!(clear.panel(Panel::Agent).a >= 0.06);
    }

    #[test]
    fn frost_makes_glass_less_see_through() {
        let theme = |frost| {
            Theme::new(true, move |_| Glass {
                transparency: 0.6,
                frost,
            })
        };
        assert!(theme(1.0).panel(Panel::Sidebar).a > theme(0.0).panel(Panel::Sidebar).a);
    }

    #[test]
    fn the_256_colour_cube_and_greys() {
        let p = TerminalPalette::smoke();
        let none = [None; 16];
        let white: Rgba = p.indexed(231, &none).into();
        assert!((white.r - 1.0).abs() < 0.01 && (white.b - 1.0).abs() < 0.01);
        let black: Rgba = p.indexed(16, &none).into();
        assert!(black.r < 0.01);
        let grey: Rgba = p.indexed(244, &none).into();
        assert!((grey.r - grey.g).abs() < 0.001);
        let set: Rgba = p
            .indexed(1, &{
                let mut o = none;
                o[1] = Some((0, 255, 0));
                o
            })
            .into();
        assert!(set.g > 0.99 && set.r < 0.01);
    }
}
