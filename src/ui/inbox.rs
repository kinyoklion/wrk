//! The `Alt+i` inbox list: open items grouped by session, permission
//! prompts first, with the selected item's text below.

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget, Wrap};

use super::input::TextInput;
use super::modal::centered_rect;
use super::{bordered, cell_width, truncate_to_width};
use crate::inbox::{InboxItem, ItemKind};
use crate::settings::Theme;

/// What the list is limited to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    All,
    /// A project key.
    Project(String),
    /// A project key and an agent session id.
    Session(String, String),
}

/// One item with how its project and session are named.
#[derive(Debug, Clone)]
pub struct InboxRow {
    pub item: InboxItem,
    pub project: String,
    pub session: String,
    /// Its agent is running, so a reply is typed in at once.
    pub running: bool,
}

impl InboxRow {
    fn haystack(&self) -> String {
        format!(
            "{} {} {} {}",
            self.item.title, self.item.body, self.project, self.session
        )
        .to_lowercase()
    }

    /// The session group it's listed under.
    fn group(&self) -> GroupKey {
        GroupKey {
            project: self.item.project.clone(),
            session: self
                .item
                .session_id
                .clone()
                .unwrap_or_else(|| format!("name:{}", self.item.tab_name)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GroupKey {
    pub project: String,
    /// The session id (or `name:<tab name>` for an item without one).
    pub session: String,
}

/// A line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A session's heading: the group, its label and how many are open.
    Heading {
        key: GroupKey,
        label: String,
        open: usize,
        newest: u64,
    },
    /// An item, by index into `rows`; `grouped` items are indented under a
    /// heading, permission items stand alone.
    Item { row: usize, grouped: bool },
}

/// What the selection is on, kept across rebuilds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selected {
    Heading(GroupKey),
    Item(String),
}

#[derive(Debug, Clone, Default)]
pub struct InboxModal {
    /// Every item (open and dismissed), oldest first.
    pub rows: Vec<InboxRow>,
    /// Unix seconds the rows were built at (for ages).
    pub now: u64,
    pub scope: Scope,
    /// Dismissed items are listed too (`a`).
    pub show_dismissed: bool,
    pub query: TextInput,
    /// The `/` filter line is taking keys.
    pub filtering: bool,
    /// Index into [`entries`](Self::entries).
    pub selected: usize,
    /// The reply being written, while the reply field is open.
    pub replying: Option<TextInput>,
    /// `d` on a heading asks first; the second `d` dismisses them all.
    pub confirm_all: bool,
    /// How far the selected item's text is scrolled.
    pub body_scroll: u16,
    /// The last failure to read or write the inbox file.
    pub error: Option<String>,
}

impl InboxModal {
    pub fn new(scope: Scope) -> InboxModal {
        InboxModal {
            scope,
            ..Default::default()
        }
    }

    /// Replace the rows, keeping the selection on the same line.
    pub fn set_rows(&mut self, rows: Vec<InboxRow>, now: u64) {
        let selected = self.selected_key();
        self.rows = rows;
        self.now = now;
        if let Some(key) = selected {
            self.select(&key);
        }
        self.clamp();
    }

    /// Put the selection on `key`, if it's listed.
    pub fn select(&mut self, key: &Selected) -> bool {
        let entries = self.entries();
        let found = entries.iter().position(|e| match (e, key) {
            (Entry::Heading { key: k, .. }, Selected::Heading(want)) => k == want,
            (Entry::Item { row, .. }, Selected::Item(id)) => &self.rows[*row].item.id == id,
            _ => false,
        });
        if let Some(i) = found {
            self.selected = i;
        }
        found.is_some()
    }

    /// Whether `row` is listed under the scope, the dismissed toggle and the
    /// filter.
    fn shows(&self, row: &InboxRow, needle: &str) -> bool {
        let in_scope = match &self.scope {
            Scope::All => true,
            Scope::Project(p) => &row.item.project == p,
            Scope::Session(p, s) => row.item.is_from(p, Some(s)),
        };
        in_scope
            && (self.show_dismissed || row.item.is_open())
            && (needle.is_empty() || row.haystack().contains(needle))
    }

    /// The lines of the list: permission items first (newest first), then a
    /// heading per session with items listed, sessions with the newest item
    /// first, each session's items oldest first.
    pub fn entries(&self) -> Vec<Entry> {
        let needle = self.query.to_lowercase();
        let shown: Vec<usize> = (0..self.rows.len())
            .filter(|&i| self.shows(&self.rows[i], &needle))
            .collect();
        let mut entries = Vec::new();
        let mut permissions: Vec<usize> = shown
            .iter()
            .copied()
            .filter(|&i| self.rows[i].item.kind == ItemKind::Permission)
            .collect();
        permissions.sort_by_key(|&i| std::cmp::Reverse(self.rows[i].item.created_at));
        for row in permissions {
            entries.push(Entry::Item {
                row,
                grouped: false,
            });
        }
        let mut groups: Vec<(GroupKey, Vec<usize>)> = Vec::new();
        for &i in shown
            .iter()
            .filter(|&&i| self.rows[i].item.kind == ItemKind::Question)
        {
            let key = self.rows[i].group();
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, rows)) => rows.push(i),
                None => groups.push((key, vec![i])),
            }
        }
        let newest = |rows: &[usize]| {
            rows.iter()
                .map(|&i| self.rows[i].item.created_at)
                .max()
                .unwrap_or_default()
        };
        groups.sort_by_key(|(_, rows)| std::cmp::Reverse(newest(rows)));
        for (key, mut rows) in groups {
            rows.sort_by_key(|&i| (self.rows[i].item.created_at, i));
            let first = &self.rows[rows[0]];
            entries.push(Entry::Heading {
                label: format!("{} / {}", first.project, first.session),
                open: rows
                    .iter()
                    .filter(|&&i| self.rows[i].item.is_open())
                    .count(),
                newest: newest(&rows),
                key,
            });
            entries.extend(
                rows.into_iter()
                    .map(|row| Entry::Item { row, grouped: true }),
            );
        }
        entries
    }

    pub fn selected_entry(&self) -> Option<Entry> {
        self.entries().get(self.selected).cloned()
    }

    pub fn selected_key(&self) -> Option<Selected> {
        Some(match self.selected_entry()? {
            Entry::Heading { key, .. } => Selected::Heading(key),
            Entry::Item { row, .. } => Selected::Item(self.rows[row].item.id.clone()),
        })
    }

    /// The selected item, when the selection is on one.
    pub fn selected_row(&self) -> Option<&InboxRow> {
        match self.selected_entry()? {
            Entry::Item { row, .. } => self.rows.get(row),
            Entry::Heading { .. } => None,
        }
    }

    /// The questions under the selected heading (or the selected question's
    /// group); a permission item stands alone.
    pub fn selected_group(&self) -> Vec<&InboxRow> {
        let key = match self.selected_entry() {
            Some(Entry::Heading { key, .. }) => key,
            Some(Entry::Item { row, .. }) if self.rows[row].item.kind == ItemKind::Permission => {
                return vec![&self.rows[row]];
            }
            Some(Entry::Item { row, .. }) => self.rows[row].group(),
            None => return Vec::new(),
        };
        let needle = self.query.to_lowercase();
        self.rows
            .iter()
            .filter(|r| {
                r.item.kind == ItemKind::Question && r.group() == key && self.shows(r, &needle)
            })
            .collect()
    }

    pub fn select_next(&mut self) {
        if self.selected + 1 < self.entries().len() {
            self.selected += 1;
            self.body_scroll = 0;
        }
    }

    pub fn select_prev(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
            self.body_scroll = 0;
        }
    }

    /// Keep the selection within what's listed.
    pub fn clamp(&mut self) {
        self.selected = self.selected.min(self.entries().len().saturating_sub(1));
    }

    /// Open items within the scope (ignoring the filter).
    pub fn open_in_scope(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| {
                r.item.is_open()
                    && match &self.scope {
                        Scope::All => true,
                        Scope::Project(p) => &r.item.project == p,
                        Scope::Session(p, s) => r.item.is_from(p, Some(s)),
                    }
            })
            .count()
    }

    /// How the scope reads in the title: "all projects", "project wrk", …
    pub fn scope_label(&self) -> String {
        match &self.scope {
            Scope::All => "all projects".into(),
            Scope::Project(p) => {
                let label = self
                    .rows
                    .iter()
                    .find(|r| &r.item.project == p)
                    .map_or(p.as_str(), |r| r.project.as_str());
                format!("project {label}")
            }
            Scope::Session(p, s) => {
                let label = self
                    .rows
                    .iter()
                    .find(|r| r.item.is_from(p, Some(s)))
                    .map_or_else(|| s.clone(), |r| format!("{} / {}", r.project, r.session));
                format!("session {label}")
            }
        }
    }

    /// The title line: `Inbox · 3 open · all projects`.
    pub fn title(&self) -> String {
        let mut title = format!(
            "Inbox · {} open · {}",
            self.open_in_scope(),
            self.scope_label()
        );
        if self.show_dismissed {
            title.push_str(" · with dismissed");
        }
        title
    }

    /// The key hints for the footer.
    pub fn footer(&self) -> &'static str {
        if self.replying.is_some() {
            "type your reply   Enter: send   Esc: cancel"
        } else if self.filtering {
            "type to filter   Enter: done   Esc: clear"
        } else if self.confirm_all {
            "d again: dismiss all of this session's open items   any other key: cancel"
        } else if self.show_dismissed && self.selected_row().is_some_and(|r| !r.item.is_open()) {
            "Enter: jump   d: restore   p: project   s: session   a: hide dismissed   /: filter   Esc: close"
        } else {
            "Enter: jump   r: reply   d: dismiss   p: project   s: session   a: dismissed   /: filter   Esc: close"
        }
    }

    /// The selected line's detail: an item's title and text (and how it was
    /// closed), or a heading's open items.
    pub fn detail(&self) -> Vec<String> {
        match self.selected_entry() {
            Some(Entry::Item { row, .. }) => {
                let r = &self.rows[row];
                let mut lines = vec![r.item.title.clone()];
                if let Some(d) = &r.item.dismissed {
                    let mut how = format!("({} {} ago", d.how.label(), age(self.now, d.at));
                    if let Some(reply) = &d.reply {
                        how.push_str(&format!(": “{}”", one_line(reply)));
                    }
                    how.push(')');
                    lines.push(how);
                }
                if let Some(reply) = &r.item.reply {
                    lines.push(match &reply.error {
                        Some(e) => format!("(reply not sent: {e}; r to try again)"),
                        None => "(reply pending: waiting for the session to start)".into(),
                    });
                }
                if !r.item.body.is_empty() {
                    lines.push(String::new());
                    lines.extend(r.item.body.lines().map(str::to_string));
                }
                lines
            }
            Some(Entry::Heading { label, .. }) => {
                let mut lines = vec![label];
                for r in self.selected_group() {
                    if r.item.is_open() {
                        lines.push(format!("• {}", r.item.title));
                    }
                }
                lines
            }
            None => Vec::new(),
        }
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Option<Position> {
        let popup = centered_rect(90, 80, area);
        Clear.render(popup, buf);
        let block = bordered(theme)
            .title(format!(" {} ", self.title()))
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);
        if inner.height < 4 || inner.width < 20 {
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
        let hint = Style::default().fg(theme.hint);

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
        // The list gets up to half of what's left; the detail the rest.
        let room = footer_y.saturating_sub(y);
        let entries = self.entries();
        let list_height = (entries.len().max(1) as u16).min(room / 2).max(1);
        if entries.is_empty() {
            let note = if self.rows.iter().any(|r| r.item.is_open()) || self.show_dismissed {
                "(nothing here)"
            } else {
                "Nothing needs you. Sessions post here when they stop with a question \
                 (run `wrk install-hooks` once for the skill)."
            };
            Paragraph::new(truncate_to_width(note, width))
                .style(hint)
                .render(line_at(y), buf);
        }
        let start = self
            .selected
            .saturating_sub((list_height as usize).saturating_sub(1));
        for (offset, entry) in entries
            .iter()
            .enumerate()
            .skip(start)
            .take(list_height as usize)
        {
            let row_y = y + (offset - start) as u16;
            let line = self.entry_line(entry, width, theme);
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
        y += list_height;

        // A rule, then the reply field (while open) and the detail.
        if y < footer_y {
            Paragraph::new("─".repeat(width))
                .style(Style::default().fg(theme.border_unfocused))
                .render(line_at(y), buf);
            y += 1;
        }
        if let Some(reply) = &self.replying
            && y < footer_y
        {
            let line = line_at(y);
            Paragraph::new(Span::styled("reply: ", Style::default().fg(theme.accent)))
                .render(line, buf);
            let field = Rect {
                x: line.x + 7,
                width: line.width.saturating_sub(7),
                ..line
            };
            cursor = Some(reply.render(field, buf, Style::default()));
            y += 1;
        } else if let Some(reply) = &self.replying {
            reply.forget_drawn();
        }
        if y < footer_y {
            let detail_area = Rect {
                y,
                height: footer_y - y,
                ..inner
            };
            let mut lines: Vec<Line> = Vec::new();
            for (i, text) in self.detail().into_iter().enumerate() {
                let style = if i == 0 {
                    Style::default().add_modifier(Modifier::BOLD)
                } else if text.starts_with('(') {
                    hint
                } else {
                    Style::default()
                };
                lines.push(Line::styled(text, style));
            }
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.body_scroll, 0))
                .render(detail_area, buf);
        }

        Paragraph::new(truncate_to_width(self.footer(), width))
            .style(hint)
            .render(line_at(footer_y), buf);
        cursor
    }

    fn entry_line(&self, entry: &Entry, width: usize, theme: &Theme) -> Line<'static> {
        let hint = Style::default().fg(theme.hint);
        match entry {
            Entry::Heading {
                label,
                open,
                newest,
                ..
            } => {
                let tail = format!(" · {open} open · {}", age(self.now, *newest));
                let label = truncate_to_width(label, width.saturating_sub(cell_width(&tail)));
                Line::from(vec![
                    Span::styled(label, Style::default().add_modifier(Modifier::BOLD)),
                    Span::styled(tail, hint),
                ])
            }
            Entry::Item { row, grouped } => {
                let r = &self.rows[*row];
                let item = &r.item;
                let mut spans = Vec::new();
                let mut used = 0;
                if *grouped {
                    spans.push(Span::raw("    "));
                    used += 4;
                } else {
                    let lead = format!(
                        "⚠ {:<4} {} / {}  ",
                        age(self.now, item.created_at),
                        r.project,
                        r.session
                    );
                    let lead = truncate_to_width(&lead, width / 2);
                    used += cell_width(&lead);
                    spans.push(Span::styled(
                        lead,
                        Style::default().fg(theme.status_attention),
                    ));
                }
                let mut tail = String::new();
                if item.reply.as_ref().is_some_and(|r| r.error.is_none()) {
                    tail.push_str("  reply pending");
                } else if item.reply.is_some() {
                    tail.push_str("  reply failed");
                }
                if let Some(d) = &item.dismissed {
                    tail.push_str(&format!("  {}", d.how.label()));
                }
                let title_room = width.saturating_sub(used + cell_width(&tail));
                let title = truncate_to_width(&item.title, title_room);
                let style = if item.is_open() {
                    Style::default()
                } else {
                    hint.add_modifier(Modifier::CROSSED_OUT)
                };
                spans.push(Span::styled(title, style));
                spans.push(Span::styled(tail, hint));
                Line::from(spans)
            }
        }
    }
}

