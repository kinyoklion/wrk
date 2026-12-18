//! The projects sidebar: a tree of projects, each with its sessions nested
//! (indented) beneath it, plus a fuzzy filter over project and session names.
//! Projects come in groups: the local ones from `projects.toml`, then one
//! group per session plugin that lists its own (`src/remote.rs`), each under
//! a heading row. The local group's heading only shows once a plugin group
//! exists, so a plugin-free sidebar looks as it always has.
//!
//! ```text
//! local
//! wrk *
//!   ● main
//!   · handle issues
//!   ▤ README.md
//! notes
//!     ideas            (not loaded: no indicator, dimmed)
//! boxes
//! dev-box
//!   ● web-main
//! ```
//!
//! Rows are rebuilt from the groups and the live sessions every frame
//! ([`ProjectSidebar::rebuild`]); the selection is tracked by [`RowKey`] so it
//! stays on the same project/session while rows come and go around it.

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, List, ListItem, ListState, Paragraph, StatefulWidget, Widget,
};

use super::input::TextInput;
use super::{bordered, cell_width, truncate_to_width};
use crate::store::Project;

/// One section of the sidebar: the local projects, or one plugin's.
pub struct SidebarGroup<'a> {
    /// `""` for the local group, else the plugin's name.
    pub id: String,
    /// The heading row's text; `None` draws no heading.
    pub label: Option<String>,
    /// Shown dimmed after the heading ("loading…", why a listing failed).
    pub note: Option<String>,
    pub projects: Vec<&'a Project>,
}

impl SidebarGroup<'_> {
    /// The id of the local group.
    pub const LOCAL: &'static str = "";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectStatus {
    /// No live session for this project.
    None,
    /// Claude pane is producing output (recent bytes seen) or has just
    /// received a UserPromptSubmit event.
    Busy,
    /// Claude has finished its response and is waiting for input
    /// (Stop hook), or has been quiet long enough for the heuristic.
    Waiting,
    /// Claude has signalled a Notification (e.g. permission prompt).
    Attention,
}

/// What a session row shows in its indicator column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// An agent tab, with its activity status.
    Agent(ProjectStatus),
    /// A markdown viewer tab.
    Markdown,
}

/// One of a project's sessions (primary-pane tabs), as the sidebar lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionInfo {
    pub name: String,
    pub kind: SessionKind,
    /// The tab currently on screen (the active project's shown tab).
    pub active: bool,
    /// The pull requests its session opened, if any.
    pub pr: Option<crate::prs::PrMarker>,
    /// Its open inbox items, if any.
    pub inbox: Option<crate::inbox::app::InboxMarker>,
    /// Shown dimmed after the name: a listing plugin's note for the session.
    pub note: Option<String>,
    /// A document listed under the agent session that opened it (the row
    /// above it, or the one above that's), indented one step further.
    pub nested: bool,
}

/// What the sidebar lists under one project.
#[derive(Debug, Clone, Default)]
pub struct ProjectView {
    /// The project has a live session in memory.
    pub loaded: bool,
    /// Its tabs in order: the live tabs when loaded, else the persisted session
    /// list (which becomes the tab list, in the same order, on open). A session
    /// row's index here is therefore the tab it opens.
    pub sessions: Vec<SessionInfo>,
}

/// Identity of a sidebar row that survives rebuilds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKey {
    /// A group's heading row, by group id.
    Group(String),
    /// A project header row, by project key (`Project.name`).
    Project(String),
    /// A session row: project key + tab index.
    Session(String, usize),
}

#[derive(Debug, Clone)]
pub struct SidebarRow {
    /// The id of the row's group ([`SidebarGroup::id`]).
    pub group: String,
    /// The row's project key (`Project.name`); empty on a group heading.
    pub project_name: String,
    /// What a heading or project row shows: the group's heading or the
    /// project's display name.
    pub label: String,
    /// Shown dimmed after the label: a group's note, a listed project's state.
    pub note: Option<String>,
    /// A listed project's note from its plugin, dimmed after `note` and cut
    /// short first.
    pub listed_note: Option<String>,
    /// A group heading rather than a project or session.
    pub heading: bool,
    /// The project has a live session in memory.
    pub loaded: bool,
    /// `Some((tab index, session))` for a session row; `None` for the header.
    pub session: Option<(usize, SessionInfo)>,
    /// Whether the row itself matched the filter (always true unfiltered). A
    /// header listed only because some of its sessions matched is `false`.
    pub matched: bool,
}

impl SidebarRow {
    pub fn key(&self) -> RowKey {
        if self.heading {
            return RowKey::Group(self.group.clone());
        }
        match &self.session {
            None => RowKey::Project(self.project_name.clone()),
            Some((tab, _)) => RowKey::Session(self.project_name.clone(), *tab),
        }
    }
}

/// Indent for session rows, so they read as grouped under their project.
const INDENT: &str = "  ";

