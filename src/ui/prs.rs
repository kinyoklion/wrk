//! The `Alt+g` list of every pull request sessions opened.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};
use wrk_plugin::proto::{Checks, PrState, Review};

use super::modal::centered_rect;
use super::{bordered, cell_width, truncate_to_width};
use crate::prs::{PrRow, PrUrgency, shown_by_default};
use crate::settings::Theme;

/// One PR with how its project and session are named.
#[derive(Debug, Clone)]
pub struct PrListRow {
    pub row: PrRow,
    pub project: String,
    pub session: String,
}

impl PrListRow {
    fn haystack(&self) -> String {
        let pr = &self.row.pr;
        format!(
            "{}#{} {} {} {} {}",
            pr.repo,
            pr.number,
            pr.title.as_deref().unwrap_or_default(),
            self.project,
            self.session,
            state_label(pr.state),
        )
        .to_lowercase()
    }
}

#[derive(Debug, Clone, Default)]
pub struct PrListModal {
    /// Every PR, newest first.
    pub rows: Vec<PrListRow>,
    /// Unix seconds the rows were built at (for hiding old finished PRs).
    pub now: u64,
    pub query: crate::ui::input::TextInput,
    /// The `/` filter line is taking keys.
    pub filtering: bool,
    /// Index into [`visible`](Self::visible).
    pub selected: usize,
    /// Show merged and closed PRs however long ago they finished (`m`).
    pub show_all: bool,
    /// The last status poll's failure.
    pub error: Option<String>,
}

impl PrListModal {
    /// Replace the rows, keeping the selection on the same PR.
    pub fn set_rows(&mut self, rows: Vec<PrListRow>, now: u64) {
        let url = self.selected_row().map(|r| r.row.pr.url.clone());
        self.rows = rows;
        self.now = now;
        if let Some(url) = url
            && let Some(i) = self
                .visible()
                .iter()
                .position(|&i| self.rows[i].row.pr.url == url)
        {
            self.selected = i;
        }
        self.clamp();
    }

    /// Indices into `rows` of what's listed: the filter's matches, and
    /// finished PRs only while recent (or with `m`).
    pub fn visible(&self) -> Vec<usize> {
        let needle = self.query.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| self.show_all || shown_by_default(&r.row.pr, self.now))
            .filter(|(_, r)| needle.is_empty() || r.haystack().contains(&needle))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn selected_row(&self) -> Option<&PrListRow> {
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
        let hidden = self.rows.len() - self.visible_unfiltered();
        let title = if self.show_all || hidden == 0 {
            " pull requests ".to_string()
        } else {
            format!(" pull requests ({hidden} older merged/closed hidden: m) ")
        };
        let block = bordered(theme)
            .title(title)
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

        // The filter line, while there is one.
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
        if let Some(error) = &self.error {
            Paragraph::new(truncate_to_width(&format!("⚠ {error}"), width))
                .style(Style::default().fg(theme.error))
                .render(line_at(y), buf);
            y += 1;
        }

        let footer_y = bottom - 1;
        let visible = self.visible();
        let list_height = footer_y.saturating_sub(y) as usize;
        if visible.is_empty() {
            let note = if self.rows.is_empty() {
                "No pull requests yet. PRs a Claude session opens with `gh pr create` show up here \
                 (run `wrk install-hooks` once)."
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
            "Enter: open in browser   s: show session   y: copy url   r: refresh   m: merged/closed   /: filter   Esc: close"
        };
        Paragraph::new(truncate_to_width(footer, width))
            .style(Style::default().fg(theme.hint))
            .render(line_at(footer_y), buf);
        cursor
    }

    /// How many rows pass the merged/closed rule alone.
    fn visible_unfiltered(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| self.show_all || shown_by_default(&r.row.pr, self.now))
            .count()
    }

