use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};

use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::session::DiscoveredSession;
use crate::settings::{HarnessKind, Theme};
use crate::ui::bordered;
use crate::ui::input::TextInput;

/// Single-field modal for opening a markdown file as a tab in the active
/// project's primary pane.
#[derive(Debug, Clone, Default)]
pub struct OpenMarkdownModal {
    pub path_input: TextInput,
    pub error: Option<String>,
}

impl OpenMarkdownModal {
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let popup = centered_rect(60, 20, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" open markdown ")
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        Paragraph::new("file (relative to project dir, or absolute):").render(layout[0], buf);
        let cursor = self
            .path_input
            .render(layout[1], buf, field_style(true, theme));

        let footer = if let Some(err) = &self.error {
            Line::from(vec![Span::styled(
                err.clone(),
                Style::default().fg(theme.error),
            )])
        } else {
            Line::from("Enter: open   Esc: cancel")
        };
        Paragraph::new(footer)
            .style(Style::default().fg(theme.hint))
            .render(layout[3], buf);
        cursor
    }
}

/// Single-field modal for sending local files into the session behind the
/// focused plugin pane (the send-files key).
#[derive(Debug)]
pub struct SendFilesModal {
    pub path_input: TextInput,
    pub error: Option<String>,
    /// Where they go (its `files` are filled in on submit).
    pub send: crate::transfer::Outgoing,
}