pub struct ProjectSidebar {
    pub state: ListState,
    /// The filter query while filtering (`/`); `None` otherwise.
    pub filter: Option<TextInput>,
    /// The filter query stays applied but no longer takes keys (the GUI parks
    /// it when you click off the field); `/` resumes editing it. The TUI never
    /// parks it.
    pub filter_parked: bool,
    pub focused: bool,
    /// The rows as last built, in display order.
    pub rows: Vec<SidebarRow>,
    /// Name of the currently active project (rendered with a marker).
    pub active: Option<String>,
    /// The query `rows` were last built with. A changed, non-empty query moves
    /// the selection to the best match instead of keeping it in place.
    built_query: String,
    /// Set by the mouse wheel ([`ProjectSidebar::scroll_by`]): the selected
    /// row the view was scrolled away from. While the selection is still that
    /// row the scrolled view holds, even with the selection off-screen; any
    /// selection change drops it, so the list follows the selection again.
    scrolled_from: Option<usize>,
}

impl Default for ProjectSidebar {
    fn default() -> Self {
        Self {
            state: ListState::default(),
            filter: None,
            filter_parked: false,
            focused: true,
            rows: Vec::new(),
            active: None,
            built_query: String::new(),
            scrolled_from: None,
        }
    }
}

impl ProjectSidebar {
    /// Whether typed keys go to the filter query.
    pub fn filter_editing(&self) -> bool {
        self.filter.is_some() && !self.filter_parked
    }

    /// Start editing the filter, or resume editing a parked query.
    pub fn start_filter(&mut self) {
        let filter = self.filter.get_or_insert_with(TextInput::default);
        filter.all_selected = false;
        self.filter_parked = false;
    }

    /// Stop filtering: the query goes and every row shows again.
    pub fn stop_filter(&mut self) {
        self.filter = None;
        self.filter_parked = false;
    }

    /// Stop typing into the filter: a query stays applied (parked) and an
    /// empty one goes.
    pub fn leave_filter(&mut self) {
        match self.filter.as_deref() {
            Some("") => self.stop_filter(),
            Some(_) => {
                self.filter_parked = true;
                if let Some(q) = self.filter.as_mut() {
                    q.all_selected = false;
                }
            }
            None => {}
        }
    }

    /// Insert `text` into the query being edited, replacing it when it is
    /// all selected.
    pub fn filter_insert(&mut self, text: &str) {
        if let Some(q) = self.filter.as_mut() {
            q.insert_str(text);
        }
    }

