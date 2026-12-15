//! The terminal element: paints a pane's grid (a [`GridSnapshot`] copied out
//! of alacritty) cell by cell.
//!
//! Text is batched into runs of plain ASCII with one style and shaped with
//! the cell width forced, so columns line up whatever the font. Any other
//! character (wide CJK, symbols from a fallback font) is placed on its own
//! cell. Box-drawing and block characters are drawn as geometry, as terminal
//! emulators do, so Claude's frames join up without gaps between rows. The
//! default background is left transparent, so the panel's glass shows through.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ContentMask, Font, FontFeatures, FontStyle, FontWeight, Hsla, PathBuilder, Pixels,
    Point, SharedString, StrikethroughStyle, TextRun, UnderlineStyle, Window, canvas, fill, point,
    prelude::*, px, size,
};
use wrk::pane::terminal::{
    CellFlags, CursorKind, GridSnapshot, SnapCell, TermColor, TermNamedColor,
};

use crate::theme::TerminalPalette;

/// The terminal font at one size, and the cell it implies.
#[derive(Clone, Debug)]
pub struct CellMetrics {
    pub family: SharedString,
    pub font_size: Pixels,
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

impl CellMetrics {
    pub fn measure(family: &str, font_size: f32, window: &Window) -> Self {
        let font = font(SharedString::from(family.to_string()), false, false);
        let text = window.text_system();
        let id = text.resolve_font(&font);
        let size = px(font_size);
        let cell_width = text
            .advance(id, size, 'm')
            .map(|s| s.width)
            .unwrap_or(px(font_size * 0.6));
        CellMetrics {
            family: SharedString::from(family.to_string()),
            font_size: size,
            cell_width,
            line_height: px((font_size * 1.32).round()),
        }
    }

    /// How many `(rows, cols)` fit in `bounds`.
    pub fn grid_size(&self, bounds: Bounds<Pixels>) -> (u16, u16) {
        let cols = (f32::from(bounds.size.width) / f32::from(self.cell_width)).floor();
        let rows = (f32::from(bounds.size.height) / f32::from(self.line_height)).floor();
        (
            rows.clamp(1.0, 1000.0) as u16,
            cols.clamp(2.0, 1000.0) as u16,
        )
    }

    /// The 0-based `(col, row)` cell under `position`, clamped to the grid.
    pub fn cell_at(
        &self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        grid: (u16, u16),
    ) -> (usize, usize) {
        let x = f32::from(position.x - bounds.origin.x).max(0.0);
        let y = f32::from(position.y - bounds.origin.y).max(0.0);
        let col = (x / f32::from(self.cell_width)) as usize;
        let row = (y / f32::from(self.line_height)) as usize;
        (
            col.min(grid.1.saturating_sub(1) as usize),
            row.min(grid.0.saturating_sub(1) as usize),
        )
    }
}

pub fn font(family: SharedString, bold: bool, italic: bool) -> Font {
    Font {
        family,
        features: FontFeatures::disable_ligatures(),
        fallbacks: None,
        weight: if bold {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        },
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    }
}

/// Colours a terminal resolves its cells with.
#[derive(Clone, Copy)]
pub struct TermColors {
    pub palette: TerminalPalette,
    /// What "default background" means when a cell needs it solid (inverse
    /// video, the cursor's glyph).
    pub solid_bg: Hsla,
    pub selection: Hsla,
    pub link: Hsla,
}

/// Everything the element needs to paint one pane.
pub struct TermPaint {
    pub snapshot: GridSnapshot,
    pub metrics: CellMetrics,
    pub colors: TermColors,
    pub focused: bool,
    /// Where the grid was painted, for mapping the mouse to cells.
    pub bounds_out: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Text drawn dimmed (an exited agent's last screen).
    pub faded: bool,
    /// The link under the pointer while Ctrl is held (each row it is on,
    /// with its columns there), underlined: Ctrl+click opens it.
    pub link: Vec<(usize, Range<usize>)>,
}

pub fn terminal_element(paint: TermPaint) -> impl IntoElement {
    let bounds_out = paint.bounds_out.clone();
    canvas(
        move |bounds, _, _| bounds_out.set(Some(bounds)),
        move |bounds, _, window, cx| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint_grid(&paint, bounds, window, cx)
            })
        },
    )
    .size_full()
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn resolve(
    color: TermColor,
    colors: &TermColors,
    overrides: &[Option<(u8, u8, u8)>; 16],
) -> Option<Hsla> {
    let p = &colors.palette;
    Some(match color {
        TermColor::Spec(rgb) => crate::theme::rgb_hsla(rgb.r, rgb.g, rgb.b),
        TermColor::Indexed(i) => p.indexed(i, overrides),
        TermColor::Named(n) => {
            use TermNamedColor::*;
            let ansi = |i: u8| p.indexed(i, overrides);
            match n {
                Black => ansi(0),
                Red => ansi(1),
                Green => ansi(2),
                Yellow => ansi(3),
                Blue => ansi(4),
                Magenta => ansi(5),
                Cyan => ansi(6),
                White => ansi(7),
                BrightBlack => ansi(8),
                BrightRed => ansi(9),
                BrightGreen => ansi(10),
                BrightYellow => ansi(11),
                BrightBlue => ansi(12),
                BrightMagenta => ansi(13),
                BrightCyan => ansi(14),
                BrightWhite => ansi(15),
                DimBlack => dim(ansi(0)),
                DimRed => dim(ansi(1)),
                DimGreen => dim(ansi(2)),
                DimYellow => dim(ansi(3)),
                DimBlue => dim(ansi(4)),
                DimMagenta => dim(ansi(5)),
                DimCyan => dim(ansi(6)),
                DimWhite => dim(ansi(7)),
                Foreground | BrightForeground => p.foreground,
                DimForeground => dim(p.foreground),
                Cursor => p.cursor,
                Background => return None,
            }
        }
    })
}

