//! The `Alt+j` list of files sessions sent to this machine.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use super::modal::centered_rect;
use super::{bordered, cell_width, truncate_to_width};
use crate::settings::Theme;
use crate::transfer::human_size;
use crate::transfer::received::ReceivedFile;

/// One received file with how its project and session are named.
#[derive(Debug, Clone)]
pub struct ReceivedRow {
    pub file: ReceivedFile,
    pub project: String,
    pub session: String,
    /// The file is still where it was saved.
    pub exists: bool,
}

impl ReceivedRow {
    /// The file's name.
    pub fn name(&self) -> String {
        self.file.path.file_name().map_or_else(
            || self.file.path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
    }

    /// Where it came from: "project · session".
    pub fn origin(&self) -> String {
        if self.session.is_empty() {
            self.project.clone()
        } else {
            format!("{} · {}", self.project, self.session)
        }
    }

    fn haystack(&self) -> String {
        format!(
            "{} {} {}",
            self.file.path.display(),
            self.project,
            self.session
        )
        .to_lowercase()
    }
}

#[derive(Debug, Clone, Default)]
pub struct ReceivedListModal {
    /// Every received file, newest first.
    pub rows: Vec<ReceivedRow>,
    /// Unix seconds the rows were built at (for "5m ago").
    pub now: u64,
    pub query: crate::ui::input::TextInput,
    /// The `/` filter line is taking keys.
    pub filtering: bool,
    /// Index into [`visible`](Self::visible).
    pub selected: usize,
}

impl ReceivedListModal {
    /// Replace the rows, keeping the selection on the same file.
    pub fn set_rows(&mut self, rows: Vec<ReceivedRow>, now: u64) {
        let path = self.selected_row().map(|r| r.file.path.clone());
        self.rows = rows;
        self.now = now;
        if let Some(path) = path
            && let Some(i) = self
                .visible()
                .iter()
                .position(|&i| self.rows[i].file.path == path)
        {
            self.selected = i;
        }
        self.clamp();
    }

