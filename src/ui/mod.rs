pub mod form;
pub mod inbox;
pub mod input;
pub mod modal;
pub mod plugins;
pub mod projects;
pub mod prompt;
pub mod prs;
pub mod received;
pub mod review;

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use std::collections::HashMap;
use std::time::Duration;

use crate::pane::Focus;
use crate::pane::terminal::PtyPaneWidget;
use crate::settings::Theme;
use crate::status::HookEvent;
use crate::store::{LayoutMode, Project};
use crate::ui::projects::{ProjectStatus, ProjectView, SessionInfo, SessionKind};
use crate::{
    App, ClaudeTab, PluginAttach, ProjectSession, Tab, TabSlot, claude_pane_split, compute_layout,
    nested_order, nests_under, widget,
};
use wrk_markdown::MarkdownView;

const WAITING_THRESHOLD: Duration = Duration::from_millis(500);

pub(crate) fn tab_status(tab: &ClaudeTab) -> ProjectStatus {
    if tab.pane.is_none() {
        return ProjectStatus::None;
    }
    // Precise hook state, once any hook has fired for this tab.
    if let Some(event) = tab.status.event {
        return match event {
            HookEvent::Waiting => ProjectStatus::Attention,
            HookEvent::Stopped => ProjectStatus::Waiting,
            HookEvent::Busy => ProjectStatus::Busy,
        };
    }
    // Fallback: idle-time heuristic until the first hook arrives.
    if let Some(p) = &tab.pane {
        if p.idle_for() >= WAITING_THRESHOLD {
            return ProjectStatus::Waiting;
        } else {
            return ProjectStatus::Busy;
        }
    }
    ProjectStatus::None
}

/// The sidebar status a plugin's listing reports for a session.
fn listed_status(status: wrk_plugin::proto::AgentStatus) -> ProjectStatus {
    use wrk_plugin::proto::AgentStatus;
    match status {
        AgentStatus::Busy => ProjectStatus::Busy,
        AgentStatus::Waiting => ProjectStatus::Attention,
        AgentStatus::Idle => ProjectStatus::Waiting,
        AgentStatus::Unknown => ProjectStatus::None,
    }
}

/// A tab's status, falling back for a plugin-listed project's tab without a
/// live pane to what the plugin's listing says.
pub(crate) fn agent_status(project: &Project, tab: &ClaudeTab) -> ProjectStatus {
    match tab_status(tab) {
        ProjectStatus::None => crate::remote::listed_status(project, tab.session_id.as_deref())
            .map_or(ProjectStatus::None, listed_status),
        status => status,
    }
}

/// The markers session rows carry, by (project key, session id).
#[derive(Debug, Clone, Default)]
pub struct SessionMarkers {
    /// The pull requests the session opened.
    pub prs: HashMap<(String, String), crate::prs::PrMarker>,
    /// Its open inbox items.
    pub inbox: HashMap<(String, String), crate::inbox::app::InboxMarker>,
}