impl SendFilesModal {
    pub fn new(send: crate::transfer::Outgoing) -> Self {
        Self {
            path_input: TextInput::default(),
            error: None,
            send,
        }
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let popup = centered_rect(60, 20, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(format!(" send files to {} ", self.send.to))
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        Paragraph::new("files (space-separated; quote paths with spaces):").render(layout[0], buf);
        let cursor = self
            .path_input
            .render(layout[1], buf, field_style(true, theme));

        let footer = if let Some(err) = &self.error {
            Line::from(vec![Span::styled(
                err.clone(),
                Style::default().fg(theme.error),
            )])
        } else {
            Line::from("Enter: send (their paths are typed into the pane)   Esc: cancel")
        };
        Paragraph::new(footer)
            .style(Style::default().fg(theme.hint))
            .render(layout[3], buf);
        cursor
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddField {
    Path,
    Name,
    /// The session-provider selector (only reachable when a plugin is
    /// configured). Not a text field — cycled with ←/→.
    Provider,
}

#[derive(Debug, Clone)]
pub struct AddProjectModal {
    pub path_input: TextInput,
    pub name_input: TextInput,
    pub focus: AddField,
    pub error: Option<String>,
    /// Selectable providers: `"internal"` first, then each configured plugin
    /// name. `provider_idx` indexes it.
    pub providers: Vec<String>,
    pub provider_idx: usize,
    /// A directory that doesn't exist yet and that Enter will create: set by
    /// the first Enter on a missing path ([`AddProjectModal::resolve_dir`]),
    /// cleared by any edit or Esc.
    pub create_dir: Option<PathBuf>,
}

impl Default for AddProjectModal {
    fn default() -> Self {
        Self {
            path_input: TextInput::default(),
            name_input: TextInput::default(),
            focus: AddField::Path,
            error: None,
            providers: vec!["internal".to_string()],
            provider_idx: 0,
            create_dir: None,
        }
    }
}

impl AddProjectModal {
    /// Build the modal offering `plugin_names` as providers alongside the
    /// built-in internal option. With no plugins configured the provider row is
    /// hidden and the modal looks exactly as before.
    pub fn new(plugin_names: Vec<String>) -> Self {
        let mut providers = vec!["internal".to_string()];
        providers.extend(plugin_names);
        Self {
            providers,
            ..Self::default()
        }
    }

    /// Whether the provider selector is shown / reachable (any plugin exists).
    pub fn show_provider(&self) -> bool {
        self.providers.len() > 1
    }

    /// The chosen provider as a plugin name, or `None` for the internal
    /// (built-in) provider.
    pub fn selected_provider(&self) -> Option<String> {
        match self.providers.get(self.provider_idx) {
            Some(p) if p != "internal" => Some(p.clone()),
            _ => None,
        }
    }

    /// Cycle the provider selection by `delta` (±1), wrapping.
    pub fn cycle_provider(&mut self, delta: isize) {
        self.create_dir = None;
        let n = self.providers.len() as isize;
        if n == 0 {
            return;
        }
        self.provider_idx = ((self.provider_idx as isize + delta).rem_euclid(n)) as usize;
    }

    pub fn toggle_focus(&mut self) {
        self.focus = match self.focus {
            AddField::Path => AddField::Name,
            AddField::Name if self.show_provider() => AddField::Provider,
            AddField::Name => AddField::Path,
            AddField::Provider => AddField::Path,
        };
    }

    /// The text field under focus, or `None` when the non-text provider row is
    /// focused (so key/paste handlers skip it). Editing withdraws a pending
    /// create confirmation, so Enter asks again for whatever the path becomes.
    pub fn current_input_mut(&mut self) -> Option<&mut TextInput> {
        self.create_dir = None;
        match self.focus {
            AddField::Path => Some(&mut self.path_input),
            AddField::Name => Some(&mut self.name_input),
            AddField::Provider => None,
        }
    }

    /// A line-editing key for the focused text field; false when the
    /// provider row is focused or it isn't one, for the dialog's own keys.
    /// Only a change to the text withdraws a pending create confirmation.
    pub fn edit(&mut self, key: crossterm::event::KeyEvent) -> bool {
        let input = match self.focus {
            AddField::Path => &mut self.path_input,
            AddField::Name => &mut self.name_input,
            AddField::Provider => return false,
        };
        match input.handle_key(key) {
            crate::ui::input::Edit::Ignored => false,
            crate::ui::input::Edit::Moved => true,
            crate::ui::input::Edit::Changed => {
                self.create_dir = None;
                self.error = None;
                true
            }
        }
    }

    /// Fill the directory field with `dir`, picked in a graphical chooser
    /// (the desktop window's Browse button). A path under `home` is shown
    /// as `~/…`, which Enter expands back. Like typing, it withdraws a
    /// pending create confirmation and clears the last error.
    pub fn choose_dir(&mut self, dir: &Path, home: Option<&Path>) {
        let shown = match home.and_then(|h| dir.strip_prefix(h).ok()) {
            Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
            Some(rest) => format!("~/{}", rest.display()),
            None => dir.display().to_string(),
        };
        self.path_input.set(shown);
        self.create_dir = None;
        self.error = None;
    }

    /// The project directory for `path` (tilde already expanded; a relative
    /// path is taken from `cwd`), on Enter. An existing directory resolves at
    /// once. A missing one is asked about first: the first Enter records it in
    /// `create_dir` and returns `Ok(None)`; Enter again on the same path
    /// creates it (and any missing parents) and resolves it.
    pub fn resolve_dir(&mut self, path: &Path, cwd: &Path) -> anyhow::Result<Option<PathBuf>> {
        if path.as_os_str().is_empty() {
            anyhow::bail!("enter a directory");
        }
        let path = cwd.join(path);
        if !path.exists() {
            if self.create_dir.as_deref() != Some(path.as_path()) {
                self.error = None;
                self.create_dir = Some(path);
                return Ok(None);
            }
            std::fs::create_dir_all(&path)
                .with_context(|| format!("creating {}", path.display()))?;
        }
        self.create_dir = None;
        let abs = path
            .canonicalize()
            .with_context(|| format!("resolving {}", path.display()))?;
        if !abs.is_dir() {
            anyhow::bail!("{} is not a directory", abs.display());
        }
        Ok(Some(abs))
    }

    /// Esc: back out of a pending create confirmation. Returns false when
    /// there was none (so Esc closes the dialog).
    pub fn cancel_create(&mut self) -> bool {
        self.create_dir.take().is_some()
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let popup = centered_rect(60, 30, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" add project ")
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);

        // path label + input, name label + input, optional provider row, a
        // flexible spacer, then the footer.
        let mut constraints = vec![
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ];
        if self.show_provider() {
            constraints.push(Constraint::Length(1));
        }
        constraints.push(Constraint::Min(0));
        constraints.push(Constraint::Length(1));
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(inner);

        let (path_row, name_row) = (layout[1], layout[3]);
        Paragraph::new("path:").render(layout[0], buf);
        let path_cursor = self.path_input.render(
            path_row,
            buf,
            field_style(self.focus == AddField::Path, theme),
        );

        Paragraph::new("name (optional, defaults to dir basename):").render(layout[2], buf);
        let name_cursor = self.name_input.render(
            name_row,
            buf,
            field_style(self.focus == AddField::Name, theme),
        );

        // Provider selector (only when a plugin is configured).
        let provider_row = self.show_provider().then(|| layout[4]);
        if let Some(row) = provider_row {
            let names: Vec<String> = self
                .providers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    if i == self.provider_idx {
                        format!("[{p}]")
                    } else {
                        format!(" {p} ")
                    }
                })
                .collect();
            let style = if self.focus == AddField::Provider {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.accent)
            };
            Paragraph::new(format!("provider (←/→): {}", names.join(" ")))
                .style(style)
                .render(row, buf);
        }

