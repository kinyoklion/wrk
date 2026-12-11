//! The `Alt+k` list of plugin daemons: which are running, as which process,
//! and the keys to restart or stop one.

use std::time::Instant;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use super::modal::centered_rect;
use super::{bordered, cell_width, truncate_to_width};
use crate::plugin::{Control, DaemonState, DaemonStatus};
use crate::settings::Theme;
use crate::transfer::tilde;

/// One configured plugin.
#[derive(Debug, Clone)]
pub struct PluginRow {
    /// Its `[plugin.<name>]`.
    pub name: String,
    /// What the last probe found (`None` before the first answer).
    pub status: Option<DaemonStatus>,
    /// A restart or stop in progress.
    pub busy: Option<Control>,
}

/// How a row's state reads at a glance, for color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Running,
    Busy,
    Failed,
    Stopped,
}

impl PluginRow {
    /// Its state in a few words: "running · pid 4242 · started by wrk".
    pub fn state(&self) -> (String, Tone) {
        match (self.busy, &self.status) {
            (Some(Control::Restart), _) => ("restarting…".into(), Tone::Busy),
            (Some(Control::Stop), _) => ("stopping…".into(), Tone::Busy),
            (None, None) => ("checking…".into(), Tone::Busy),
            (None, Some(status)) => match status.state {
                DaemonState::Running { pid, launched_here } => {
                    let mut words = vec!["running".to_string()];
                    if let Some(pid) = pid {
                        words.push(format!("pid {pid}"));
                    }
                    words.push(
                        if launched_here {
                            "started by wrk"
                        } else {
                            "started elsewhere"
                        }
                        .into(),
                    );
                    (words.join(" · "), Tone::Running)
                }
                DaemonState::Starting => ("starting…".into(), Tone::Busy),
                DaemonState::Stopped if status.failure.is_some() => {
                    ("failed to start".into(), Tone::Failed)
                }
                DaemonState::Stopped => ("not running".into(), Tone::Stopped),
            },
        }
    }

    /// The line under it: why it failed, else where its log is.
    pub fn detail(&self) -> String {
        let Some(status) = &self.status else {
            return String::new();
        };
        if let Some(failure) = &status.failure {
            return failure.lines().next().unwrap_or_default().to_string();
        }
        let mut detail = format!("log {}", tilde(&status.log));
        if !status.can_start {
            detail.push_str(" · no `command`: wrk can't start it");
        }
        detail
    }
}

#[derive(Debug, Clone, Default)]
pub struct PluginListModal {
    /// Every configured plugin, by name.
    pub rows: Vec<PluginRow>,
    pub selected: usize,
    /// When the rows were last probed (they're probed again every
    /// [`crate::plugin_list::PROBE_EVERY`] while the list is open).
    pub probed_at: Option<Instant>,
}

impl PluginListModal {
    pub fn new(names: Vec<String>) -> Self {
        Self {
            rows: names
                .into_iter()
                .map(|name| PluginRow {
                    name,
                    status: None,
                    busy: None,
                })
                .collect(),
            selected: 0,
            probed_at: None,
        }
    }

    pub fn selected_row(&self) -> Option<&PluginRow> {
        self.rows.get(self.selected)
    }

    pub fn row_mut(&mut self, name: &str) -> Option<&mut PluginRow> {
        self.rows.iter_mut().find(|r| r.name == name)
    }