/// What the sidebar lists under `project`: its live tabs (each agent with its
/// status) when loaded, else its persisted session list — so a project's
/// sessions are listed, and searchable, before it is opened. `is_active` marks
/// the active project, whose shown tab is highlighted.
pub(crate) fn project_view(
    sessions: &HashMap<String, ProjectSession>,
    project: &Project,
    is_active: bool,
    markers: &SessionMarkers,
) -> ProjectView {
    let pr = |session_id: Option<&String>| {
        session_id.and_then(|id| {
            markers
                .prs
                .get(&(project.name.clone(), id.clone()))
                .copied()
        })
    };
    let inbox = |session_id: Option<&String>| {
        session_id.and_then(|id| {
            markers
                .inbox
                .get(&(project.name.clone(), id.clone()))
                .copied()
        })
    };
    match sessions.get(&project.name) {
        Some(session) => {
            let slots: Vec<TabSlot> = session.tabs.iter().map(crate::tab_slot).collect();
            ProjectView {
                loaded: true,
                sessions: session
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, tab)| SessionInfo {
                        name: tab.name().to_string(),
                        kind: match tab {
                            Tab::Claude(c) => SessionKind::Agent(agent_status(project, c)),
                            Tab::Markdown(_) => SessionKind::Markdown,
                        },
                        active: is_active && i == session.active_tab,
                        pr: match tab {
                            Tab::Claude(c) => pr(c.session_id.as_ref()),
                            Tab::Markdown(_) => None,
                        },
                        inbox: match tab {
                            Tab::Claude(c) => inbox(c.session_id.as_ref()),
                            Tab::Markdown(_) => None,
                        },
                        note: match tab {
                            Tab::Claude(c) => {
                                crate::remote::listed_note(project, c.session_id.as_deref())
                            }
                            Tab::Markdown(_) => None,
                        },
                        nested: nests_under(&slots, slots[i]),
                    })
                    .collect(),
            }
        }
        None => {
            // What opening it will show: its sessions, then the documents
            // still there, each under the session that opened it.
            let mut infos: Vec<(TabSlot, SessionInfo)> = project
                .claude_sessions
                .iter()
                .map(|sr| {
                    let info = SessionInfo {
                        name: sr.name.clone(),
                        kind: SessionKind::Agent(
                            crate::remote::listed_status(project, sr.session_id.as_deref())
                                .map_or(ProjectStatus::None, listed_status),
                        ),
                        active: false,
                        pr: pr(sr.session_id.as_ref()),
                        inbox: inbox(sr.session_id.as_ref()),
                        note: crate::remote::listed_note(project, sr.session_id.as_deref()),
                        nested: false,
                    };
                    (TabSlot::Agent(sr.session_id.as_deref()), info)
                })
                .collect();
            infos.extend(
                project
                    .documents
                    .iter()
                    .filter(|d| d.path.is_file())
                    .map(|d| {
                        let info = SessionInfo {
                            name: crate::document_name(&d.path),
                            kind: SessionKind::Markdown,
                            active: false,
                            pr: None,
                            inbox: None,
                            note: None,
                            nested: false,
                        };
                        (TabSlot::Document(d.session_id.as_deref()), info)
                    }),
            );
            let slots: Vec<TabSlot> = infos.iter().map(|(slot, _)| *slot).collect();
            let mut infos: Vec<Option<SessionInfo>> =
                infos.into_iter().map(|(_, info)| Some(info)).collect();
            ProjectView {
                loaded: false,
                sessions: nested_order(&slots)
                    .into_iter()
                    .filter_map(|i| {
                        let mut info = infos[i].take()?;
                        info.nested = nests_under(&slots, slots[i]);
                        Some(info)
                    })
                    .collect(),
            }
        }
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();

    // The fullscreen image viewer takes over the whole screen when open.
    if app.image_viewer.is_some() {
        draw_image_viewer(frame, app, area);
        return;
    }

    // The fullscreen code-review overlay likewise takes over the screen.
    if app.review.is_some() {
        review::draw_review(frame, app, area);
        return;
    }

    let theme = app.theme;

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(area);
    let body = outer[0];
    let status = outer[1];

    let layout = compute_layout(body, app);

    // The sidebar's rows were rebuilt for this frame by the event loop.
    let mut filter_cursor = None;
    if let Some(sidebar_area) = layout.sidebar {
        app.sidebar.focused = app.focus == Focus::Projects;
        filter_cursor = app.sidebar.render(sidebar_area, frame.buffer_mut(), &theme);
    }

    let shell_placeholder = shell_placeholder(app);

    match app.layout_mode {
        LayoutMode::Split => {
            let focused = app.focus == Focus::Claude;
            draw_primary_pane(frame, layout.claude, focused, app, &theme);
            let shell_focused = app.focus == Focus::Shell;
            let shell_pane = app.active_shell();
            draw_terminal_pane(
                frame,
                layout.shell,
                " shell ",
                shell_focused,
                shell_pane,
                &shell_placeholder,
                &theme,
            );
        }
        LayoutMode::Tabbed => {
            if let Some(strip) = layout.tab_strip {
                draw_tab_strip(frame, strip, app.focus, &theme);
            }
            match app.focus {
                Focus::Shell => {
                    let shell_pane = app.active_shell();
                    draw_terminal_pane(
                        frame,
                        layout.claude,
                        " shell ",
                        true,
                        shell_pane,
                        &shell_placeholder,
                        &theme,
                    );
                }
                _ => draw_primary_pane(frame, layout.claude, true, app, &theme),
            }
        }
    }

    draw_status(frame, status, app);

    if let Some(w) = app.widgets.shown() {
        draw_widget(frame, body, w, app, &theme);
    }
    draw_notification_banner(frame, area, app, &theme);

    if let Some(modal) = &app.modal {
        match modal {
            ModalState::Add(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                frame.set_cursor_position(cursor);
            }
            ModalState::OpenMarkdown(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                frame.set_cursor_position(cursor);
            }
            ModalState::SendFiles(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                frame.set_cursor_position(cursor);
            }
            ModalState::ConfirmDelete(m) => {
                m.render(area, frame.buffer_mut(), &theme);
            }
            ModalState::ConfirmUnload(m) => {
                m.render(area, frame.buffer_mut(), &theme);
            }
            ModalState::ConfirmQuit(m) => {
                m.render(area, frame.buffer_mut(), &theme);
            }
            ModalState::ClaudeTabPicker(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                if m.name_focused {
                    frame.set_cursor_position(cursor);
                }
            }
            ModalState::UrlPicker(m) | ModalState::WidgetPicker(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                frame.set_cursor_position(cursor);
            }
            ModalState::PluginForm(m) => {
                let cursor = m.render(area, frame.buffer_mut(), &theme);
                frame.set_cursor_position(cursor);
            }
            ModalState::Prompt(m) => {
                m.render(area, frame.buffer_mut(), &theme);
            }
            ModalState::PullRequests(m) => {
                if let Some(cursor) = m.render(area, frame.buffer_mut(), &theme) {
                    frame.set_cursor_position(cursor);
                }
            }
            ModalState::ReceivedFiles(m) => {
                if let Some(cursor) = m.render(area, frame.buffer_mut(), &theme) {
                    frame.set_cursor_position(cursor);
                }
            }
            ModalState::Inbox(m) => {
                if let Some(cursor) = m.render(area, frame.buffer_mut(), &theme) {
                    frame.set_cursor_position(cursor);
                }
            }
            ModalState::Plugins(m) => m.render(area, frame.buffer_mut(), &theme),
            ModalState::ContextMenu(m) => m.render(area, frame.buffer_mut(), &theme),
        }
        return;
    }

    // A widget on screen has the keyboard, so the cursor is its program's.
    if let Some(w) = app.widgets.shown() {
        if w.exited.is_none()
            && let Some(pos) =
                crate::pane::terminal::cursor_position(&w.pane, widget::overlay_inner(body))
        {
            frame.set_cursor_position(pos);
        }
        return;
    }

    // Position the cursor inside the focused terminal pane (or the sidebar's
    // filter input). For the primary pane we must account for the tab strip
    // when it shows (sidebar hidden). When the active primary tab is a markdown
    // viewer there's no PTY (and no cursor): `active_claude()` returns `None` in
    // that case, so the cursor is left alone.
    let primary_content_area = {
        let inner = inner_area(layout.claude);
        app.active_primary_split(inner).1
    };
    match app.focus {
        Focus::Projects => {
            if let Some(pos) = filter_cursor {
                frame.set_cursor_position(pos);
            }
        }
        Focus::Claude => {
            if let Some(pane) = app.active_claude() {
                if let Some(pos) =
                    crate::pane::terminal::cursor_position(pane, primary_content_area)
                {
                    frame.set_cursor_position(pos);
                }
            }
        }
        Focus::Shell => {
            if let Some(pane) = app.active_shell() {
                let inner = inner_area(layout.shell);
                if let Some(pos) = crate::pane::terminal::cursor_position(pane, inner) {
                    frame.set_cursor_position(pos);
                }
            }
        }
    }
}