/// How long ago `then` was, briefly: `now`, `5m`, `2h`, `3d`.
pub fn age(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{Dismissal, DismissedBy};

    fn row(id: &str, session: &str, created_at: u64, kind: ItemKind) -> InboxRow {
        InboxRow {
            item: InboxItem {
                id: id.into(),
                created_at,
                kind,
                project: if session == "other" {
                    "q".into()
                } else {
                    "p".into()
                },
                session_id: Some(session.into()),
                tab_name: session.into(),
                title: format!("title {id}"),
                body: format!("body of {id}"),
                ..Default::default()
            },
            project: if session == "other" {
                "q".into()
            } else {
                "p".into()
            },
            session: session.into(),
            running: true,
        }
    }

    fn modal() -> InboxModal {
        let mut m = InboxModal::default();
        let mut gone = row("gone", "s1", 5, ItemKind::Question);
        gone.item.dismissed = Some(Dismissal {
            at: 50,
            how: DismissedBy::Resolved,
            reply: None,
        });
        m.set_rows(
            vec![
                row("a", "s1", 10, ItemKind::Question),
                row("b", "s1", 11, ItemKind::Question),
                row("c", "other", 20, ItemKind::Question),
                row("perm", "s1", 15, ItemKind::Permission),
                gone,
            ],
            100,
        );
        m
    }

    fn listed(m: &InboxModal) -> Vec<String> {
        m.entries()
            .iter()
            .map(|e| match e {
                Entry::Heading { label, open, .. } => format!("# {label} ({open})"),
                Entry::Item { row, .. } => m.rows[*row].item.id.clone(),
            })
            .collect()
    }

    #[test]
    fn groups_by_session_with_permissions_first() {
        let mut m = modal();
        assert_eq!(
            listed(&m),
            ["perm", "# q / other (1)", "c", "# p / s1 (2)", "a", "b"]
        );
        m.show_dismissed = true;
        assert_eq!(
            listed(&m),
            [
                "perm",
                "# q / other (1)",
                "c",
                "# p / s1 (2)",
                "gone",
                "a",
                "b"
            ]
        );
        m.show_dismissed = false;
        m.scope = Scope::Session("p".into(), "s1".into());
        assert_eq!(listed(&m), ["perm", "# p / s1 (2)", "a", "b"]);
        assert_eq!(m.title(), "Inbox · 3 open · session p / s1");
        m.scope = Scope::Project("q".into());
        assert_eq!(listed(&m), ["# q / other (1)", "c"]);
        m.scope = Scope::All;
        m.query = "body of b".into();
        assert_eq!(listed(&m), ["# p / s1 (1)", "b"]);
    }

    #[test]
    fn the_selection_follows_its_item_across_rebuilds() {
        let mut m = modal();
        assert!(m.select(&Selected::Item("b".into())));
        let rows = m.rows.clone();
        let mut fewer: Vec<InboxRow> = rows.iter().filter(|r| r.item.id != "a").cloned().collect();
        fewer.push(row("new", "other", 30, ItemKind::Question));
        m.set_rows(fewer, 100);
        assert_eq!(m.selected_row().unwrap().item.id, "b");
        assert!(m.select(&Selected::Heading(GroupKey {
            project: "p".into(),
            session: "s1".into()
        })));
        assert!(m.selected_row().is_none());
        let group: Vec<&str> = m
            .selected_group()
            .iter()
            .map(|r| r.item.id.as_str())
            .collect();
        assert_eq!(group, ["b"]);
        assert_eq!(m.detail(), ["p / s1", "• title b"]);
    }

    #[test]
    fn renders_and_survives_tiny_areas() {
        let mut m = modal();
        m.select(&Selected::Item("a".into()));
        let theme = Theme::default();
        let area = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &theme);
        let shown: String = (0..30)
            .map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
            .collect();
        assert!(shown.contains("Inbox · 4 open"), "{shown}");
        assert!(shown.contains("title perm"));
        assert!(shown.contains("body of a"), "the detail shows the body");
        m.replying = Some("yes".into());
        let mut buf = Buffer::empty(area);
        assert!(m.render(area, &mut buf, &theme).is_some(), "a cursor");
        for (w, h) in [(0, 0), (10, 3), (30, 5), (40, 8)] {
            let area = Rect::new(0, 0, w, h);
            let mut buf = Buffer::empty(area);
            m.render(area, &mut buf, &theme);
        }
        assert_eq!(age(100, 100), "now");
        assert_eq!(age(4000, 100), "1h");
    }
}