    pub fn select_next(&mut self) {
        if self.selected + 1 < self.rows.len() {
            self.selected += 1;
        }
    }

    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let popup = centered_rect(80, 60, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" plugins ")
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);
        if inner.height < 3 || inner.width < 20 {
            return;
        }
        let width = inner.width as usize;
        let line_at = |y: u16| Rect {
            y,
            height: 1,
            ..inner
        };
        let hint = Style::default().fg(theme.hint);
        let footer_y = inner.bottom() - 1;
        if self.rows.is_empty() {
            Paragraph::new(truncate_to_width(
                "No plugins configured: add a [plugin.<name>] table to settings.toml.",
                width,
            ))
            .style(hint)
            .render(line_at(inner.y), buf);
        }
        // Two lines a plugin: its name and state, then the detail.
        let per_page = (footer_y.saturating_sub(inner.y) / 2).max(1) as usize;
        let start = self.selected.saturating_sub(per_page - 1);
        for (i, row) in self.rows.iter().enumerate().skip(start).take(per_page) {
            let y = inner.y + 2 * (i - start) as u16;
            let selected = i == self.selected;
            let (state, tone) = row.state();
            let color = tone_color(tone, theme);
            let name = truncate_to_width(&row.name, width / 2);
            let room = width.saturating_sub(cell_width(&name) + 4);
            let state = truncate_to_width(&state, room);
            let mut name_style = Style::default().add_modifier(Modifier::BOLD);
            let mut state_style = Style::default().fg(color);
            let mut line_style = Style::default();
            if selected {
                line_style = Style::default().fg(theme.accent_fg).bg(theme.accent);
                name_style = name_style.fg(theme.accent_fg);
                state_style = Style::default().fg(theme.accent_fg);
            }
            Paragraph::new(Line::from(vec![
                Span::styled("● ", state_style),
                Span::styled(name, name_style),
                Span::raw("  "),
                Span::styled(state, state_style),
            ]))
            .style(line_style)
            .render(line_at(y), buf);
            if y + 1 < footer_y {
                Paragraph::new(truncate_to_width(&format!("  {}", row.detail()), width))
                    .style(hint)
                    .render(line_at(y + 1), buf);
            }
        }
        Paragraph::new(truncate_to_width(
            "Enter/r: restart   s: stop   l: open log   y: copy log path   Esc: close",
            width,
        ))
        .style(hint)
        .render(line_at(footer_y), buf);
    }
}

fn tone_color(tone: Tone, theme: &Theme) -> Color {
    match tone {
        Tone::Running => theme.status_waiting,
        Tone::Busy => theme.status_busy,
        Tone::Failed => theme.error,
        Tone::Stopped => theme.hint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn row(state: DaemonState, failure: Option<&str>) -> PluginRow {
        PluginRow {
            name: "boxes".into(),
            status: Some(DaemonStatus {
                state,
                socket: PathBuf::from("/run/boxes.sock"),
                log: PathBuf::from("/run/boxes.log"),
                can_start: true,
                failure: failure.map(Into::into),
            }),
            busy: None,
        }
    }

    #[test]
    fn the_list_draws_each_plugin_and_its_state() {
        let mut modal = PluginListModal::new(vec!["boxes".into(), "vms".into()]);
        modal.rows[0] = row(
            DaemonState::Running {
                pid: Some(7),
                launched_here: false,
            },
            None,
        );
        let area = Rect::new(0, 0, 100, 20);
        let mut buf = Buffer::empty(area);
        modal.render(
            area,
            &mut buf,
            &crate::settings::ThemeConfig::default().resolve(),
        );
        let text: String = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    + "\n"
            })
            .collect();
        assert!(
            text.contains("boxes  running · pid 7 · started elsewhere"),
            "{text}"
        );
        assert!(text.contains("vms  checking…"), "{text}");
        assert!(text.contains("log /run/boxes.log"), "{text}");
    }

    #[test]
    fn rows_say_what_runs_and_what_went_wrong() {
        let running = row(
            DaemonState::Running {
                pid: Some(42),
                launched_here: true,
            },
            None,
        );
        assert_eq!(
            running.state(),
            ("running · pid 42 · started by wrk".into(), Tone::Running)
        );
        assert_eq!(running.detail(), "log /run/boxes.log");
        let failed = row(DaemonState::Stopped, Some("exited (status 1)\nmore"));
        assert_eq!(failed.state().1, Tone::Failed);
        assert_eq!(failed.detail(), "exited (status 1)");
        let mut restarting = row(DaemonState::Stopped, None);
        restarting.busy = Some(Control::Restart);
        assert_eq!(restarting.state(), ("restarting…".into(), Tone::Busy));
    }
}