    /// Rebuild the rows from `groups`, asking `view_for` what each project
    /// lists. Keeps the selection on the same row (by [`RowKey`]) where it
    /// still exists — falling back to its project's header, then the nearest
    /// index — except when the filter query just changed, which selects the
    /// first row that actually matched.
    pub fn rebuild<F>(&mut self, groups: &[SidebarGroup<'_>], view_for: F)
    where
        F: Fn(&Project) -> ProjectView,
    {
        let old_key = self.selected_row().map(SidebarRow::key);
        let old_idx = self.state.selected();
        let query = self.filter.as_deref().unwrap_or_default().to_string();
        let query_changed = query != self.built_query;
        self.rows = build_rows(groups, &view_for, &query);
        self.built_query = query;

        if self.rows.is_empty() {
            self.state.select(None);
            return;
        }
        let next = if query_changed && !self.built_query.is_empty() {
            self.rows.iter().position(|r| r.matched)
        } else {
            old_key.and_then(|key| {
                self.index_of(&key).or_else(|| match key {
                    RowKey::Session(project, _) => self.index_of(&RowKey::Project(project)),
                    RowKey::Project(_) | RowKey::Group(_) => None,
                })
            })
        };
        let fallback = old_idx.unwrap_or(0).min(self.rows.len() - 1);
        self.state.select(Some(next.unwrap_or(fallback)));
    }

    fn index_of(&self, key: &RowKey) -> Option<usize> {
        self.rows.iter().position(|r| &r.key() == key)
    }

    /// Move the selection to `key`'s row; returns whether it is listed.
    pub fn select_key(&mut self, key: &RowKey) -> bool {
        match self.index_of(key) {
            Some(i) => {
                self.state.select(Some(i));
                true
            }
            None => false,
        }
    }

    pub fn selected_row(&self) -> Option<&SidebarRow> {
        self.state.selected().and_then(|i| self.rows.get(i))
    }

    /// The selected row's project key (header or session row; not a heading).
    pub fn selected_project(&self) -> Option<&str> {
        self.selected_row()
            .filter(|r| !r.heading)
            .map(|r| r.project_name.as_str())
    }

    /// The group of the selected row, whatever its kind.
    pub fn selected_group(&self) -> Option<&str> {
        self.selected_row().map(|r| r.group.as_str())
    }

    /// What opening the selection opens: the project's key, plus the tab to
    /// show when a session row is selected. `None` on a group heading.
    pub fn selected_target(&self) -> Option<(String, Option<usize>)> {
        self.selected_row().filter(|r| !r.heading).map(|r| {
            (
                r.project_name.clone(),
                r.session.as_ref().map(|(tab, _)| *tab),
            )
        })
    }

    pub fn select_next(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let i = self
            .state
            .selected()
            .map_or(0, |i| (i + 1).min(self.rows.len() - 1));
        self.state.select(Some(i));
    }

    pub fn select_prev(&mut self) {
        if self.rows.is_empty() {
            return;
        }
        let i = self.state.selected().map_or(0, |i| i.saturating_sub(1));
        self.state.select(Some(i));
    }

    /// Scroll the list `delta` rows (positive = down) for the sidebar drawn in
    /// `area`, leaving the selection alone: the mouse wheel. The selection
    /// can't move instead, since while focus is elsewhere it follows the shown
    /// tab and would be reset on the next frame.
    pub fn scroll_by(&mut self, area: Rect, delta: isize) {
        let Some(selected) = self.state.selected() else {
            return;
        };
        let height = self.list_area(area).height as usize;
        let max = self.rows.len().saturating_sub(height);
        let offset = self.state.offset().saturating_add_signed(delta).min(max);
        *self.state.offset_mut() = offset;
        self.scrolled_from = Some(selected);
    }

    /// The row index under screen row `y` for a sidebar drawn in `area`.
    pub fn row_at(&self, area: Rect, y: u16) -> Option<usize> {
        let list = self.list_area(area);
        if y < list.y || y >= list.y + list.height {
            return None;
        }
        let idx = (y - list.y) as usize + self.state.offset();
        (idx < self.rows.len()).then_some(idx)
    }

    /// Where the rows go inside the bordered `area`: below the filter input
    /// line while filtering.
    fn list_area(&self, area: Rect) -> Rect {
        let inner = Block::default().borders(Borders::ALL).inner(area);
        if self.filter.is_some() && inner.height > 0 {
            Rect {
                y: inner.y + 1,
                height: inner.height - 1,
                ..inner
            }
        } else {
            inner
        }
    }

    /// Draw the sidebar. Returns where the cursor belongs while the filter
    /// input is open (the caller places it when the sidebar has focus).
    pub fn render(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        theme: &crate::settings::Theme,
    ) -> Option<Position> {
        let border_style = Style::default().fg(if self.focused {
            theme.border_focused
        } else {
            theme.border_unfocused
        });
        let block = bordered(theme)
            .title(" projects ")
            .border_style(border_style);
        let inner = block.inner(area);
        block.render(area, buf);

        let mut cursor = None;
        if let Some(query) = &self.filter
            && inner.height > 0
        {
            let line = Rect { height: 1, ..inner };
            const PROMPT: &str = "/ ";
            Paragraph::new(Span::styled(PROMPT, Style::default().fg(theme.accent)))
                .render(line, buf);
            let prompt = (cell_width(PROMPT) as u16).min(line.width);
            let field = Rect {
                x: line.x + prompt,
                width: line.width - prompt,
                ..line
            };
            cursor = Some(query.render(field, buf, Style::default()));
        }

        let list_area = self.list_area(area);
        if self.rows.is_empty() {
            if self.filter.as_deref().is_some_and(|q| !q.is_empty()) {
                Paragraph::new("no matches")
                    .style(Style::default().fg(theme.hint))
                    .render(list_area, buf);
            }
            return cursor;
        }

        let width = list_area.width as usize;
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .map(|row| ListItem::new(self.row_line(row, width, theme)))
            .collect();
        let list = List::new(items).highlight_style(
            Style::default()
                .fg(theme.accent_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        if self.scrolled_from.is_some() && self.scrolled_from == self.state.selected() {
            // Wheel-scrolled: hold the offset. `List` would pull the selection
            // back into view, so draw from a copy that only carries the
            // selection when it is on-screen.
            let height = list_area.height as usize;
            let offset = self
                .state
                .offset()
                .min(self.rows.len().saturating_sub(height));
            let selected = self
                .state
                .selected()
                .filter(|&i| i >= offset && i < offset + height);
            let mut view = ListState::default()
                .with_offset(offset)
                .with_selected(selected);
            StatefulWidget::render(list, list_area, buf, &mut view);
            *self.state.offset_mut() = offset;
        } else {
            self.scrolled_from = None;
            StatefulWidget::render(list, list_area, buf, &mut self.state);
        }
        cursor
    }

    fn row_line(
        &self,
        row: &SidebarRow,
        width: usize,
        theme: &crate::settings::Theme,
    ) -> Line<'static> {
        if row.heading {
            // A group heading: its name, set apart in the accent color.
            let note = row
                .note
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default();
            let name = truncate_to_width(&row.label, width);
            let room = width.saturating_sub(cell_width(&name));
            return Line::from(vec![
                Span::styled(
                    name,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                ),
                Span::styled(
                    truncate_to_width(&note, room),
                    Style::default().fg(theme.hint),
                ),
            ]);
        }
        let Some((_, session)) = &row.session else {
            // Project header. `*` marks a project with a live session: accent on
            // the active (shown) project, dim on ones loaded in the background.
            let active = self.active.as_deref() == Some(row.project_name.as_str());
            let marker = if active {
                Span::styled(" *", Style::default().fg(theme.accent))
            } else if row.loaded {
                Span::styled(" *", Style::default().fg(theme.hint))
            } else {
                Span::raw("")
            };
            let mut style = Style::default().add_modifier(Modifier::BOLD);
            if !row.matched {
                // Listed only as context for matching sessions.
                style = style.fg(theme.hint);
            }
            let note = row
                .note
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default();
            let name = truncate_to_width(&row.label, width.saturating_sub(marker.width()));
            let room = width.saturating_sub(cell_width(&name) + marker.width());
            let note = truncate_to_width(&note, room);
            // The plugin's note gets what the name and the state leave.
            let listed_room = room.saturating_sub(cell_width(&note));
            let mut spans = vec![
                Span::styled(name, style),
                Span::styled(note, Style::default().fg(theme.hint)),
            ];
            if let Some(listed) = &row.listed_note
                && listed_room > 1
            {
                spans.push(Span::styled(
                    truncate_to_width(&format!(" {listed}"), listed_room),
                    Style::default().fg(theme.hint),
                ));
            }
            spans.push(marker);
            return Line::from(spans);
        };

        let (glyph, color) = match session.kind {
            SessionKind::Agent(ProjectStatus::Attention) => ("● ", theme.status_attention),
            SessionKind::Agent(ProjectStatus::Waiting) => ("● ", theme.status_waiting),
            SessionKind::Agent(ProjectStatus::Busy) => ("· ", theme.status_busy),
            SessionKind::Agent(ProjectStatus::None) => ("  ", theme.hint),
            SessionKind::Markdown => ("▤ ", theme.hint),
        };
        let name_style = if session.active {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if row.loaded {
            Style::default()
        } else {
            // Persisted but not running: opening the project resumes it.
            Style::default().fg(theme.hint)
        };
        // `⇡` (with the count past one) for the PRs the session opened,
        // colored by the most urgent.
        let marker = session.pr.map(|m| {
            let text = if m.count > 1 {
                format!(" ⇡{}", m.count)
            } else {
                " ⇡".to_string()
            };
            Span::styled(
                text,
                Style::default().fg(super::prs::urgency_color(m.urgency, theme)),
            )
        });
        // `?` (with the count past one) for its open inbox items; `⚠` when
        // one is a permission prompt.
        let inbox = session.inbox.filter(|m| m.count > 0).map(|m| {
            let glyph = if m.permission { "⚠" } else { "?" };
            let text = if m.count > 1 {
                format!(" {glyph}{}", m.count)
            } else {
                format!(" {glyph}")
            };
            Span::styled(text, Style::default().fg(theme.status_attention))
        });
        let marker_width =
            marker.as_ref().map_or(0, |m| m.width()) + inbox.as_ref().map_or(0, |m| m.width());
        let indent = if session.nested {
            INDENT.repeat(2)
        } else {
            INDENT.to_string()
        };
        let room = width.saturating_sub(cell_width(&indent) + cell_width(glyph) + marker_width);
        let name = truncate_to_width(&session.name, room);
        // The note gets what the name and the marker leave, so it's cut first.
        let note_room = room.saturating_sub(cell_width(&name));
        let mut spans = vec![
            Span::raw(indent),
            Span::styled(glyph, Style::default().fg(color)),
            Span::styled(name, name_style),
        ];
        if let Some(note) = &session.note
            && note_room > 1
        {
            let note = truncate_to_width(&format!(" {note}"), note_room);
            spans.push(Span::styled(note, Style::default().fg(theme.hint)));
        }
        spans.extend(inbox);
        spans.extend(marker);
        Line::from(spans)
    }
}

/// Lay out the tree for `query` (empty = unfiltered). A project is listed when
/// its name or any of its sessions match; under it go the matching sessions.
/// A session is matched against `"<project> <session>"`, so a query naming the
/// project lists all its sessions and `"wrk issues"` narrows to one. Filtered
/// projects are ordered by their best match within their group (groups keep
/// their order); sessions keep their tab order. A heading is listed while its
/// group has rows to show, and always when unfiltered.
fn build_rows<F>(groups: &[SidebarGroup<'_>], view_for: &F, query: &str) -> Vec<SidebarRow>
where
    F: Fn(&Project) -> ProjectView,
{
    let mut rows = Vec::new();
    for group in groups {
        let projects = group_rows(group, view_for, query);
        if let Some(label) = &group.label
            && (query.is_empty() || !projects.is_empty())
        {
            rows.push(SidebarRow {
                group: group.id.clone(),
                project_name: String::new(),
                label: label.clone(),
                note: group.note.clone(),
                listed_note: None,
                heading: true,
                loaded: false,
                session: None,
                // Context while filtering, never a match of its own.
                matched: query.is_empty(),
            });
        }
        rows.extend(projects);
    }
    rows
}

/// One group's project and session rows for `query`.
fn group_rows<F>(group: &SidebarGroup<'_>, view_for: &F, query: &str) -> Vec<SidebarRow>
where
    F: Fn(&Project) -> ProjectView,
{
    let pattern = (!query.is_empty())
        .then(|| Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart));
    let mut matcher = Matcher::new(Config::DEFAULT);
    let mut buf = Vec::new();
    let mut score = |text: &str| -> Option<u32> {
        match &pattern {
            None => Some(0),
            Some(p) => p.score(Utf32Str::new(text, &mut buf), &mut matcher),
        }
    };

    let mut groups: Vec<(u32, Vec<SidebarRow>)> = Vec::new();
    for project in &group.projects {
        let view = view_for(project);
        let label = project.display_name();
        let header_score = score(label);
        let mut best = header_score;
        let mut sessions = Vec::new();
        for (tab, info) in view.sessions.into_iter().enumerate() {
            if let Some(s) = score(&format!("{label} {}", info.name)) {
                best = best.max(Some(s));
                sessions.push((tab, info));
            }
        }
        let Some(best) = best else {
            continue;
        };
        let note = project.remote.as_ref().and_then(|r| r.state.clone());
        let listed_note = project.remote.as_ref().and_then(|r| r.note.clone());
        let row = |session: Option<(usize, SessionInfo)>, matched: bool| SidebarRow {
            group: group.id.clone(),
            project_name: project.name.clone(),
            label: label.to_string(),
            note: note.clone(),
            listed_note: listed_note.clone(),
            heading: false,
            loaded: view.loaded,
            session,
            matched,
        };
        let mut group = vec![row(None, header_score.is_some())];
        group.extend(sessions.into_iter().map(|s| row(Some(s), true)));
        groups.push((best, group));
    }
    if pattern.is_some() {
        // Stable: equal scores keep store order.
        groups.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    }
    groups.into_iter().flat_map(|(_, rows)| rows).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn project(name: &str) -> Project {
        Project {
            name: name.to_string(),
            path: PathBuf::from("/tmp"),
            tags: vec![],
            layout_mode: None,
            shell_passthrough: None,
            claude_sessions: vec![],
            session_names: BTreeMap::new(),
            documents: Vec::new(),
            plugin: None,
            plugin_config: BTreeMap::new(),
            remote: None,
        }
    }

    /// The local group alone, as wrk builds it when no plugin lists projects.
    fn local(projects: &[Project]) -> Vec<SidebarGroup<'_>> {
        vec![SidebarGroup {
            id: SidebarGroup::LOCAL.into(),
            label: None,
            note: None,
            projects: projects.iter().collect(),
        }]
    }

    fn store(names: &[&str]) -> Vec<Project> {
        names.iter().map(|n| project(n)).collect()
    }

    fn remote(plugin: &str, id: &str, label: &str, state: Option<&str>) -> Project {
        Project {
            name: format!("{plugin}/{id}"),
            remote: Some(crate::store::RemoteMeta {
                plugin: plugin.into(),
                id: id.into(),
                label: label.into(),
                state: state.map(str::to_string),
                note: None,
                sessions: vec![],
                actions: vec![],
            }),
            ..project(label)
        }
    }

    fn agent(name: &str) -> SessionInfo {
        SessionInfo {
            pr: None,
            inbox: None,
            note: None,
            name: name.to_string(),
            kind: SessionKind::Agent(ProjectStatus::Waiting),
            active: false,
            nested: false,
        }
    }

    /// `wrk` has three sessions, `notes` one, `empty` none.
    fn view(p: &Project) -> ProjectView {
        let names: &[&str] = match p.name.as_str() {
            "wrk" => &["main", "handle issues", "cool feature"],
            "notes" => &["ideas"],
            _ => &[],
        };
        ProjectView {
            loaded: true,
            sessions: names.iter().map(|n| agent(n)).collect(),
        }
    }

    fn filtered(query: &str) -> ProjectSidebar {
        ProjectSidebar {
            filter: Some(query.into()),
            ..Default::default()
        }
    }

    fn keys(sb: &ProjectSidebar) -> Vec<RowKey> {
        sb.rows.iter().map(SidebarRow::key).collect()
    }

    fn session(p: &str, tab: usize) -> RowKey {
        RowKey::Session(p.to_string(), tab)
    }

    fn header(p: &str) -> RowKey {
        RowKey::Project(p.to_string())
    }

    #[test]
    fn unfiltered_nests_sessions_under_their_project() {
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk", "notes", "empty"])), view);
        assert_eq!(
            keys(&sb),
            vec![
                header("wrk"),
                session("wrk", 0),
                session("wrk", 1),
                session("wrk", 2),
                header("notes"),
                session("notes", 0),
                header("empty"),
            ]
        );
        assert!(sb.rows.iter().all(|r| r.matched));
        assert_eq!(sb.state.selected(), Some(0));
    }

    #[test]
    fn filter_on_a_session_lists_its_project_as_context_and_selects_the_session() {
        let mut sb = filtered("issues");
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        assert_eq!(keys(&sb), vec![header("wrk"), session("wrk", 1)]);
        assert!(!sb.rows[0].matched, "header is context only");
        assert_eq!(sb.selected_target(), Some(("wrk".into(), Some(1))));
    }

    #[test]
    fn filter_on_a_project_lists_all_its_sessions() {
        let mut sb = filtered("notes");
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        assert_eq!(keys(&sb), vec![header("notes"), session("notes", 0)]);
        assert_eq!(sb.selected_target(), Some(("notes".into(), None)));
    }

    #[test]
    fn project_and_session_terms_narrow_together() {
        let mut sb = filtered("wrk cool");
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        assert_eq!(keys(&sb), vec![header("wrk"), session("wrk", 2)]);
    }

    #[test]
    fn no_match_lists_nothing() {
        let mut sb = filtered("zzzz");
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        assert!(sb.rows.is_empty());
        assert_eq!(sb.state.selected(), None);
        assert_eq!(sb.selected_target(), None);
    }

    #[test]
    fn selection_follows_its_row_when_rows_shift() {
        let mut sb = ProjectSidebar::default();
        let s = store(&["notes", "wrk"]);
        let s = local(&s);
        sb.rebuild(&s, view);
        assert!(sb.select_key(&session("wrk", 1)));
        // `notes` gains a session above the selection.
        sb.rebuild(&s, |p| {
            let mut v = view(p);
            if p.name == "notes" {
                v.sessions.push(agent("more"));
            }
            v
        });
        assert_eq!(
            sb.selected_row().map(SidebarRow::key),
            Some(session("wrk", 1))
        );
    }

    #[test]
    fn a_vanished_session_falls_back_to_its_project() {
        let mut sb = ProjectSidebar::default();
        let s = store(&["wrk", "notes"]);
        let s = local(&s);
        sb.rebuild(&s, view);
        assert!(sb.select_key(&session("wrk", 2)));
        sb.rebuild(&s, |p| {
            let mut v = view(p);
            v.sessions.truncate(1);
            v
        });
        assert_eq!(sb.selected_row().map(SidebarRow::key), Some(header("wrk")));
    }

    #[test]
    fn clearing_the_filter_keeps_the_selected_row() {
        let mut sb = ProjectSidebar::default();
        let s = store(&["wrk", "notes"]);
        let s = local(&s);
        sb.filter = Some("cool".into());
        sb.rebuild(&s, view);
        assert_eq!(
            sb.selected_row().map(SidebarRow::key),
            Some(session("wrk", 2))
        );
        sb.filter = None;
        sb.rebuild(&s, view);
        assert_eq!(
            sb.selected_row().map(SidebarRow::key),
            Some(session("wrk", 2))
        );
    }

    #[test]
    fn row_at_accounts_for_border_and_filter_line() {
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        let area = Rect::new(0, 0, 24, 20);
        assert_eq!(sb.row_at(area, 0), None, "top border");
        assert_eq!(sb.row_at(area, 1), Some(0));
        assert_eq!(sb.row_at(area, 3), Some(2));
        assert_eq!(sb.row_at(area, 7), None, "past the last row");
        sb.filter = Some(TextInput::default());
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        assert_eq!(sb.row_at(area, 1), None, "filter input line");
        assert_eq!(sb.row_at(area, 2), Some(0));
    }

    fn rendered(sb: &mut ProjectSidebar, area: Rect) -> Vec<String> {
        let mut buf = Buffer::empty(area);
        sb.render(area, &mut buf, &crate::settings::Theme::default());
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    /// Twenty projects in a sidebar showing eight rows (ten tall, minus borders).
    fn long_sidebar() -> (ProjectSidebar, Vec<Project>, Rect) {
        let names: Vec<String> = (0..20).map(|i| format!("p{i:02}")).collect();
        let projects = store(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&projects), view);
        (sb, projects, Rect::new(0, 0, 20, 10))
    }

    #[test]
    fn the_wheel_scrolls_the_list_without_moving_the_selection() {
        let (mut sb, projects, area) = long_sidebar();
        rendered(&mut sb, area);
        assert_eq!(sb.state.selected(), Some(0));

        sb.scroll_by(area, 3);
        let rows = rendered(&mut sb, area);
        assert!(rows[1].starts_with("│p03"), "scrolled 3 rows: {rows:?}");
        assert_eq!(sb.state.selected(), Some(0), "selection unchanged");
        assert_eq!(sb.row_at(area, 1), Some(3), "clicks map through the scroll");

        // Rebuilding each frame (as the app does) keeps the scrolled view.
        sb.rebuild(&local(&projects), view);
        assert!(rendered(&mut sb, area)[1].starts_with("│p03"));

        // Scrolling clamps at both ends.
        sb.scroll_by(area, 100);
        let rows = rendered(&mut sb, area);
        assert!(
            rows[8].starts_with("│p19"),
            "last row at the bottom: {rows:?}"
        );
        assert_eq!(sb.state.offset(), 12);
        sb.scroll_by(area, -100);
        assert!(rendered(&mut sb, area)[1].starts_with("│p00"));
    }

    #[test]
    fn moving_the_selection_brings_it_back_into_view_after_a_wheel_scroll() {
        let (mut sb, _projects, area) = long_sidebar();
        rendered(&mut sb, area);
        sb.scroll_by(area, 10);
        rendered(&mut sb, area);
        assert_eq!(sb.state.offset(), 10);

        // The selection (row 0) is off-screen; moving it snaps the view back.
        sb.select_next();
        let rows = rendered(&mut sb, area);
        assert_eq!(sb.state.offset(), 1, "row 1 is the first visible row");
        assert!(rows[1].starts_with("│p01"), "{rows:?}");
    }

    #[test]
    fn the_box_has_rounded_corners_unless_the_theme_says_square() {
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk", "notes"])), view);
        let area = Rect::new(0, 0, 20, 10);
        let rows = rendered(&mut sb, area);
        assert!(
            rows[0].starts_with('╭') && rows[0].ends_with('╮'),
            "{rows:?}"
        );
        assert!(
            rows[9].starts_with('╰') && rows[9].ends_with('╯'),
            "{rows:?}"
        );

        let square = crate::settings::Theme {
            border_type: ratatui::widgets::BorderType::Plain,
            ..Default::default()
        };
        let mut buf = Buffer::empty(area);
        sb.render(area, &mut buf, &square);
        assert_eq!(buf[(0, 0)].symbol(), "┌");
    }

    #[test]
    fn renders_sessions_inset_with_indicators() {
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk"])), |p| {
            let mut v = view(p);
            v.sessions[1].kind = SessionKind::Agent(ProjectStatus::Busy);
            v.sessions[2].kind = SessionKind::Markdown;
            v
        });
        let lines = rendered(&mut sb, Rect::new(0, 0, 24, 6));
        assert_eq!(lines[1], "│wrk *                 │");
        assert_eq!(lines[2], "│  ● main              │");
        assert_eq!(lines[3], "│  · handle issues     │");
        assert_eq!(lines[4], "│  ▤ cool feature      │");
    }

    #[test]
    fn long_session_names_truncate_with_an_ellipsis() {
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk"])), |_| ProjectView {
            loaded: false,
            sessions: vec![agent("implement my cool new feature")],
        });
        let lines = rendered(&mut sb, Rect::new(0, 0, 24, 4));
        assert_eq!(lines[2], "│  ● implement my cool…│");
    }

    #[test]
    fn plugin_groups_get_headings_and_the_local_group_one_too() {
        let locals = store(&["wrk"]);
        let boxes = [
            remote("boxes", "i-1", "dev-box", None),
            remote("boxes", "i-2", "scratch", Some("stopped")),
        ];
        let groups = vec![
            SidebarGroup {
                id: SidebarGroup::LOCAL.into(),
                label: Some("local".into()),
                note: None,
                projects: locals.iter().collect(),
            },
            SidebarGroup {
                id: "boxes".into(),
                label: Some("boxes".into()),
                note: None,
                projects: boxes.iter().collect(),
            },
        ];
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&groups, |p| match p.display_name() {
            "dev-box" => ProjectView {
                loaded: false,
                sessions: vec![agent("web-main"), agent("web-fix")],
            },
            _ => view(p),
        });
        assert_eq!(
            keys(&sb),
            vec![
                RowKey::Group("".into()),
                header("wrk"),
                session("wrk", 0),
                session("wrk", 1),
                session("wrk", 2),
                RowKey::Group("boxes".into()),
                header("boxes/i-1"),
                session("boxes/i-1", 0),
                session("boxes/i-1", 1),
                header("boxes/i-2"),
            ]
        );
        // A heading opens nothing; a listed project opens by its key.
        assert_eq!(sb.selected_target(), None);
        assert_eq!(sb.selected_group(), Some(""));
        assert!(sb.select_key(&session("boxes/i-1", 1)));
        assert_eq!(sb.selected_target(), Some(("boxes/i-1".into(), Some(1))));
        assert_eq!(sb.selected_project(), Some("boxes/i-1"));
        assert_eq!(sb.selected_group(), Some("boxes"));

        let lines = rendered(&mut sb, Rect::new(0, 0, 24, 12));
        assert_eq!(lines[6], "│boxes                 │");
        assert_eq!(lines[7], "│dev-box               │");
        assert_eq!(lines[8], "│  ● web-main          │");
        assert_eq!(lines[10], "│scratch stopped *     │");

        // Filtering keeps groups apart and lists a heading only above matches.
        let mut sb = filtered("fix");
        sb.rebuild(&groups, |p| match p.display_name() {
            "dev-box" => ProjectView {
                loaded: false,
                sessions: vec![agent("web-main"), agent("web-fix")],
            },
            _ => ProjectView::default(),
        });
        assert_eq!(
            keys(&sb),
            vec![
                RowKey::Group("boxes".into()),
                header("boxes/i-1"),
                session("boxes/i-1", 1)
            ]
        );
        assert_eq!(
            sb.selected_row().map(SidebarRow::key),
            Some(session("boxes/i-1", 1))
        );
    }