/// Render the fullscreen zoom/pan image viewer over the whole screen: the image
/// fills all but the bottom row, which shows the controls + current zoom.
fn draw_image_viewer(frame: &mut Frame, app: &mut App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(area);
    let (img_area, hint_area) = (rows[0], rows[1]);

    frame.render_widget(Clear, img_area);
    let mut zoom = 1.0;
    {
        let buf = frame.buffer_mut();
        if let (Some(viewer), Some(picker)) = (app.image_viewer.as_mut(), app.picker.as_ref()) {
            viewer.render(img_area, buf, picker);
            zoom = viewer.zoom();
        }
    }
    let hint = format!(
        " image · +/-/wheel zoom ({:.0}%) · hjkl/arrows pan · 0 reset · q/Esc close ",
        zoom * 100.0
    );
    frame.render_widget(
        Paragraph::new(hint).style(Style::default().fg(app.theme.hint)),
        hint_area,
    );
}

/// Renders the primary pane: border + tab strip + the active tab's content
/// (a Claude PTY or a markdown viewer). Takes `&mut App` because the markdown
/// view is a stateful widget needing `&mut` scroll state.
fn draw_primary_pane(frame: &mut Frame, area: Rect, focused: bool, app: &mut App, theme: &Theme) {
    let border_style = Style::default().fg(if focused {
        theme.border_focused
    } else {
        theme.border_unfocused
    });
    let mut block = bordered(theme).title(" claude ").border_style(border_style);
    // An agent that exited leaves its last screen up (drawn below); the border
    // says how it ended and how to bring it back. Left-aligned, so a narrow
    // pane clips the hint rather than the exit status.
    if let Some((tab, exited)) = shown_exited_agent(app) {
        block = block.title_bottom(Line::styled(
            format!(
                " {} {} · reopen the project to restart it ",
                tab.harness.id(),
                exited.how
            ),
            Style::default().fg(theme.error),
        ));
    }
    // The shown session's open inbox items, in the top border, so they stay
    // in sight while you talk to it.
    if let Some(strip) = app.inbox_strip() {
        let room = (area.width as usize).saturating_sub(12);
        if room > 8 {
            block = block.title(Line::styled(
                truncate_to_width(&format!(" {} ", strip.text()), room),
                Style::default().fg(theme.status_attention),
            ));
        }
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    // Snapshot tab geometry/state immutably before any mutable borrow below.
    let (tab_count, active_idx, active_is_md, has_session) = match app.active_session() {
        Some(s) => (
            s.tabs.len(),
            s.active_tab,
            s.current().map(Tab::is_markdown).unwrap_or(false),
            true,
        ),
        None => (0, 0, false, false),
    };
    let (tab_strip_area, content_area) = claude_pane_split(inner, app.tab_strip_shown(tab_count));

    if let Some(strip_area) = tab_strip_area {
        if let Some(s) = app.active_session() {
            draw_primary_tab_strip(frame, strip_area, &s.tabs, active_idx, theme);
        }
    }

    let placeholder = |frame: &mut Frame| {
        let para = Paragraph::new("no project selected — press Enter on a project")
            .style(Style::default().fg(theme.hint));
        frame.render_widget(para, content_area);
    };

    if !has_session {
        placeholder(frame);
    } else if active_is_md {
        // Borrow `picker` and `sessions` as disjoint fields (not via a `&mut
        // self` method) so the image picker stays reachable while the session
        // is mutably borrowed for the stateful markdown widget.
        let picker = app.picker.as_ref();
        let name = app.active_project_name.clone();
        if let Some(s) = name.as_deref().and_then(|n| app.sessions.get_mut(n)) {
            if let Some(Tab::Markdown(md)) = s.tabs.get_mut(active_idx) {
                // Lay tables out to the current pane width (re-renders on resize).
                // On a re-render, rebuild image protocols for the new width.
                if md.ensure_rendered(content_area.width) {
                    if let Some(picker) = picker {
                        md.state
                            .prepare_images(&md.rendered, picker, content_area.width);
                    }
                }
                // Disjoint field borrows: `&md.rendered` and `&mut md.state`.
                frame.render_stateful_widget(
                    MarkdownView::new(&md.rendered),
                    content_area,
                    &mut md.state,
                );
            }
        }
    } else {
        let exited = shown_exited_agent(app).map(|(_, e)| &e.pane);
        match app.active_claude().or(exited) {
            Some(p) => frame.render_widget(PtyPaneWidget(p), content_area),
            // An agent tab exists but its PTY isn't running (spawn failed, or the
            // process exited — e.g. a bad launch command). Say so, rather than the
            // misleading "no project selected".
            None => {
                let project = app.active_project();
                let plugin = project.and_then(|p| p.plugin.as_deref());
                let remote = project.is_some_and(Project::is_remote);
                let msg = app
                    .active_session()
                    .and_then(|s| s.active_claude_tab())
                    .map(|t| agent_placeholder(t, plugin, remote))
                    .unwrap_or_else(|| match project.filter(|p| p.is_remote()) {
                        Some(p) => format!(
                            "{} has no sessions yet. Press Alt+n (or + in the sidebar) to \
                             create one.",
                            p.display_name()
                        ),
                        None => "session not running".to_string(),
                    });
                let para = Paragraph::new(msg)
                    .style(Style::default().fg(theme.hint))
                    .wrap(ratatui::widgets::Wrap { trim: true });
                frame.render_widget(para, content_area);
            }
        }
    }
}

/// Tab strip for a project's primary pane, drawn only while the sidebar (which
/// otherwise lists the sessions) is hidden: Claude tabs show a status dot, a
/// markdown tab shows a document glyph and its filename.
fn draw_primary_tab_strip(
    frame: &mut Frame,
    area: Rect,
    tabs: &[Tab],
    active_idx: usize,
    theme: &Theme,
) {
    if tabs.is_empty() || area.width == 0 {
        return;
    }
    let tab_width = (area.width as usize / tabs.len()).max(1) as u16;
    for (i, tab) in tabs.iter().enumerate() {
        let x = area.x + (i as u16) * tab_width;
        if x >= area.x + area.width {
            break;
        }
        let w = if i + 1 == tabs.len() {
            area.x + area.width - x
        } else {
            tab_width
        };
        let tab_rect = Rect {
            x,
            y: area.y,
            width: w,
            height: 1,
        };
        let (status_char, status_color) = match tab {
            Tab::Claude(c) => {
                let st = tab_status(c);
                let ch = match st {
                    ProjectStatus::Attention => "● ",
                    ProjectStatus::Busy => "· ",
                    ProjectStatus::Waiting => "● ",
                    ProjectStatus::None => "  ",
                };
                let col = match st {
                    ProjectStatus::Attention => theme.status_attention,
                    ProjectStatus::Busy => theme.status_busy,
                    ProjectStatus::Waiting => theme.status_waiting,
                    ProjectStatus::None => theme.hint,
                };
                (ch, col)
            }
            Tab::Markdown(_) => ("▤ ", theme.hint),
        };
        let name = tab.name();
        let style = if i == active_idx {
            Style::default()
                .fg(theme.accent_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(status_color)
        };
        let spans = if i == active_idx {
            Line::from(vec![Span::raw(format!("{status_char}{name}"))])
        } else {
            Line::from(vec![
                Span::styled(status_char.to_string(), Style::default().fg(status_color)),
                Span::styled(name.to_string(), Style::default().fg(theme.hint)),
            ])
        };
        frame.render_widget(
            Paragraph::new(spans)
                .style(style)
                .alignment(ratatui::layout::Alignment::Left),
            tab_rect,
        );
    }
}

fn draw_tab_strip(frame: &mut Frame, area: Rect, focus: Focus, theme: &Theme) {
    let half = area.width / 2;
    let claude_rect = Rect {
        x: area.x,
        y: area.y,
        width: half,
        height: 1,
    };
    let shell_rect = Rect {
        x: area.x + half,
        y: area.y,
        width: area.width - half,
        height: 1,
    };
    let claude_focused = focus == Focus::Claude || focus == Focus::Projects;
    frame.render_widget(tab_label("claude", claude_focused, theme), claude_rect);
    frame.render_widget(tab_label("shell", focus == Focus::Shell, theme), shell_rect);
}

fn tab_label(label: &str, active: bool, theme: &Theme) -> Paragraph<'static> {
    let style = if active {
        Style::default()
            .fg(theme.accent_fg)
            .bg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.hint)
    };
    Paragraph::new(format!(" {label} "))
        .style(style)
        .alignment(ratatui::layout::Alignment::Center)
}