fn dim(c: Hsla) -> Hsla {
    Hsla { a: c.a * 0.62, ..c }
}

/// A cell's foreground and (non-default) background after inverse video.
fn cell_colors(
    cell: &SnapCell,
    colors: &TermColors,
    overrides: &[Option<(u8, u8, u8)>; 16],
) -> (Hsla, Option<Hsla>) {
    let fg = resolve(cell.fg, colors, overrides).unwrap_or(colors.palette.foreground);
    let bg = resolve(cell.bg, colors, overrides);
    let (mut fg, bg) = if cell.flags.contains(CellFlags::INVERSE) {
        (bg.unwrap_or(colors.solid_bg), Some(fg))
    } else {
        (fg, bg)
    };
    if cell.flags.contains(CellFlags::DIM) {
        fg = dim(fg);
    }
    (fg, bg)
}

fn paint_grid(paint: &TermPaint, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let m = &paint.metrics;
    let snap = &paint.snapshot;
    let colors = &paint.colors;
    let cw = m.cell_width;
    let lh = m.line_height;
    let origin = bounds.origin;
    let cell_origin =
        |col: usize, row: usize| point(origin.x + cw * col as f32, origin.y + lh * row as f32);

    let style_at = |row: usize, col: usize, cell: &SnapCell| {
        let mut style = style_of(cell, colors, &snap.palette, paint.faded);
        if paint
            .link
            .iter()
            .any(|(r, cols)| *r == row && cols.contains(&col))
        {
            style.underline = true;
        }
        style
    };

    for (row, cells) in snap.rows.iter().enumerate() {
        // Backgrounds, merged into runs.
        let mut col = 0;
        while col < cells.len() {
            let (_, bg) = cell_colors(&cells[col], colors, &snap.palette);
            let selected = cells[col].selected;
            let start = col;
            col += 1;
            while col < cells.len() {
                let (_, next) = cell_colors(&cells[col], colors, &snap.palette);
                if next != bg || cells[col].selected != selected {
                    break;
                }
                col += 1;
            }
            let run = Bounds {
                origin: cell_origin(start, row),
                size: size(cw * (col - start) as f32, lh),
            };
            if let Some(bg) = bg {
                window.paint_quad(fill(run, bg));
            }
            if selected {
                window.paint_quad(fill(run, colors.selection));
            }
        }

        // Text.
        let mut col = 0;
        while col < cells.len() {
            let cell = &cells[col];
            if cell
                .flags
                .intersects(CellFlags::WIDE_CHAR_SPACER | CellFlags::LEADING_WIDE_CHAR_SPACER)
                || cell.flags.contains(CellFlags::HIDDEN)
            {
                col += 1;
                continue;
            }
            let style = style_at(row, col, cell);
            if cell.c == ' ' && !style.underline && !style.strike {
                col += 1;
                continue;
            }
            let at = cell_origin(col, row);
            if draw_block_char(
                cell.c,
                Bounds {
                    origin: at,
                    size: size(cw, lh),
                },
                style.fg,
                window,
            ) {
                col += 1;
                continue;
            }
            if !cell.c.is_ascii() || cell.zerowidth.is_some() {
                let wide = cell.flags.contains(CellFlags::WIDE_CHAR);
                let mut text = String::from(cell.c);
                if let Some(zw) = &cell.zerowidth {
                    text.push_str(zw);
                }
                let line = shape(&text, &[(text.len(), style)], m, None, window);
                let span = if wide { cw * 2.0 } else { cw };
                // Centre a glyph narrower than its cells; let a wider one
                // overhang (symbols from fallback fonts).
                let dx = ((span - line.width) / 2.0).max(px(0.0));
                let _ = line.paint(point(at.x + dx, at.y), lh, window, cx);
                col += if wide { 2 } else { 1 };
                continue;
            }
            // A run of plain ASCII in one style.
            let start = col;
            let mut text = String::new();
            while col < cells.len() {
                let c = &cells[col];
                if !c.c.is_ascii()
                    || c.zerowidth.is_some()
                    || c.flags.intersects(
                        CellFlags::WIDE_CHAR_SPACER
                            | CellFlags::LEADING_WIDE_CHAR_SPACER
                            | CellFlags::HIDDEN,
                    )
                    || is_block_char(c.c)
                    || style_at(row, col, c) != style
                {
                    break;
                }
                text.push(c.c);
                col += 1;
            }
            let trimmed = if style.underline || style.strike {
                text.as_str()
            } else {
                text.trim_end()
            };
            if !trimmed.is_empty() {
                let line = shape(trimmed, &[(trimmed.len(), style)], m, Some(cw), window);
                let _ = line.paint(cell_origin(start, row), lh, window, cx);
            }
        }
    }

    if let Some(cursor) = snap.cursor
        && cursor.row < snap.rows.len()
    {
        let at = cell_origin(cursor.col, cursor.row);
        let wide = snap.rows[cursor.row]
            .get(cursor.col)
            .is_some_and(|c| c.flags.contains(CellFlags::WIDE_CHAR));
        let w = if wide { cw * 2.0 } else { cw };
        let color = colors.palette.cursor;
        let shape_kind = if paint.focused {
            cursor.shape
        } else {
            CursorKind::Hollow
        };
        match shape_kind {
            CursorKind::Block => {
                window.paint_quad(fill(
                    Bounds {
                        origin: at,
                        size: size(w, lh),
                    },
                    color,
                ));
                if let Some(cell) = snap.rows[cursor.row].get(cursor.col)
                    && cell.c != ' '
                {
                    let mut style = style_of(cell, colors, &snap.palette, false);
                    style.fg = colors.solid_bg;
                    let text = String::from(cell.c);
                    let line = shape(&text, &[(text.len(), style)], m, Some(cw), window);
                    let _ = line.paint(at, lh, window, cx);
                }
            }
            CursorKind::Hollow => {
                let b = Bounds {
                    origin: at,
                    size: size(w, lh),
                };
                window.paint_quad(gpui::outline(b, color, gpui::BorderStyle::Solid));
            }
            CursorKind::Underline => {
                window.paint_quad(fill(
                    Bounds {
                        origin: point(at.x, at.y + lh - px(2.0)),
                        size: size(w, px(2.0)),
                    },
                    color,
                ));
            }
            CursorKind::Beam => {
                window.paint_quad(fill(
                    Bounds {
                        origin: at,
                        size: size(px(2.0), lh),
                    },
                    color,
                ));
            }
        }
    }
}

