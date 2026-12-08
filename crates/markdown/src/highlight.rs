//! Code-block syntax highlighting via syntect (feature `highlight`).

use std::sync::OnceLock;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Style as SynStyle, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

struct Assets {
    syntaxes: SyntaxSet,
    theme: Theme,
    /// For light backgrounds (the GUI's light appearance).
    light: Theme,
}

fn assets() -> &'static Assets {
    static ASSETS: OnceLock<Assets> = OnceLock::new();
    ASSETS.get_or_init(|| {
        let syntaxes = SyntaxSet::load_defaults_newlines();
        let mut themes = ThemeSet::load_defaults();
        let light = themes
            .themes
            .remove("InspiredGitHub")
            .or_else(|| themes.themes.values().next().cloned())
            .expect("syntect ships at least one default theme");
        // A dark, widely-recognizable default that ships with syntect.
        let theme = themes
            .themes
            .remove("base16-ocean.dark")
            .or_else(|| themes.themes.values().next().cloned())
            .expect("syntect ships at least one default theme");
        Assets {
            syntaxes,
            theme,
            light,
        }
    })
}

/// Highlight a fenced code block. Returns `None` when the language is unknown,
/// so the caller can fall back to plain rendering.
pub fn highlight_block(source: &str, lang: &str) -> Option<Vec<Line<'static>>> {
    let assets = assets();
    let syntax = if lang.is_empty() {
        return None;
    } else {
        assets.syntaxes.find_syntax_by_token(lang)?
    };

    let mut hl = HighlightLines::new(syntax, &assets.theme);
    let mut lines = Vec::new();
    for raw in LinesWithEndings::from(source) {
        let Ok(ranges) = hl.highlight_line(raw, &assets.syntaxes) else {
            return None;
        };
        let spans: Vec<Span<'static>> = ranges
            .into_iter()
            .map(|(style, text)| {
                Span::styled(
                    text.trim_end_matches('\n').to_string(),
                    syn_to_ratatui(style),
                )
            })
            .collect();
        lines.push(Line::from(spans));
    }
    Some(lines)
}

fn syn_to_ratatui(style: SynStyle) -> Style {
    let fg = style.foreground;
    Style::default().fg(Color::Rgb(fg.r, fg.g, fg.b))
}

/// One highlighted line: runs of text and their foreground colour.
pub type ColoredLine = Vec<(String, (u8, u8, u8))>;

/// Highlight a code block for a frontend that isn't ratatui, with a theme for
/// a dark or a light background. `None` when the language is unknown.
pub fn highlight_colored(source: &str, lang: &str, dark: bool) -> Option<Vec<ColoredLine>> {
    let assets = assets();
    if lang.is_empty() {
        return None;
    }
    let syntax = assets.syntaxes.find_syntax_by_token(lang)?;
    let theme = if dark { &assets.theme } else { &assets.light };
    let mut hl = HighlightLines::new(syntax, theme);
    let mut lines = Vec::new();
    for raw in LinesWithEndings::from(source) {
        let ranges = hl.highlight_line(raw, &assets.syntaxes).ok()?;
        lines.push(
            ranges
                .into_iter()
                .map(|(style, text)| {
                    let fg = style.foreground;
                    (text.trim_end_matches('\n').to_string(), (fg.r, fg.g, fg.b))
                })
                .collect(),
        );
    }
    Some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colored_highlighting_differs_between_dark_and_light() {
        let dark = highlight_colored("fn main() {}\n", "rust", true).unwrap();
        let light = highlight_colored("fn main() {}\n", "rust", false).unwrap();
        let text: String = dark[0].iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(text, "fn main() {}");
        assert_ne!(dark, light);
        assert!(highlight_colored("x", "no-such-language", true).is_none());
    }
}