/// The shown agent tab and the terminal it left, when its process has exited
/// and that terminal is kept ([`ClaudeTab::exited`]).
pub(crate) fn shown_exited_agent(app: &App) -> Option<(&ClaudeTab, &crate::ExitedAgent)> {
    let tab = app.active_session()?.active_claude_tab()?;
    if tab.pane.is_some() {
        return None;
    }
    Some((tab, tab.exited.as_ref()?))
}

/// What an agent tab without a running PTY shows: for a plugin tab, where its
/// attach stands; otherwise that the process exited.
pub(crate) fn agent_placeholder(tab: &ClaudeTab, plugin: Option<&str>, remote: bool) -> String {
    let Some(plugin) = plugin else {
        return format!(
            "{} ({}) is not running — its process exited. Check the harness command in \
             settings.toml, then reopen the project (Enter in the sidebar) to restart it.",
            tab.name,
            tab.harness.id()
        );
    };
    match &tab.plugin_attach {
        PluginAttach::Pending => format!("connecting to plugin '{plugin}' for '{}'…", tab.name),
        PluginAttach::Failed(reason) => format!(
            "plugin '{plugin}' failed to attach '{}':\n\n{reason}\n\nReopen the project \
             (Enter in the sidebar) to retry.",
            tab.name
        ),
        // A listed session keeps running where it lives; the pane just isn't
        // attached (detached with Alt+w, or the attach ended).
        PluginAttach::Idle if remote => format!(
            "'{}' isn't attached. It keeps running on {plugin}; press Enter on it in the \
             sidebar to attach.",
            tab.name
        ),
        PluginAttach::Idle => format!(
            "'{}' (plugin '{plugin}') is not running — its session ended. Reopen the \
             project (Enter in the sidebar) to reattach.",
            tab.name
        ),
    }
}