fn style_of(
    cell: &SnapCell,
    colors: &TermColors,
    overrides: &[Option<(u8, u8, u8)>; 16],
    faded: bool,
) -> Style {
    let (mut fg, _) = cell_colors(cell, colors, overrides);
    if faded {
        fg = Hsla {
            a: fg.a * 0.55,
            ..fg
        };
    }
    let underline = cell.flags.intersects(CellFlags::ALL_UNDERLINES) || cell.hyperlink;
    Style {
        fg: if cell.hyperlink && cell.fg == TermColor::Named(TermNamedColor::Foreground) {
            colors.link
        } else {
            fg
        },
        bold: cell.flags.contains(CellFlags::BOLD),
        italic: cell.flags.contains(CellFlags::ITALIC),
        underline,
        strike: cell.flags.contains(CellFlags::STRIKEOUT),
    }
}

fn shape(
    text: &str,
    runs: &[(usize, Style)],
    m: &CellMetrics,
    force_width: Option<Pixels>,
    window: &mut Window,
) -> gpui::ShapedLine {
    let runs: Vec<TextRun> = runs
        .iter()
        .map(|(len, s)| TextRun {
            len: *len,
            font: font(m.family.clone(), s.bold, s.italic),
            color: s.fg,
            background_color: None,
            underline: s.underline.then_some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(s.fg),
                wavy: false,
            }),
            strikethrough: s.strike.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(s.fg),
            }),
        })
        .collect();
    window.text_system().shape_line(
        SharedString::from(text.to_string()),
        m.font_size,
        &runs,
        force_width,
    )
}