    #[test]
    fn session_notes_sit_between_the_name_and_the_pr_marker_and_are_cut_first() {
        let noted = |name: &str, note: &str, pr: bool| SessionInfo {
            note: Some(note.into()),
            pr: pr.then_some(crate::prs::PrMarker {
                count: 1,
                urgency: crate::prs::PrUrgency::Open,
            }),
            ..agent(name)
        };
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk"])), |_| ProjectView {
            loaded: false,
            sessions: vec![
                noted("main", "$12", true),
                noted("web", "$3", false),
                noted("a long session name", "$140", false),
                noted("session name", "$140", true),
            ],
        });
        let lines = rendered(&mut sb, Rect::new(0, 0, 24, 7));
        assert_eq!(lines[2], "│  ● main $12 ⇡        │");
        assert_eq!(lines[3], "│  ● web $3            │");
        // The name keeps priority: the note gets only what's left …
        assert_eq!(lines[4], "│  ● a long session na…│");
        assert_eq!(lines[5], "│  ● session name $1… ⇡│");
        // … and the filter doesn't match it.
        let mut sb = filtered("$12");
        sb.rebuild(&local(&store(&["wrk"])), |_| ProjectView {
            loaded: false,
            sessions: vec![noted("main", "$12", false)],
        });
        assert!(keys(&sb).is_empty());
    }

    #[test]
    fn project_notes_follow_the_name_and_state_and_are_cut_first() {
        let noted = |id: &str, label: &str, state: Option<&str>, note: &str| {
            let mut p = remote("boxes", id, label, state);
            p.remote.as_mut().unwrap().note = Some(note.into());
            p
        };
        let boxes = [
            noted("i-1", "dev-box", None, "Dec $646"),
            noted("i-2", "scratch", Some("stopped"), "$923 (Dec $646)"),
            noted("i-3", "a long machine name", Some("stopped"), "$9"),
            remote("boxes", "i-4", "plain", None),
        ];
        let groups = vec![SidebarGroup {
            id: "boxes".into(),
            label: None,
            note: None,
            projects: boxes.iter().collect(),
        }];
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&groups, |_| ProjectView::default());
        let lines = rendered(&mut sb, Rect::new(0, 0, 26, 7));
        assert_eq!(lines[1], "│dev-box Dec $646        │");
        // The state keeps priority over the note, which gets what's left.
        assert_eq!(lines[2], "│scratch stopped $923 (D…│");
        assert_eq!(lines[3], "│a long machine name sto…│");
        assert_eq!(lines[4], "│plain                   │");
        // The filter doesn't match notes.
        let mut sb = filtered("646");
        sb.rebuild(&groups, |_| ProjectView::default());
        assert!(keys(&sb).is_empty());
    }

    #[test]
    fn a_document_an_agent_opened_is_indented_under_it() {
        let doc = |name: &str, nested: bool| SessionInfo {
            kind: SessionKind::Markdown,
            nested,
            ..agent(name)
        };
        let mut sb = ProjectSidebar::default();
        sb.rebuild(&local(&store(&["wrk"])), |_| ProjectView {
            loaded: true,
            sessions: vec![agent("main"), doc("plan.md", true), doc("notes.md", false)],
        });
        let lines = rendered(&mut sb, Rect::new(0, 0, 24, 6));
        assert_eq!(lines[2], "│  ● main              │");
        assert_eq!(lines[3], "│    ▤ plan.md         │");
        assert_eq!(lines[4], "│  ▤ notes.md          │");
    }

    #[test]
    fn filter_line_shows_the_query_tail_and_places_the_cursor() {
        let mut sb = filtered("handle");
        sb.rebuild(&local(&store(&["wrk"])), view);
        let area = Rect::new(0, 0, 24, 6);
        let mut buf = Buffer::empty(area);
        let cursor = sb.render(area, &mut buf, &crate::settings::Theme::default());
        assert_eq!(cursor, Some(Position::new(9, 1)));
        // A long query scrolls to keep the cursor in view.
        let mut sb = filtered("a long query that overflows");
        sb.rebuild(&local(&store(&["wrk"])), view);
        let cursor = sb.render(area, &mut buf, &crate::settings::Theme::default());
        assert_eq!(cursor, Some(Position::new(22, 1)));
        assert_eq!(buf[(21, 1)].symbol(), "s");
        // Clicking the query moves its cursor.
        let q = sb.filter.as_mut().unwrap();
        assert!(q.click(3, 1));
        assert!(q.cursor_chars() > 0 && q.cursor_chars() < q.chars().count());
    }
}