/// What the shell pane shows when it has no PTY.
pub(crate) fn shell_placeholder(app: &App) -> String {
    match (app.active_session(), app.active_project()) {
        (Some(session), Some(project)) if session.shell_pending => format!(
            "starting the shell via plugin '{}'…",
            project.plugin.as_deref().unwrap_or_default()
        ),
        // A listed project's shell is the shown session's own.
        (Some(_), Some(project)) if project.is_remote() => {
            "the shell opens with the session on screen".to_string()
        }
        _ => "no project selected — press Enter on a project".to_string(),
    }
}

fn draw_terminal_pane(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    focused: bool,
    pane: Option<&crate::pane::terminal::PtyPane>,
    placeholder: &str,
    theme: &Theme,
) {
    let border_style = Style::default().fg(if focused {
        theme.border_focused
    } else {
        theme.border_unfocused
    });
    let block = bordered(theme).title(title).border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    match pane {
        Some(p) => {
            frame.render_widget(PtyPaneWidget(p), inner);
        }
        None => {
            let para = Paragraph::new(placeholder).style(Style::default().fg(theme.hint));
            frame.render_widget(para, inner);
        }
    }
}

/// The widget overlay: its program's terminal in a box floating over the
/// body, titled with the widget (and project), the hide key on the right. A
/// failed run keeps its last output up with the exit status instead.
fn draw_widget(
    frame: &mut Frame,
    body: Rect,
    w: &crate::widget::WidgetInstance,
    app: &App,
    theme: &Theme,
) {
    let rect = widget::overlay_rect(body);
    frame.render_widget(Clear, rect);
    let (hint, color) = match &w.exited {
        Some(why) => (format!(" {why} · any key closes "), theme.error),
        None => (
            format!(
                " {} hide ",
                app.keymap.display(crate::keymap::GlobalAction::Widgets)
            ),
            theme.border_focused,
        ),
    };
    let block = bordered(theme)
        .border_style(Style::default().fg(color))
        .title(format!(" {} ", app.widget_title(&w.key)))
        .title(Line::from(hint).right_aligned());
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    frame.render_widget(PtyPaneWidget(&w.pane), inner);
}

/// The newest notification, across the top row (over the pane borders, so
/// nothing below moves): its text on the left; on the right how many more are
/// queued, the open/clear keys, and a ✕ that dismisses it on click.
fn draw_notification_banner(frame: &mut Frame, area: Rect, app: &App, theme: &Theme) {
    let Some(n) = app.notifications.newest() else {
        return;
    };
    let row = Rect { height: 1, ..area };
    let width = row.width as usize;
    let more = app.notifications.len() - 1;
    let keys = &app.keymap;
    let right = format!(
        " {}{} open · {} clear ✕ ",
        if more > 0 {
            format!("+{more} · ")
        } else {
            String::new()
        },
        keys.display(crate::keymap::GlobalAction::OpenNotification),
        keys.display(crate::keymap::GlobalAction::ClearNotification),
    );
    // On a narrow screen the message keeps the room; the keys go first.
    let right = if cell_width(&right) + 12 > width {
        " ✕ ".to_string()
    } else {
        right
    };
    let room = width.saturating_sub(cell_width(&right));
    let left = truncate_to_width(&format!(" ● {}", n.text()), room);
    let pad = room.saturating_sub(cell_width(&left));
    let style = Style::default().bg(theme.accent).fg(theme.accent_fg);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(left, style.add_modifier(Modifier::BOLD)),
            Span::styled(" ".repeat(pad), style),
            Span::styled(right, style),
        ])),
        row,
    );
}

fn inner_area(area: Rect) -> Rect {
    Block::default().borders(Borders::ALL).inner(area)
}

/// The trailing message on the status line. The hint carries several tiers
/// (longest first) so it can collapse to fit a narrow window; errors and info
/// are single strings that truncate with an ellipsis instead of collapsing.
enum StatusMsg {
    Error(String),
    Info(String),
    Hint(Vec<String>),
}

/// Everything the status line renders, independent of `App` so the fitting
/// logic ([`compose_status`]) is unit-testable.
struct StatusView<'a> {
    project: &'a str,
    focus_label: &'a str,
    session_count: usize,
    layout_label: &'a str,
    passthrough: bool,
    select: bool,
    /// Open inbox items (a chip while there are any).
    inbox: usize,
    msg: StatusMsg,
}