fn is_block_char(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F)
}

/// The arms of a box-drawing character from the cell's centre: left, right,
/// up, down; 0 none, 1 light, 2 heavy, 3 double.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' => [1, 1, 0, 0],
        '━' => [2, 2, 0, 0],
        '│' => [0, 0, 1, 1],
        '┃' => [0, 0, 2, 2],
        '┌' | '╭' => [0, 1, 0, 1],
        '┐' | '╮' => [1, 0, 0, 1],
        '└' | '╰' => [0, 1, 1, 0],
        '┘' | '╯' => [1, 0, 1, 0],
        '┏' => [0, 2, 0, 2],
        '┓' => [2, 0, 0, 2],
        '┗' => [0, 2, 2, 0],
        '┛' => [2, 0, 2, 0],
        '├' => [0, 1, 1, 1],
        '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1],
        '┴' => [1, 1, 1, 0],
        '┼' => [1, 1, 1, 1],
        '┣' => [0, 2, 2, 2],
        '┫' => [2, 0, 2, 2],
        '┳' => [2, 2, 0, 2],
        '┻' => [2, 2, 2, 0],
        '╋' => [2, 2, 2, 2],
        '═' => [3, 3, 0, 0],
        '║' => [0, 0, 3, 3],
        '╔' => [0, 3, 0, 3],
        '╗' => [3, 0, 0, 3],
        '╚' => [0, 3, 3, 0],
        '╝' => [3, 0, 3, 0],
        '╴' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╵' => [0, 0, 1, 0],
        '╷' => [0, 0, 0, 1],
        _ => return None,
    })
}