    fn row_line(&self, r: &PrListRow, width: usize, theme: &Theme) -> Line<'static> {
        let pr = &r.row.pr;
        let (state, state_color) = (state_label(pr.state), state_color(pr.state, theme));
        let (checks, checks_color) = match pr.checks {
            Some(Checks::Passing) => ("✓", theme.status_waiting),
            Some(Checks::Failing) => ("✗", theme.status_attention),
            Some(Checks::Pending) => ("●", theme.status_busy),
            Some(Checks::Unknown) => ("?", theme.hint),
            None => (" ", theme.hint),
        };
        let (review, review_color) = match pr.review {
            Some(Review::Approved) => ("approved", theme.status_waiting),
            Some(Review::ChangesRequested) => ("changes", theme.status_attention),
            Some(Review::ReviewRequired) => ("review", theme.status_busy),
            Some(Review::Unknown) | None => ("", theme.hint),
        };
        let number = format!("{}#{}", pr.repo, pr.number);
        let mut where_ = format!("{} · {}", r.project, r.session);
        if !r.row.session_live {
            where_.push_str(" (closed)");
        }
        let fixed = format!("{state:<7}{checks} {review:<9}{number}  ");
        let room = width.saturating_sub(cell_width(&fixed));
        // The title takes what's left after the project and session (which
        // get at most a third of the row).
        let where_ = truncate_to_width(&where_, room / 3);
        let title_room = room.saturating_sub(cell_width(&where_) + 2);
        let title = truncate_to_width(pr.title.as_deref().unwrap_or("…"), title_room);
        let pad = title_room.saturating_sub(cell_width(&title));
        let hint = Style::default().fg(theme.hint);
        Line::from(vec![
            Span::styled(format!("{state:<7}"), Style::default().fg(state_color)),
            Span::styled(checks.to_string(), Style::default().fg(checks_color)),
            Span::raw(" "),
            Span::styled(format!("{review:<9}"), Style::default().fg(review_color)),
            Span::styled(number, Style::default().add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::raw(title),
            Span::raw(" ".repeat(pad + 2)),
            Span::styled(where_, hint),
        ])
    }
}

fn state_label(state: PrState) -> &'static str {
    match state {
        PrState::Open => "open",
        PrState::Draft => "draft",
        PrState::Merged => "merged",
        PrState::Closed => "closed",
        PrState::Unknown => "?",
    }
}

fn state_color(state: PrState, theme: &Theme) -> Color {
    match state {
        PrState::Open => theme.status_waiting,
        PrState::Draft | PrState::Unknown => theme.hint,
        PrState::Merged => Color::Magenta,
        PrState::Closed => theme.status_attention,
    }
}

/// The sidebar marker's color for a session's most urgent PR.
pub fn urgency_color(urgency: PrUrgency, theme: &Theme) -> Color {
    match urgency {
        PrUrgency::Failing => theme.status_attention,
        PrUrgency::Pending => theme.status_busy,
        PrUrgency::Open => theme.status_waiting,
        PrUrgency::Done => Color::Magenta,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prs::PrSource;
    use wrk_plugin::proto::PullRequest;

    fn row(n: u64, state: PrState, checks: Option<Checks>) -> PrListRow {
        PrListRow {
            row: PrRow {
                project: "wrk".into(),
                session: Some("s".into()),
                tab_name: None,
                source: PrSource::Local,
                session_live: n % 2 == 0,
                pr: PullRequest {
                    title: Some(format!("change number {n}")),
                    state,
                    checks,
                    review: Some(Review::Approved),
                    checked_at: Some(0),
                    ..PullRequest::from_url(&format!("https://github.com/o/r/pull/{n}"), n).unwrap()
                },
            },
            project: "wrk".into(),
            session: "main".into(),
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
    fn renders_rows_and_survives_tiny_areas() {
        let mut m = PrListModal::default();
        m.set_rows(
            vec![
                row(2, PrState::Open, Some(Checks::Failing)),
                row(1, PrState::Merged, None),
            ],
            SHOW_SECS,
        );
        m.error = Some("gh: not signed in".into());
        let theme = Theme::default();
        let area = Rect::new(0, 0, 120, 30);
        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &theme);
        let shown = text(&buf);
        assert!(shown.contains("o/r#2"), "{shown}");
        assert!(!shown.contains("o/r#1"), "the old merged one is hidden");
        assert!(shown.contains("not signed in"));
        assert!(shown.contains("1 older merged/closed hidden"));
        m.show_all = true;
        m.filtering = true;
        m.query = "number 1".into();
        let mut buf = Buffer::empty(area);
        assert!(m.render(area, &mut buf, &theme).is_some(), "a cursor");
        assert!(text(&buf).contains("o/r#1"));
        for (w, h) in [(0, 0), (10, 3), (30, 5), (40, 8)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            m.render(area, &mut buf, &theme);
        }
    }

    const SHOW_SECS: u64 = crate::prs::SHOW_FINISHED_FOR + 1;
}