        let footer = if let Some(err) = &self.error {
            Line::from(vec![Span::styled(
                err.clone(),
                Style::default().fg(theme.error),
            )])
        } else if let Some(dir) = &self.create_dir {
            Line::from(vec![Span::styled(
                format!(
                    "{} doesn't exist   Enter: create it   Esc: back",
                    dir.display()
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            )])
        } else if self.focus == AddField::Provider {
            Line::from("←/→: choose provider   Tab: switch field   Enter: add   Esc: cancel")
        } else {
            Line::from("Tab: switch field   Enter: add   Esc: cancel")
        };
        let footer_idx = layout.len() - 1;
        Paragraph::new(footer)
            .style(Style::default().fg(theme.hint))
            .render(layout[footer_idx], buf);

        match self.focus {
            AddField::Path => path_cursor,
            AddField::Name => name_cursor,
            // Non-text field: park the cursor at the start of the provider row.
            AddField::Provider => {
                let row = provider_row.unwrap_or(name_row);
                Position::new(row.x, row.y)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConfirmDeleteModal {
    pub project_name: String,
}

impl ConfirmDeleteModal {
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let popup = centered_rect(50, 20, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" confirm delete ")
            .border_style(Style::default().fg(theme.error));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        Paragraph::new(format!("delete project '{}'?", self.project_name)).render(layout[0], buf);
        Paragraph::new("y: confirm   n / Esc: cancel")
            .style(Style::default().fg(theme.hint))
            .render(layout[2], buf);
    }
}

#[derive(Debug, Clone)]
pub struct ConfirmUnloadModal {
    pub project_name: String,
}

impl ConfirmUnloadModal {
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let popup = centered_rect(50, 20, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" confirm unload ")
            .border_style(Style::default().fg(theme.error));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        Paragraph::new(format!(
            "unload '{}'? (kills its claude + shell)",
            self.project_name
        ))
        .render(layout[0], buf);
        Paragraph::new("y: confirm   n / Esc: cancel")
            .style(Style::default().fg(theme.hint))
            .render(layout[2], buf);
    }
}

/// Confirmation shown before the app quits (when `confirm_quit` is enabled).
#[derive(Debug, Clone)]
pub struct ConfirmQuitModal;

impl ConfirmQuitModal {
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let popup = centered_rect(50, 20, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(" quit wrk ")
            .border_style(Style::default().fg(theme.error));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        Paragraph::new("quit wrk?").render(layout[0], buf);
        Paragraph::new("y: quit   n / Esc: cancel")
            .style(Style::default().fg(theme.hint))
            .render(layout[2], buf);
    }
}

/// Modal for picking which agent session to attach to a new tab.
///
/// Index 0 is always the synthetic "New session" entry. Indices ≥ 1 are
/// discovered on-disk sessions (newest first). The caller checks `confirmed`
/// then reads `harness`, `selected_session_id()` (None = new) and `tab_name`.
///
/// When more than one harness is enabled, ←/→ cycle `harness`. Only Claude has
/// on-disk session discovery today, so selecting another harness collapses the
/// list to just "New session".
#[derive(Debug, Clone)]
pub struct ClaudeTabPickerModal {
    /// None = "New session"; Some = a discovered session.
    pub sessions: Vec<Option<DiscoveredSession>>,
    pub selected_idx: usize,
    pub tab_name: TextInput,
    pub name_focused: bool,
    pub confirmed: bool,
    /// The harness the new tab will run.
    pub harness: HarnessKind,
    /// Enabled harnesses to cycle through (display order); always non-empty.
    pub harnesses: Vec<HarnessKind>,
    /// Discovered Claude sessions, kept so the list can be restored when the
    /// harness cycles back to Claude.
    discovered: Vec<DiscoveredSession>,
    /// When `Some(name)`, this project is backed by the plugin `name`: the
    /// session list comes from the plugin (not `~/.claude`), the harness
    /// selector is hidden (the plugin decides what runs), and the title names
    /// the plugin.
    plugin_label: Option<String>,
    /// A status line under the list — e.g. while a plugin's sessions load, or
    /// why they couldn't be listed.
    notice: Option<String>,
}

impl ClaudeTabPickerModal {
    pub fn new(
        discovered: &[DiscoveredSession],
        harnesses: Vec<HarnessKind>,
        default_harness: HarnessKind,
    ) -> Self {
        let harnesses = if harnesses.is_empty() {
            vec![HarnessKind::Claude]
        } else {
            harnesses
        };
        let harness = if harnesses.contains(&default_harness) {
            default_harness
        } else {
            harnesses[0]
        };
        let mut m = Self {
            sessions: Vec::new(),
            selected_idx: 0,
            tab_name: TextInput::default(),
            name_focused: false,
            confirmed: false,
            harness,
            harnesses,
            discovered: discovered.to_vec(),
            plugin_label: None,
            notice: None,
        };
        m.rebuild_sessions();
        m
    }

    /// Like [`Self::new`] but for a project backed by plugin `label`: it opens
    /// at once offering just "New session" while the plugin's sessions load
    /// (see [`Self::set_sessions`]), with the harness selector hidden.
    pub fn new_for_plugin(label: String) -> Self {
        let mut m = Self::new(&[], vec![HarnessKind::Claude], HarnessKind::Claude);
        m.notice = Some(format!("loading sessions from {label}…"));
        m.plugin_label = Some(label);
        m
    }

    /// The plugin this picker lists sessions for, if any.
    pub fn plugin_label(&self) -> Option<&str> {
        self.plugin_label.as_deref()
    }

    /// Replace the listed sessions (a plugin's, once loaded), keeping "New
    /// session" first and clearing the notice.
    pub fn set_sessions(&mut self, sessions: &[DiscoveredSession]) {
        let selected = self.selected_idx;
        self.discovered = sessions.to_vec();
        self.rebuild_sessions();
        self.selected_idx = selected.min(self.sessions.len().saturating_sub(1));
        self.notice = None;
    }

    /// The status line under the list, if any (see [`Self::set_notice`]).
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn set_notice(&mut self, notice: Option<String>) {
        self.notice = notice;
    }

    /// Whether the harness selector row/cycle is shown (more than one enabled,
    /// and not a plugin project — the plugin owns what runs).
    pub fn show_harness(&self) -> bool {
        self.harnesses.len() > 1 && self.plugin_label.is_none()
    }

    /// Cycle the selected harness by `delta` (±1), wrapping, and rebuild the
    /// session list for it. No-op when only one harness is enabled.
    pub fn cycle_harness(&mut self, delta: isize) {
        if self.harnesses.len() < 2 {
            return;
        }
        let cur = self
            .harnesses
            .iter()
            .position(|&h| h == self.harness)
            .unwrap_or(0) as isize;
        let n = self.harnesses.len() as isize;
        let next = ((cur + delta).rem_euclid(n)) as usize;
        self.harness = self.harnesses[next];
        self.rebuild_sessions();
    }

    /// Rebuild the session list for the current harness. A plugin project always
    /// offers its listed sessions (the harness is irrelevant). Otherwise Claude
    /// offers its discovered on-disk sessions and other harnesses offer only
    /// "New session". The leading `None` is always "New session".
    fn rebuild_sessions(&mut self) {
        let mut sessions: Vec<Option<DiscoveredSession>> = vec![None];
        if self.plugin_label.is_some() || self.harness == HarnessKind::Claude {
            for s in &self.discovered {
                sessions.push(Some(s.clone()));
            }
        }
        self.sessions = sessions;
        self.selected_idx = 0;
    }

    /// Session ID of the selected entry, or `None` for "New session".
    pub fn selected_session_id(&self) -> Option<&str> {
        self.sessions
            .get(self.selected_idx)
            .and_then(|o| o.as_ref())
            .map(|s| s.session_id.as_str())
    }

    /// Suggested tab name: the session's stored name if one exists, otherwise
    /// the first 8 chars of the session ID, or "new" for a new session.
    pub fn suggested_name(&self) -> String {
        match self
            .sessions
            .get(self.selected_idx)
            .and_then(|o| o.as_ref())
        {
            Some(s) => s
                .name
                .clone()
                .unwrap_or_else(|| s.session_id[..s.session_id.len().min(8)].to_string()),
            None => "new".to_string(),
        }
    }

    pub fn select_next(&mut self) {
        if self.selected_idx + 1 < self.sessions.len() {
            self.selected_idx += 1;
        }
    }

    pub fn select_prev(&mut self) {
        self.selected_idx = self.selected_idx.saturating_sub(1);
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let popup = centered_rect(60, 70, area);
        Clear.render(popup, buf);
        let title = if let Some(label) = &self.plugin_label {
            format!(" add {label} session ")
        } else if self.show_harness() {
            " add agent session ".to_string()
        } else {
            " add claude session ".to_string()
        };
        let block = bordered(theme)
            .title(title)
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);

        // Optional harness selector row (only when >1 harness is enabled), then
        // name label + field, blank, session list, footer.
        let harness_rows: u16 = if self.show_harness() { 1 } else { 0 };
        let list_height = inner.height.saturating_sub(5 + harness_rows).max(1);
        let mut constraints = Vec::new();
        if self.show_harness() {
            constraints.push(Constraint::Length(1)); // harness selector
        }
        constraints.extend([
            Constraint::Length(1), // label
            Constraint::Length(1), // name input
            Constraint::Length(1), // blank
            Constraint::Length(list_height),
            Constraint::Min(0),
            Constraint::Length(1), // footer
        ]);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(inner);
        // Index into `rows` shifts by one when the harness row is present.
        let base = harness_rows as usize;
        let layout = &rows[base..];

        if self.show_harness() {
            let names: Vec<String> = self
                .harnesses
                .iter()
                .map(|h| {
                    if *h == self.harness {
                        format!("[{}]", h.id())
                    } else {
                        format!(" {} ", h.id())
                    }
                })
                .collect();
            Paragraph::new(format!("harness (←/→): {}", names.join(" ")))
                .style(Style::default().fg(theme.accent))
                .render(rows[0], buf);
        }

        let name_hint = if self.name_focused {
            "tab name:"
        } else {
            "tab name (Tab to edit):"
        };
        Paragraph::new(name_hint).render(layout[0], buf);
        let name_cursor =
            self.tab_name
                .render(layout[1], buf, field_style(self.name_focused, theme));
        if !self.name_focused && self.tab_name.is_empty() {
            // Show the suggested name greyed out while the field is empty and
            // unfocused.
            Paragraph::new(self.suggested_name())
                .style(Style::default().fg(theme.hint))
                .render(layout[1], buf);
        }

        // Session list
        let list_area = layout[3];
        let visible = list_area.height as usize;
        let start = self.selected_idx.saturating_sub(visible.saturating_sub(1));
        for (i, sess) in self.sessions.iter().enumerate().skip(start).take(visible) {
            let y = list_area.y + (i - start) as u16;
            if y >= list_area.y + list_area.height {
                break;
            }
            let row = Rect {
                y,
                height: 1,
                ..list_area
            };
            let label = match sess {
                None => "  [ New session ]".to_string(),
                Some(s) => match &s.name {
                    Some(name) => format!(
                        "  {name}  ({}…)",
                        &s.session_id[..8.min(s.session_id.len())]
                    ),
                    None => format!("  {}", s.session_id),
                },
            };
            let style = if i == self.selected_idx {
                Style::default()
                    .fg(theme.accent_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            Paragraph::new(label).style(style).render(row, buf);
        }
        if let Some(notice) = &self.notice {
            let shown = self.sessions.len().saturating_sub(start).min(visible) as u16;
            if shown < list_area.height {
                let row = Rect {
                    y: list_area.y + shown,
                    height: 1,
                    ..list_area
                };
                Paragraph::new(format!("  {notice}"))
                    .style(Style::default().fg(theme.hint))
                    .render(row, buf);
            }
        }

        let footer = if self.name_focused {
            "Enter/Esc: back to list"
        } else if self.show_harness() {
            "↑/↓: select   ←/→: harness   Tab: name   Enter: confirm   Esc: cancel"
        } else {
            "↑/↓: select   Tab: name   Enter: confirm   Esc: cancel"
        };
        Paragraph::new(footer)
            .style(Style::default().fg(theme.hint))
            .render(layout[5], buf);

        if self.name_focused {
            name_cursor
        } else {
            Position {
                x: list_area.x,
                y: list_area.y,
            }
        }
    }
}

/// Modal for picking a URL from a pane's scrollback. The constructor receives
/// the candidate list newest-first; the modal owns the substring filter and
/// selection state, and the caller reads `confirmed_url` after Enter.
#[derive(Debug, Clone)]
pub struct UrlPickerModal {
    /// Shown on the border (the same filtered list also picks widgets).
    pub title: &'static str,
    pub all: Vec<String>,
    pub query: TextInput,
    pub filtered: Vec<usize>,
    pub selected: usize,
    pub confirmed_url: Option<String>,
}

impl UrlPickerModal {
    pub fn new(urls: Vec<String>) -> Self {
        Self::titled(urls, " open url ")
    }

    /// A picker over `items` with a custom border title.
    pub fn titled(items: Vec<String>, title: &'static str) -> Self {
        let filtered = (0..items.len()).collect();
        Self {
            title,
            all: items,
            query: TextInput::default(),
            filtered,
            selected: 0,
            confirmed_url: None,
        }
    }

    pub fn select_next(&mut self) {
        if self.selected + 1 < self.filtered.len() {
            self.selected += 1;
        }
    }

    pub fn select_prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// A line-editing key in the query; false when it isn't one.
    pub fn edit(&mut self, key: crossterm::event::KeyEvent) -> bool {
        let edit = self.query.handle_key(key);
        if edit == crate::ui::input::Edit::Changed {
            self.refilter();
        }
        edit.handled()
    }

    /// Paste into the query at the cursor.
    pub fn paste(&mut self, text: &str) {
        self.query.insert_str(text);
        self.refilter();
    }

    /// Case-insensitive substring match. Keeps the newest-first ordering.
    fn refilter(&mut self) {
        let needle = self.query.to_lowercase();
        self.filtered = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, u)| needle.is_empty() || u.to_lowercase().contains(&needle))
            .map(|(i, _)| i)
            .collect();
        self.selected = 0;
    }

    /// Stash the currently highlighted URL into `confirmed_url`; the caller
    /// reads it after the modal is popped.
    pub fn confirm(&mut self) {
        if let Some(&idx) = self.filtered.get(self.selected) {
            self.confirmed_url = self.all.get(idx).cloned();
        }
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let popup = centered_rect(70, 60, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(self.title)
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);

        let list_height = inner.height.saturating_sub(4).max(1);
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // label
                Constraint::Length(1), // query input
                Constraint::Length(1), // blank
                Constraint::Length(list_height),
                Constraint::Min(0),
                Constraint::Length(1), // footer
            ])
            .split(inner);