/// Draw `c` as geometry if it is a box-drawing or block character this
/// handles; false leaves it to the font.
fn draw_block_char(c: char, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) -> bool {
    let x = cell.origin.x;
    let y = cell.origin.y;
    let w = cell.size.width;
    let h = cell.size.height;
    let rect = |x0: Pixels, y0: Pixels, x1: Pixels, y1: Pixels| Bounds {
        origin: point(x0, y0),
        size: size(x1 - x0, y1 - y0),
    };
    // Block elements.
    let block = match c {
        '█' => Some(rect(x, y, x + w, y + h)),
        '▀' => Some(rect(x, y, x + w, y + h / 2.0)),
        '▄' => Some(rect(x, y + h / 2.0, x + w, y + h)),
        '▌' => Some(rect(x, y, x + w / 2.0, y + h)),
        '▐' => Some(rect(x + w / 2.0, y, x + w, y + h)),
        '▁'..='▇' => {
            let eighths = c as u32 - '▁' as u32 + 1;
            Some(rect(x, y + h * (1.0 - eighths as f32 / 8.0), x + w, y + h))
        }
        '▉'..='▏' => {
            let eighths = 7 - (c as u32 - '▉' as u32);
            Some(rect(x, y, x + w * (eighths as f32 / 8.0), y + h))
        }
        '▔' => Some(rect(x, y, x + w, y + h / 8.0)),
        '▕' => Some(rect(x + w * 7.0 / 8.0, y, x + w, y + h)),
        _ => None,
    };
    if let Some(b) = block {
        window.paint_quad(fill(b, color));
        return true;
    }
    let shade = match c {
        '░' => Some(0.25),
        '▒' => Some(0.5),
        '▓' => Some(0.75),
        _ => None,
    };
    if let Some(a) = shade {
        window.paint_quad(fill(
            cell,
            Hsla {
                a: color.a * a,
                ..color
            },
        ));
        return true;
    }

    let Some([left, right, up, down]) = arms(c) else {
        return false;
    };
    let light = px((f32::from(w) / 9.0).round().max(1.0));
    let thick = |weight: u8| if weight == 2 { light * 2.0 } else { light };
    let cx = (x + w / 2.0 - light / 2.0).round();
    let cy = (y + h / 2.0 - light / 2.0).round();
    let rounded = matches!(c, '╭' | '╮' | '╯' | '╰');
    if rounded {
        let r = (w / 2.0).min(h / 2.0);
        let mid = point(cx + light / 2.0, cy + light / 2.0);
        let (from, to) = match c {
            '╭' => (point(mid.x, y + h), point(x + w, mid.y)),
            '╮' => (point(mid.x, y + h), point(x, mid.y)),
            '╯' => (point(mid.x, y), point(x, mid.y)),
            _ => (point(mid.x, y), point(x + w, mid.y)),
        };
        let vertical_end = point(mid.x, if from.y > mid.y { mid.y + r } else { mid.y - r });
        let horizontal_start = point(if to.x > mid.x { mid.x + r } else { mid.x - r }, mid.y);
        let mut path = PathBuilder::stroke(light);
        path.move_to(from);
        path.line_to(vertical_end);
        path.curve_to(horizontal_start, mid);
        path.line_to(to);
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
        return true;
    }
    let mut arm = |weight: u8, b: Bounds<Pixels>, horizontal: bool| {
        if weight == 0 {
            return;
        }
        if weight == 3 {
            // Double: two light lines either side of the centre line.
            let gap = light;
            let (a, bb) = if horizontal {
                (
                    Bounds {
                        origin: point(b.origin.x, b.origin.y - gap),
                        size: b.size,
                    },
                    Bounds {
                        origin: point(b.origin.x, b.origin.y + gap),
                        size: b.size,
                    },
                )
            } else {
                (
                    Bounds {
                        origin: point(b.origin.x - gap, b.origin.y),
                        size: b.size,
                    },
                    Bounds {
                        origin: point(b.origin.x + gap, b.origin.y),
                        size: b.size,
                    },
                )
            };
            window.paint_quad(fill(a, color));
            window.paint_quad(fill(bb, color));
        } else {
            window.paint_quad(fill(b, color));
        }
    };
    let tl = thick(left.max(right));
    let tv = thick(up.max(down));
    let hy = (y + h / 2.0 - tl / 2.0).round();
    let vx = (x + w / 2.0 - tv / 2.0).round();
    arm(left, rect(x, hy, vx + tv, hy + thick(left)), true);
    arm(right, rect(vx, hy, x + w, hy + thick(right)), true);
    arm(up, rect(vx, y, vx + thick(up), hy + tl), false);
    arm(down, rect(vx, hy, vx + thick(down), y + h), false);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_box_char_with_arms_is_in_the_drawn_range() {
        for c in "─━│┃┌╭┐╮└╰┘╯├┤┬┴┼═║╔╗╚╝╴╶╵╷".chars()
        {
            assert!(arms(c).is_some(), "{c}");
            assert!(is_block_char(c), "{c}");
        }
        assert!(arms('a').is_none());
        assert!(!is_block_char('a'));
    }

    #[test]
    fn cells_map_from_pixels_and_clamp() {
        let m = CellMetrics {
            family: "x".into(),
            font_size: px(14.0),
            cell_width: px(8.0),
            line_height: px(18.0),
        };
        let b = Bounds {
            origin: point(px(100.0), px(50.0)),
            size: size(px(800.0), px(360.0)),
        };
        assert_eq!(m.grid_size(b), (20, 100));
        assert_eq!(m.cell_at(b, point(px(117.0), px(87.0)), (20, 100)), (2, 2));
        assert_eq!(
            m.cell_at(b, point(px(5000.0), px(5000.0)), (20, 100)),
            (99, 19)
        );
        assert_eq!(m.cell_at(b, point(px(0.0), px(0.0)), (20, 100)), (0, 0));
    }
}