fn draw_status(frame: &mut Frame, area: Rect, app: &App) {
    let project = app
        .active_project()
        .map(Project::display_name)
        .unwrap_or("—");
    let focus_label = match app.focus {
        Focus::Projects => "projects",
        Focus::Claude => "claude",
        Focus::Shell => "shell",
    };
    let layout_label = match app.layout_mode {
        LayoutMode::Split => "split",
        LayoutMode::Tabbed => "tabs",
    };
    let msg = if let Some(err) = &app.error {
        StatusMsg::Error(format!("error: {err}"))
    } else if let Some(info) = &app.info {
        // Transient feedback like "copied N chars" — no prefix, hint-colored
        // so it reads as status rather than an alert. Cleared on the next
        // key or mouse event.
        StatusMsg::Info(info.clone())
    } else {
        StatusMsg::Hint(hint_tiers(app))
    };
    let view = StatusView {
        project,
        focus_label,
        session_count: app.sessions.len(),
        layout_label,
        passthrough: app.shell_passthrough,
        select: app.select_mode,
        inbox: app.inbox_open_count(),
        msg,
    };
    let spans = compose_status(&app.theme, &view, area.width as usize);
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// Fit the status line to `width`, dropping the lowest-priority pieces first so
/// the essentials always stay visible. Priority, high to low: the project chip
/// and any active `[passthru]`/`[select]` warning chips (never dropped); then a
/// message (the hint collapses through its tiers, an error/info truncates with
/// `…`); then the `[focus]` and `(N live · layout)` context chips, which are
/// dropped first when space runs low.
fn compose_status(theme: &Theme, v: &StatusView, width: usize) -> Vec<Span<'static>> {
    let project_chip = format!(" {} ", v.project);
    let focus_chip = format!("[{}] ", v.focus_label);
    let live_chip = format!("({} live · {}) ", v.session_count, v.layout_label);
    const GAP: &str = " "; // separator after the colored project chip

    let (tiers, msg_style): (Vec<String>, Style) = match &v.msg {
        StatusMsg::Error(e) => (vec![e.clone()], Style::default().fg(theme.error)),
        StatusMsg::Info(i) => (vec![i.clone()], Style::default().fg(theme.info)),
        StatusMsg::Hint(t) => (t.clone(), Style::default().fg(theme.hint)),
    };
    // Reserve room for at least the shortest message tier when deciding whether
    // the optional context chips fit.
    let min_msg_w = tiers.last().map(|t| cell_width(t)).unwrap_or(0);

    // Mandatory: project chip + gap + any active warning chips.
    let mut mandatory = cell_width(&project_chip) + cell_width(GAP);
    if v.passthrough {
        mandatory += cell_width("[passthru] ");
    }
    if v.select {
        mandatory += cell_width("[select] ");
    }
    let inbox_chip = format!("[inbox {}] ", v.inbox);
    if v.inbox > 0 {
        mandatory += cell_width(&inbox_chip);
    }

    // Optional context, added only if the shortest message still fits after.
    let mut opt_budget = width.saturating_sub(mandatory).saturating_sub(min_msg_w);
    let show_focus = cell_width(&focus_chip) <= opt_budget;
    if show_focus {
        opt_budget -= cell_width(&focus_chip);
    }
    let show_live = cell_width(&live_chip) <= opt_budget;

    // Whatever remains after the mandatory + shown context goes to the message.
    let mut consumed = mandatory;
    if show_focus {
        consumed += cell_width(&focus_chip);
    }
    if show_live {
        consumed += cell_width(&live_chip);
    }
    let message = choose_message(&tiers, width.saturating_sub(consumed));

    // Assemble in visual order.
    let mut spans: Vec<Span<'static>> = vec![
        Span::styled(
            project_chip,
            Style::default().fg(theme.accent_fg).bg(theme.accent),
        ),
        Span::raw(GAP),
    ];
    if show_focus {
        spans.push(Span::styled(
            focus_chip,
            Style::default().fg(theme.focus_indicator),
        ));
    }
    if show_live {
        spans.push(Span::styled(live_chip, Style::default().fg(theme.hint)));
    }
    if v.passthrough {
        // Reverse-video the passthrough chip so it stands out — a reminder that
        // wrk's normal Alt+… shortcuts won't fire while focus is on the shell
        // pane. Reuses theme slots so users who recolor `error` get a matching
        // chip background.
        spans.push(Span::styled(
            "[passthru] ",
            Style::default()
                .fg(theme.accent_fg)
                .bg(theme.error)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if v.select {
        spans.push(Span::styled(
            "[select] ",
            Style::default()
                .fg(theme.accent_fg)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if v.inbox > 0 {
        spans.push(Span::styled(
            inbox_chip,
            Style::default()
                .fg(theme.status_attention)
                .add_modifier(Modifier::BOLD),
        ));
    }
    if !message.is_empty() {
        spans.push(Span::styled(message, msg_style));
    }
    spans
}

/// Pick the widest message tier that fits in `budget`; if even the shortest
/// overflows, truncate it with an ellipsis.
fn choose_message(tiers: &[String], budget: usize) -> String {
    for t in tiers {
        if cell_width(t) <= budget {
            return t.clone();
        }
    }
    match tiers.last() {
        Some(t) => truncate_to_width(t, budget),
        None => String::new(),
    }
}

/// A box with a border on every side, in the theme's line style (rounded by
/// default). Every bordered pane and dialog starts from this so they match.
pub(crate) fn bordered<'a>(theme: &Theme) -> Block<'a> {
    Block::bordered().border_type(theme.border_type)
}

/// Display width of `s` in terminal cells (accounts for wide/zero-width chars).
pub(crate) fn cell_width(s: &str) -> usize {
    Span::raw(s).width()
}

/// Truncate `s` to at most `max` cells, appending `…` when it had to cut.
pub(crate) fn truncate_to_width(s: &str, max: usize) -> String {
    if cell_width(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let budget = max - 1; // leave a cell for the ellipsis
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let mut buf = [0u8; 4];
        let cw = cell_width(ch.encode_utf8(&mut buf));
        if used + cw > budget {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Focus-specific hint tiers from the live keymap (longest first), so the
/// status line can shed detail as the window narrows while staying in sync with
/// any user key overrides. Hard-coded projects-pane keys (`+`, `d`, `u`, `r`,
/// `/`, `↑`/`↓`, `Enter`) aren't configurable yet, so they're spliced literally.
pub(crate) fn hint_tiers(app: &App) -> Vec<String> {
    let km = &app.keymap;
    use crate::keymap::GlobalAction as A;
    if app.select_mode {
        return vec![
            format!(
                "select: drag to highlight, release to copy, Esc/{toggle} cancel",
                toggle = km.display(A::EnterSelectMode),
            ),
            "select: Esc cancel".to_string(),
        ];
    }
    if app.shell_passthrough && app.focus == Focus::Shell {
        let toggle = km.display(A::ToggleShellPassthrough);
        return vec![
            format!("{toggle} exit passthrough  (all other keys → shell)"),
            format!("{toggle} exit passthrough"),
        ];
    }
    let quit = km.display(A::Quit);
    let layout = km.display(A::ToggleLayout);
    match app.focus {
        Focus::Projects => {
            let sidebar = km.display(A::ToggleSidebar);
            let shrink = km.display(A::ShrinkClaude);
            let grow = km.display(A::GrowClaude);
            vec![
                format!(
                    "↑/↓ Enter/dbl-click  +/d/u/r  m/right-click menu  / filter  {sidebar} sidebar  \
                     {layout} layout  {shrink}/{grow} resize  {quit} quit"
                ),
                format!("↑/↓ Enter  +/d/u/r  {sidebar} sidebar  {layout} layout  {quit} quit"),
                format!("↑/↓ Enter  {quit} quit"),
                format!("{quit} quit"),
            ]
        }
        _ => {
            let fp = km.display(A::FocusProjects);
            let fc = km.display(A::FocusClaude);
            let fs = km.display(A::FocusShell);
            let new = km.display(A::NewClaudeTab);
            let md = km.display(A::OpenMarkdown);
            let close = km.display(A::CloseClaudeTab);
            let prev = km.display(A::PrevClaudeTab);
            let next = km.display(A::NextClaudeTab);
            let passthru = km.display(A::ToggleShellPassthrough);
            vec![
                format!(
                    "{fp}/{fc}/{fs} panes  {new} new-claude  {md} markdown  {close} close  \
                     {prev}/{next} tabs  {layout} layout  {passthru} passthru  {quit} quit"
                ),
                format!(
                    "{fp}/{fc}/{fs} panes  {new} new  {prev}/{next} tabs  {layout} layout  {quit} quit"
                ),
                format!("{fp}/{fc}/{fs} panes  {quit} quit"),
                format!("{quit} quit"),
            ]
        }
    }
}

#[derive(Debug)]
pub enum ModalState {
    Add(modal::AddProjectModal),
    OpenMarkdown(modal::OpenMarkdownModal),
    ConfirmDelete(modal::ConfirmDeleteModal),
    ConfirmUnload(modal::ConfirmUnloadModal),
    ConfirmQuit(modal::ConfirmQuitModal),
    ClaudeTabPicker(modal::ClaudeTabPickerModal),
    UrlPicker(modal::UrlPickerModal),
    /// Choosing a widget to summon (the URL picker's list, retitled).
    WidgetPicker(modal::UrlPickerModal),
    PluginForm(form::PluginFormModal),
    /// A yes/no question: a pane's process asking the user (`wrk confirm`), or
    /// wrk asking about files to receive or send.
    Prompt(prompt::PromptModal),
    /// Picking local files to send into a plugin pane's session.
    SendFiles(modal::SendFilesModal),
    /// The list of pull requests sessions opened (`Alt+g`).
    PullRequests(prs::PrListModal),
    /// The list of files sessions sent here (`Alt+j`).
    ReceivedFiles(received::ReceivedListModal),
    /// The list of plugin daemons (`Alt+k`).
    Plugins(plugins::PluginListModal),
    /// What sessions need from the user (`Alt+i`).
    Inbox(inbox::InboxModal),
    /// A context menu (a right-click, or `m` in the sidebar).
    ContextMenu(crate::menu::ContextMenu),
}

impl ModalState {
    /// Whether the dialog's keyboard focus is on one of its text fields.
    pub fn text_field_focused(&self) -> bool {
        match self {
            ModalState::Add(m) => m.focus != modal::AddField::Provider,
            ModalState::OpenMarkdown(_)
            | ModalState::SendFiles(_)
            | ModalState::UrlPicker(_)
            | ModalState::WidgetPicker(_) => true,
            ModalState::ClaudeTabPicker(m) => m.name_focused,
            ModalState::PluginForm(m) => m.text_focused(),
            ModalState::PullRequests(m) => m.filtering,
            ModalState::ReceivedFiles(m) => m.filtering,
            ModalState::Inbox(m) => m.filtering || m.replying.is_some(),
            ModalState::ConfirmDelete(_)
            | ModalState::ConfirmUnload(_)
            | ModalState::ConfirmQuit(_)
            | ModalState::Prompt(_)
            | ModalState::Plugins(_)
            | ModalState::ContextMenu(_) => false,
        }
    }

    /// A left click at (`col`, `row`): when it's on one of the dialog's text
    /// fields (as last drawn), focus that field and put its cursor under the
    /// pointer. Says whether it was.
    pub fn click_field(&mut self, col: u16, row: u16) -> bool {
        match self {
            ModalState::Add(m) => {
                if m.path_input.click(col, row) {
                    m.focus = modal::AddField::Path;
                } else if m.name_input.click(col, row) {
                    m.focus = modal::AddField::Name;
                } else {
                    return false;
                }
                true
            }
            ModalState::OpenMarkdown(m) => m.path_input.click(col, row),
            ModalState::SendFiles(m) => m.path_input.click(col, row),
            ModalState::ClaudeTabPicker(m) => {
                let hit = m.tab_name.click(col, row);
                if hit {
                    m.name_focused = true;
                }
                hit
            }
            ModalState::UrlPicker(m) | ModalState::WidgetPicker(m) => m.query.click(col, row),
            ModalState::PluginForm(m) => m.click_field(col, row),
            ModalState::ReceivedFiles(m) => {
                let hit = m.query.click(col, row);
                if hit {
                    m.filtering = true;
                }
                hit
            }
            ModalState::PullRequests(m) => {
                let hit = m.query.click(col, row);
                if hit {
                    m.filtering = true;
                }
                hit
            }
            ModalState::Inbox(m) => {
                if m.replying.as_mut().is_some_and(|r| r.click(col, row)) {
                    return true;
                }
                let hit = m.query.click(col, row);
                if hit {
                    m.filtering = true;
                }
                hit
            }
            ModalState::ConfirmDelete(_)
            | ModalState::ConfirmUnload(_)
            | ModalState::ConfirmQuit(_)
            | ModalState::Prompt(_)
            | ModalState::Plugins(_)
            | ModalState::ContextMenu(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Theme;

    fn hint(tiers: &[&str]) -> StatusMsg {
        StatusMsg::Hint(tiers.iter().map(|s| s.to_string()).collect())
    }

    fn text_of(spans: &[Span<'static>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn wide_status_shows_all_context_and_the_full_hint() {
        let theme = Theme::default();
        let v = StatusView {
            project: "proj",
            focus_label: "claude",
            session_count: 3,
            layout_label: "split",
            passthrough: false,
            select: false,
            inbox: 0,
            msg: hint(&["FULL panes tabs layout quit", "MED tabs quit", "quit"]),
        };
        let spans = compose_status(&theme, &v, 200);
        assert!(Line::from(spans.clone()).width() <= 200);
        let text = text_of(&spans);
        assert!(text.contains(" proj "));
        assert!(text.contains("[claude]"));
        assert!(text.contains("(3 live · split)"));
        assert!(text.contains("FULL panes tabs layout quit"));
    }

    #[test]
    fn narrow_status_drops_context_first_but_keeps_project_and_a_hint() {
        let theme = Theme::default();
        let v = StatusView {
            project: "proj",
            focus_label: "claude",
            session_count: 3,
            layout_label: "split",
            passthrough: false,
            select: false,
            inbox: 0,
            msg: hint(&[
                "FULL hint that is definitely too wide",
                "panes quit",
                "quit",
            ]),
        };
        let width = 24;
        let spans = compose_status(&theme, &v, width);
        assert!(Line::from(spans.clone()).width() <= width);
        let text = text_of(&spans);
        assert!(text.contains("proj"), "project chip must survive");
        assert!(!text.contains("live"), "context chip should drop first");
        // A shorter hint tier still shows rather than nothing.
        assert!(text.contains("quit"));
    }

    #[test]
    fn warning_chips_survive_when_the_hint_collapses() {
        let theme = Theme::default();
        let v = StatusView {
            project: "proj",
            focus_label: "shell",
            session_count: 2,
            layout_label: "tabs",
            passthrough: true,
            select: true,
            inbox: 0,
            msg: hint(&["a long hint that will not fit here", "quit"]),
        };
        let width = 40;
        let spans = compose_status(&theme, &v, width);
        assert!(Line::from(spans.clone()).width() <= width);
        let text = text_of(&spans);
        assert!(text.contains("[passthru]"));
        assert!(text.contains("[select]"));
    }

    #[test]
    fn very_narrow_truncates_an_error_with_an_ellipsis() {
        let theme = Theme::default();
        let v = StatusView {
            project: "p",
            focus_label: "claude",
            session_count: 1,
            layout_label: "split",
            passthrough: false,
            select: false,
            inbox: 0,
            msg: StatusMsg::Error("error: something went badly wrong here".into()),
        };
        let width = 20;
        let spans = compose_status(&theme, &v, width);
        assert!(Line::from(spans.clone()).width() <= width);
        assert!(text_of(&spans).contains('…'));
    }

    #[test]
    fn truncate_to_width_respects_the_cell_budget() {
        assert_eq!(truncate_to_width("hello", 10), "hello");
        let t = truncate_to_width("hello world", 5);
        assert!(cell_width(&t) <= 5);
        assert!(t.ends_with('…'));
        assert_eq!(truncate_to_width("x", 0), "");
    }
}

#[cfg(test)]
mod render_check {
    use super::*;
    use crate::settings::Theme;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::{Paragraph, Widget};

    /// Drive the real `Paragraph` widget path across a range of widths. Once the
    /// window is wide enough to hold the mandatory project chip the composed line
    /// fits exactly (nothing silently clipped); below that the chip alone can't
    /// fit, so we only require that rendering never panics.
    #[test]
    fn renders_within_bounds_at_every_width() {
        let theme = Theme::default();
        let tiers = vec![
            "Alt+1/2/3 panes  Alt+n new-claude  Alt+m markdown  Alt+w close  \
             Alt+</Alt+> tabs  Alt+t layout  F12 passthru  Alt+q quit"
                .to_string(),
            "Alt+1/2/3 panes  Alt+n new  Alt+</Alt+> tabs  Alt+t layout  Alt+q quit".to_string(),
            "Alt+1/2/3 panes  Alt+q quit".to_string(),
            "Alt+q quit".to_string(),
        ];
        for width in [200u16, 120, 80, 60, 40, 30, 20, 12, 6, 1] {
            let v = StatusView {
                project: "wrk",
                focus_label: "claude",
                session_count: 3,
                layout_label: "split",
                passthrough: false,
                select: false,
                inbox: 0,
                msg: StatusMsg::Hint(tiers.clone()),
            };
            let line = Line::from(compose_status(&theme, &v, width as usize));
            // " wrk " + separator = 6 cells; at or above that the line must fit.
            if width >= 6 {
                assert!(
                    line.width() <= width as usize,
                    "w={width} line={}",
                    line.width()
                );
            }
            let area = Rect::new(0, 0, width, 1);
            let mut buf = Buffer::empty(area);
            Paragraph::new(line).render(area, &mut buf);
        }
    }
}