        Paragraph::new("filter:").render(layout[0], buf);
        let cursor = self.query.render(layout[1], buf, field_style(true, theme));

        let list_area = layout[3];
        let visible = list_area.height as usize;
        let start = self.selected.saturating_sub(visible.saturating_sub(1));
        for (offset, idx) in self.filtered.iter().enumerate().skip(start).take(visible) {
            let y = list_area.y + (offset - start) as u16;
            if y >= list_area.y + list_area.height {
                break;
            }
            let row = Rect {
                y,
                height: 1,
                ..list_area
            };
            // Truncate long URLs so they fit on one row.
            let url = self.all.get(*idx).map(String::as_str).unwrap_or("");
            let max = row.width.saturating_sub(2) as usize;
            let display: String = if url.chars().count() > max {
                let mut s: String = url.chars().take(max.saturating_sub(1)).collect();
                s.push('…');
                format!("  {s}")
            } else {
                format!("  {url}")
            };
            let style = if offset == self.selected {
                Style::default()
                    .fg(theme.accent_fg)
                    .bg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            Paragraph::new(display).style(style).render(row, buf);
        }

        if self.filtered.is_empty() && !self.all.is_empty() {
            let msg = Paragraph::new("(no matches)").style(Style::default().fg(theme.hint));
            msg.render(list_area, buf);
        }

        Paragraph::new("type to filter   ↑/↓: select   Enter: open   Esc: cancel")
            .style(Style::default().fg(theme.hint))
            .render(layout[5], buf);
        cursor
    }
}