    /// Indices into `rows` of what the filter lets through.
    pub fn visible(&self) -> Vec<usize> {
        let needle = self.query.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| needle.is_empty() || r.haystack().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn selected_row(&self) -> Option<&ReceivedRow> {
        self.visible()
            .get(self.selected)
            .and_then(|&i| self.rows.get(i))
    }

    pub fn select_next(&mut self) {
        if self.selected + 1 < self.visible().len() {
            self.selected += 1;
        }
    }

    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Keep the selection within what's listed.
    pub fn clamp(&mut self) {
        self.selected = self.selected.min(self.visible().len().saturating_sub(1));
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<Position> {
        let popup = centered_rect(90, 70, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" received files ")
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);
        if inner.height < 3 || inner.width < 20 {
            return None;
        }
        let width = inner.width as usize;
        let mut y = inner.y;
        let bottom = inner.y + inner.height;
        let line_at = |y: u16| Rect {
            y,
            height: 1,
            ..inner
        };

        let mut cursor = None;
        self.query.forget_drawn();
        if self.filtering || !self.query.is_empty() {
            let line = line_at(y);
            Paragraph::new(Span::styled("/ ", Style::default().fg(theme.accent))).render(line, buf);
            let field = Rect {
                x: line.x + 2,
                width: line.width.saturating_sub(2),
                ..line
            };
            let at = self.query.render(field, buf, Style::default());
            if self.filtering {
                cursor = Some(at);
            }
            y += 1;
        }

        let footer_y = bottom - 1;
        let visible = self.visible();
        let list_height = footer_y.saturating_sub(y) as usize;
        if visible.is_empty() {
            let note = if self.rows.is_empty() {
                "No files yet. Files a plugin's session sends to this machine show up here."
            } else {
                "(no matches)"
            };
            Paragraph::new(truncate_to_width(note, width))
                .style(Style::default().fg(theme.hint))
                .render(line_at(y), buf);
        }
        let start = self.selected.saturating_sub(list_height.saturating_sub(1));
        for (offset, &idx) in visible.iter().enumerate().skip(start).take(list_height) {
            let row_y = y + (offset - start) as u16;
            let line = self.row_line(&self.rows[idx], width, theme);
            let mut para = Paragraph::new(line);
            if offset == self.selected {
                para = para.style(
                    Style::default()
                        .fg(theme.accent_fg)
                        .bg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
            }
            para.render(line_at(row_y), buf);
        }

        let footer = if self.filtering {
            "type to filter   Enter: done   Esc: clear"
        } else {
            "Enter: open   r: reveal   v: view in wrk   y: copy path   d: forget   /: filter   Esc: close"
        };
        Paragraph::new(truncate_to_width(footer, width))
            .style(Style::default().fg(theme.hint))
            .render(line_at(footer_y), buf);
        cursor
    }

    fn row_line(&self, r: &ReceivedRow, width: usize, theme: &Theme) -> Line<'static> {
        let hint = Style::default().fg(theme.hint);
        let fixed = format!(
            "{:>9}  {:>8}  ",
            human_size(r.file.size),
            ago(self.now, r.file.received_at)
        );
        let room = width.saturating_sub(cell_width(&fixed));
        let origin = truncate_to_width(&r.origin(), room / 3);
        let gone = if r.exists { "" } else { " (gone)" };
        let name_room = room.saturating_sub(cell_width(&origin) + cell_width(gone) + 2);
        let name = truncate_to_width(&r.name(), name_room);
        let pad = name_room.saturating_sub(cell_width(&name));
        let name_style = if r.exists {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            hint.add_modifier(Modifier::CROSSED_OUT)
        };
        Line::from(vec![
            Span::styled(fixed, hint),
            Span::styled(name, name_style),
            Span::styled(gone.to_string(), hint),
            Span::raw(" ".repeat(pad + 2)),
            Span::styled(origin, hint),
        ])
    }
}

/// How long ago `then` was, briefly: "just now", "5m ago", "3h ago", "2d ago".
pub fn ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, project: &str, exists: bool) -> ReceivedRow {
        ReceivedRow {
            file: ReceivedFile {
                path: format!("/d/{name}").into(),
                project: project.into(),
                session_id: None,
                tab_name: String::new(),
                size: 2048,
                received_at: 1000,
            },
            project: project.into(),
            session: "main".into(),
            exists,
        }
    }

    fn text(buf: &Buffer) -> String {
        let area = buf.area;
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn ages_read_briefly() {
        assert_eq!(ago(100, 90), "just now");
        assert_eq!(ago(1000, 400), "10m ago");
        assert_eq!(ago(4 * 3600, 0), "4h ago");
        assert_eq!(ago(3 * 86400, 0), "3d ago");
        assert_eq!(ago(0, 10), "just now");
    }

    #[test]
    fn filters_and_keeps_the_selection_on_its_file() {
        let mut m = ReceivedListModal::default();
        m.set_rows(
            vec![row("a.md", "web", true), row("b.png", "api", true)],
            2000,
        );
        m.select_next();
        assert_eq!(m.selected_row().unwrap().name(), "b.png");
        // A new file arrives on top; the selection stays on b.png.
        m.set_rows(
            vec![
                row("c.md", "web", true),
                row("a.md", "web", true),
                row("b.png", "api", true),
            ],
            2000,
        );
        assert_eq!(m.selected_row().unwrap().name(), "b.png");
        m.query = "web".into();
        m.clamp();
        assert_eq!(m.visible(), vec![0, 1]);
    }

    #[test]
    fn renders_rows_with_gone_files_marked() {
        let mut m = ReceivedListModal::default();
        m.set_rows(
            vec![row("a.md", "web", true), row("old.md", "web", false)],
            1000 + 120,
        );
        let area = Rect::new(0, 0, 100, 20);
        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &Theme::default());
        let text = text(&buf);
        assert!(text.contains("received files"), "{text}");
        assert!(text.contains("a.md"), "{text}");
        assert!(text.contains("old.md (gone)"), "{text}");
        assert!(text.contains("2.0 KB"), "{text}");
        assert!(text.contains("2m ago"), "{text}");
        assert!(text.contains("web · main"), "{text}");
    }
}