pub(crate) fn field_style(focused: bool, theme: &Theme) -> Style {
    if focused {
        // A subtle "this field is being edited" treatment: light text on a
        // darker bg so it pops against the modal interior. Defaults match the
        // pre-theme behavior (Color::White on Color::DarkGray); themes can
        // dial both via `info` and `border_unfocused`.
        Style::default()
            .bg(theme.border_unfocused)
            .fg(ratatui::style::Color::White)
    } else {
        Style::default().fg(theme.info)
    }
}

pub(crate) fn centered_rect(width_pct: u16, height_pct: u16, area: Rect) -> Rect {
    let v = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - height_pct) / 2),
            Constraint::Percentage(height_pct),
            Constraint::Percentage((100 - height_pct) / 2),
        ])
        .split(area);
    let h = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - width_pct) / 2),
            Constraint::Percentage(width_pct),
            Constraint::Percentage((100 - width_pct) / 2),
        ])
        .split(v[1]);
    h[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_directory_fills_the_path_field() {
        let home = Path::new("/home/me");
        let mut m = AddProjectModal {
            create_dir: Some(PathBuf::from("/tmp/missing")),
            error: Some("old".into()),
            ..AddProjectModal::default()
        };
        m.choose_dir(Path::new("/home/me/src/wrk"), Some(home));
        assert_eq!(&*m.path_input, "~/src/wrk");
        // The cursor lands at the end, ready to type on.
        assert_eq!(m.path_input.cursor(), "~/src/wrk".len());
        assert_eq!(m.create_dir, None);
        assert_eq!(m.error, None);
        m.choose_dir(home, Some(home));
        assert_eq!(&*m.path_input, "~");
        // Outside home (or with none known) the path is shown whole; a
        // sibling that merely shares the prefix isn't under home.
        m.choose_dir(Path::new("/home/meow/x"), Some(home));
        assert_eq!(&*m.path_input, "/home/meow/x");
        m.choose_dir(Path::new("/srv/x"), None);
        assert_eq!(&*m.path_input, "/srv/x");
    }

    #[test]
    fn an_existing_directory_resolves_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut m = AddProjectModal::default();
        let abs = m.resolve_dir(tmp.path(), Path::new("/")).unwrap();
        assert_eq!(abs, Some(tmp.path().canonicalize().unwrap()));
        assert_eq!(m.create_dir, None);
    }

    #[test]
    fn a_missing_directory_is_created_only_after_a_second_enter() {
        let tmp = tempfile::tempdir().unwrap();
        let mut m = AddProjectModal::default();
        // Relative paths are taken from the working directory.
        let rel = Path::new("new/nested");
        let want = tmp.path().join(rel);
        assert_eq!(m.resolve_dir(rel, tmp.path()).unwrap(), None);
        assert_eq!(m.create_dir.as_deref(), Some(want.as_path()));
        assert!(!want.exists(), "asking must not create anything");

        // Confirmed: created, with its parents.
        let abs = m.resolve_dir(rel, tmp.path()).unwrap();
        assert_eq!(abs, Some(want.canonicalize().unwrap()));
        assert!(want.is_dir());
        assert_eq!(m.create_dir, None);
    }

    #[test]
    fn editing_or_esc_withdraws_the_confirmation() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("missing");
        let mut m = AddProjectModal::default();
        assert_eq!(m.resolve_dir(&missing, tmp.path()).unwrap(), None);
        m.current_input_mut().unwrap().insert('x');
        assert_eq!(m.create_dir, None);
        // Moving the cursor doesn't; typing does.
        assert_eq!(m.resolve_dir(&missing, tmp.path()).unwrap(), None);
        let key =
            |code| crossterm::event::KeyEvent::new(code, crossterm::event::KeyModifiers::NONE);
        assert!(m.edit(key(crossterm::event::KeyCode::Left)));
        assert!(m.create_dir.is_some());
        assert!(!m.edit(key(crossterm::event::KeyCode::Enter)));
        assert!(m.create_dir.is_some());
        assert!(m.edit(key(crossterm::event::KeyCode::Char('y'))));
        assert_eq!(m.create_dir, None);
        // So the next Enter asks again rather than creating.
        assert_eq!(m.resolve_dir(&missing, tmp.path()).unwrap(), None);
        assert!(m.cancel_create());
        assert!(!m.cancel_create(), "a second Esc closes the dialog");
        assert_eq!(m.resolve_dir(&missing, tmp.path()).unwrap(), None);
        assert!(!missing.exists());

        // Confirming a different path than the one asked about asks again.
        let other = tmp.path().join("other");
        assert_eq!(m.resolve_dir(&other, tmp.path()).unwrap(), None);
        assert!(!other.exists() && !missing.exists());
    }

    #[test]
    fn a_file_is_not_a_project_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "").unwrap();
        let mut m = AddProjectModal::default();
        let err = m.resolve_dir(&file, tmp.path()).unwrap_err();
        assert!(err.to_string().contains("is not a directory"));
    }
}
