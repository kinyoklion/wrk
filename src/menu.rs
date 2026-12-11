//! Context menus: what can be done to the thing under the pointer.
//!
//! The core builds a menu for a [`MenuTarget`] (a sidebar heading, project or
//! session, a tab, or a pane) from the same state and operations the keyboard
//! uses, and runs the chosen [`MenuCommand`]. Both frontends share it: the GUI
//! opens one on a right-click anywhere and draws it as a popover at the
//! pointer; the TUI opens one on a right-click in the sidebar, or `m` there,
//! and draws it as a small box beside the row. Keys (↑/↓, Enter, Esc) go
//! through the TUI's modal handler in both.
//!
//! A plugin adds its own items with the `actions` capability: the
//! [`PluginAction`]s its listing attaches to its group, projects and sessions.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget};
use wrk_plugin::proto::PluginAction;

use crate::keymap::GlobalAction;
use crate::pane::Focus;
use crate::settings::Theme;
use crate::ui::ModalState;
use crate::ui::form::PluginFormModal;
use crate::ui::modal::{ConfirmDeleteModal, ConfirmUnloadModal};
use crate::ui::projects::{RowKey, SidebarGroup};
use crate::ui::{bordered, cell_width, truncate_to_width};
use crate::{App, LayoutMode, Tab, plugin};

/// What a context menu is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuTarget {
    /// A sidebar group's heading, by group id ([`SidebarGroup::LOCAL`] for
    /// the projects in `projects.toml`, else the listing plugin's name).
    Group(String),
    /// A project, by key.
    Project(String),
    /// Tab `usize` of a project (a sidebar session row, or a tab chip).
    Session(String, usize),
    /// The shown project's agent (`Focus::Claude`) or shell pane.
    Pane(Focus),
}

/// What a menu item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuCommand {
    /// Open the project, or show the tab.
    Open,
    /// The new-tab picker (or a listed project's creation form) in the
    /// target's project, which is opened first.
    NewTab,
    /// The add-project dialog.
    AddProject,
    /// Plugin `plugin`'s creation form, from listed project `project`.
    Create {
        plugin: String,
        project: Option<String>,
    },
    /// Open a markdown file as a tab in the target's project.
    OpenDocument,
    /// Close the tab (the shown one, for a pane).
    CloseTab,
    /// Remove the project or session (asks first), as `d` in the sidebar.
    Remove,
    /// Unload the project (asks first), as `u` in the sidebar.
    Unload,
    /// Re-read `projects.toml` and ask every listing plugin again.
    Refresh,
    /// Split ↔ Tabbed.
    ToggleLayout,
    /// The send-files dialog for the pane.
    SendFiles,
    /// The pane's link picker.
    OpenLink,
    /// Shell passthrough on or off.
    Passthrough,
    /// The pull-request list.
    PullRequests,
    /// The received files list.
    ReceivedFiles,
    /// The inbox, limited to a project or session (or everything).
    Inbox(crate::ui::inbox::Scope),
    /// The plugin list (their daemons).
    Plugins,
    /// Restart plugin `0`'s daemon.
    RestartPlugin(String),
    /// Run a plugin's action on what it was listed on.
    Plugin {
        plugin: String,
        action: PluginAction,
        project: Option<String>,
        session_id: Option<String>,
    },
    /// Something only a frontend can do (the GUI's terminal Copy, Paste,
    /// Select all): [`App::run_menu_command`] hands it back.
    Frontend(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    /// The key that does the same, shown dimmed on the right.
    pub hint: Option<String>,
    pub command: MenuCommand,
    /// A rule above it: the start of a new section.
    pub separated: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, command: MenuCommand) -> Self {
        Self {
            label: label.into(),
            hint: None,
            command,
            separated: false,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        let hint = hint.into();
        self.hint = (!hint.is_empty()).then_some(hint);
        self
    }

    pub fn separated(mut self) -> Self {
        self.separated = true;
        self
    }
}

/// An open context menu.
#[derive(Debug, Clone)]
pub struct ContextMenu {
    pub target: MenuTarget,
    pub items: Vec<MenuItem>,
    pub selected: usize,
    /// The TUI cell it opens beside (`None`: centred). The GUI keeps its own
    /// pixel anchor.
    pub anchor: Option<Position>,
    /// The item chosen (Enter), for the key handler to run once the modal's
    /// borrow ends.
    pub chosen: Option<MenuCommand>,
}

impl ContextMenu {
    pub fn new(target: MenuTarget, items: Vec<MenuItem>, anchor: Option<Position>) -> Self {
        Self {
            target,
            items,
            selected: 0,
            anchor,
            chosen: None,
        }
    }

    pub fn select_next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + self.items.len() - 1) % self.items.len();
        }
    }

    /// A key while the menu is up. Returns `true` when it closes (Esc, or an
    /// item chosen: then `chosen` is set).
    pub fn key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return true,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.select_next(),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => self.select_prev(),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.items.len().saturating_sub(1),
            KeyCode::Enter | KeyCode::Char(' ') => {
                self.chosen = self.items.get(self.selected).map(|i| i.command.clone());
                return true;
            }
            _ => {}
        }
        false
    }

    /// The box it's drawn in: beside `anchor` (kept on screen), else centred.
    pub fn rect(&self, area: Rect) -> Rect {
        let label_w = self
            .items
            .iter()
            .map(|i| cell_width(&i.label) + i.hint.as_deref().map_or(0, |h| cell_width(h) + 3))
            .max()
            .unwrap_or(0);
        let width = (label_w as u16 + 4).clamp(16, area.width.max(1));
        let rules = self.items.iter().skip(1).filter(|i| i.separated).count();
        let height = (self.items.len() + rules + 2) as u16;
        let height = height.min(area.height.max(1));
        let (x, y) = match self.anchor {
            Some(p) => (p.x, p.y),
            None => (
                area.x + area.width.saturating_sub(width) / 2,
                area.y + area.height.saturating_sub(height) / 2,
            ),
        };
        let x = x.min(area.right().saturating_sub(width)).max(area.x);
        let y = y.min(area.bottom().saturating_sub(height)).max(area.y);
        Rect::new(x, y, width, height)
    }

    /// Draw it (the TUI).
    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        let rect = self.rect(area);
        Clear.render(rect, buf);
        let block = bordered(theme).border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(rect);
        block.render(rect, buf);
        let width = inner.width as usize;
        let mut y = inner.y;
        for (i, item) in self.items.iter().enumerate() {
            if y >= inner.bottom() {
                break;
            }
            if item.separated && i > 0 {
                Paragraph::new("─".repeat(width))
                    .style(Style::default().fg(theme.hint))
                    .render(Rect::new(inner.x, y, inner.width, 1), buf);
                y += 1;
                if y >= inner.bottom() {
                    break;
                }
            }
            let selected = i == self.selected;
            let hint = item.hint.clone().unwrap_or_default();
            let room = width.saturating_sub(cell_width(&hint) + 2);
            let label = truncate_to_width(&item.label, room);
            let gap = width.saturating_sub(1 + cell_width(&label) + cell_width(&hint) + 1);
            let style = if selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let line = Line::from(vec![
                Span::styled(format!(" {label}{}", " ".repeat(gap)), style),
                Span::styled(
                    format!("{hint} "),
                    if selected {
                        style
                    } else {
                        Style::default().fg(theme.hint)
                    },
                ),
            ]);
            Paragraph::new(line).render(Rect::new(inner.x, y, inner.width, 1), buf);
            y += 1;
        }
    }

    /// The item at TUI cell (`x`, `y`), as last drawn in `area`.
    pub fn item_at(&self, area: Rect, x: u16, y: u16) -> Option<usize> {
        let rect = self.rect(area);
        if x <= rect.x || x + 1 >= rect.right() || y <= rect.y || y + 1 >= rect.bottom() {
            return None;
        }
        let mut row = rect.y + 1;
        for (i, item) in self.items.iter().enumerate() {
            if item.separated && i > 0 {
                row += 1;
            }
            if row == y {
                return Some(i);
            }
            row += 1;
        }
        None
    }

    /// Whether TUI cell (`x`, `y`) is inside the menu's box.
    pub fn contains(&self, area: Rect, x: u16, y: u16) -> bool {
        let r = self.rect(area);
        x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
    }
}

impl App {
    fn key_hint(&self, action: GlobalAction) -> String {
        self.keymap.display(action)
    }

    /// The menu for `target`: wrk's own items, then the plugin's actions.
    /// Empty when there's nothing to offer (an unknown project, say).
    pub fn context_menu(&self, target: &MenuTarget) -> Vec<MenuItem> {
        let mut items = Vec::new();
        match target {
            MenuTarget::Group(id) if id == SidebarGroup::LOCAL => {
                items.push(MenuItem::new("Add project…", MenuCommand::AddProject).hint("+"));
                items.push(MenuItem::new("Refresh", MenuCommand::Refresh).hint("r"));
            }
            MenuTarget::Group(plugin) => {
                let Some(group) = self.remote.group(plugin) else {
                    return items;
                };
                if group.can_create {
                    items.push(
                        MenuItem::new(
                            format!("New in {}…", group.label),
                            MenuCommand::Create {
                                plugin: plugin.clone(),
                                project: None,
                            },
                        )
                        .hint("+"),
                    );
                }
                self.push_plugin_actions(&mut items, plugin, group.heading_actions(), None, None);
                items.push(
                    MenuItem::new("Refresh", MenuCommand::Refresh)
                        .hint("r")
                        .separated(),
                );
                items.push(MenuItem::new(
                    "Restart plugin",
                    MenuCommand::RestartPlugin(plugin.clone()),
                ));
            }
            MenuTarget::Project(key) => {
                let Some(project) = self.project(key) else {
                    return items;
                };
                let loaded = self.sessions.contains_key(key);
                let shown = self.active_project_name.as_deref() == Some(key.as_str());
                if !shown {
                    items.push(MenuItem::new("Open", MenuCommand::Open).hint("Enter"));
                }
                items.push(
                    MenuItem::new("New session…", MenuCommand::NewTab)
                        .hint(self.key_hint(GlobalAction::NewClaudeTab)),
                );
                items.push(
                    MenuItem::new("Open document…", MenuCommand::OpenDocument)
                        .hint(self.key_hint(GlobalAction::OpenMarkdown)),
                );
                let open = self.inbox_open_in(key, None);
                if open > 0 {
                    items.push(MenuItem::new(
                        format!("Inbox ({open})"),
                        MenuCommand::Inbox(crate::ui::inbox::Scope::Project(key.clone())),
                    ));
                }
                if let Some(meta) = &project.remote {
                    self.push_plugin_actions(
                        &mut items,
                        &meta.plugin,
                        &meta.actions,
                        Some(key),
                        None,
                    );
                }
                let mut tail = Vec::new();
                // A listed project's plugin is restarted from its group heading.
                if let (Some(plugin), None) = (&project.plugin, &project.remote) {
                    tail.push(MenuItem::new(
                        "Restart plugin",
                        MenuCommand::RestartPlugin(plugin.clone()),
                    ));
                }
                if loaded {
                    tail.push(MenuItem::new("Unload", MenuCommand::Unload).hint("u"));
                }
                let removable = match &project.remote {
                    None => true,
                    Some(meta) => self
                        .remote
                        .group(&meta.plugin)
                        .is_some_and(|g| g.can_remove),
                };
                if removable {
                    tail.push(MenuItem::new("Remove…", MenuCommand::Remove).hint("d"));
                }
                if let Some(first) = tail.first_mut() {
                    first.separated = true;
                }
                items.extend(tail);
            }
            MenuTarget::Session(key, tab) => {
                let Some(project) = self.project(key) else {
                    return items;
                };
                let session = self.sessions.get(key);
                let shown = self.active_project_name.as_deref() == Some(key.as_str())
                    && session.is_some_and(|s| s.active_tab == *tab);
                let is_document = session
                    .and_then(|s| s.tabs.get(*tab))
                    .is_some_and(|t| matches!(t, Tab::Markdown(_)));
                if !shown {
                    items.push(MenuItem::new("Show", MenuCommand::Open).hint("Enter"));
                }
                items.push(
                    MenuItem::new("New session…", MenuCommand::NewTab)
                        .hint(self.key_hint(GlobalAction::NewClaudeTab)),
                );
                let session_id = self.session_id_at(key, *tab);
                if let Some(id) = &session_id {
                    let open = self.inbox_open_in(key, Some(id));
                    if open > 0 {
                        items.push(MenuItem::new(
                            format!("Inbox ({open})"),
                            MenuCommand::Inbox(crate::ui::inbox::Scope::Session(
                                key.clone(),
                                id.clone(),
                            )),
                        ));
                    }
                }
                if let (Some(meta), Some(id)) = (&project.remote, &session_id) {
                    let actions = meta
                        .sessions
                        .iter()
                        .find(|s| &s.id == id)
                        .map(|s| s.actions.as_slice())
                        .unwrap_or_default();
                    self.push_plugin_actions(
                        &mut items,
                        &meta.plugin,
                        actions,
                        Some(key),
                        Some(id),
                    );
                }
                let mut tail = Vec::new();
                if session.is_some_and(|s| *tab < s.tabs.len()) {
                    tail.push(
                        MenuItem::new("Close tab", MenuCommand::CloseTab)
                            .hint(self.key_hint(GlobalAction::CloseClaudeTab)),
                    );
                }
                let removable = project.remote.as_ref().is_some_and(|meta| {
                    !is_document
                        && self
                            .remote
                            .group(&meta.plugin)
                            .is_some_and(|g| g.can_remove)
                });
                if removable {
                    tail.push(MenuItem::new("Remove…", MenuCommand::Remove).hint("d"));
                }
                if let Some(first) = tail.first_mut() {
                    first.separated = true;
                }
                items.extend(tail);
            }
            MenuTarget::Pane(focus) => {
                let Some(key) = self.active_project_name.clone() else {
                    return items;
                };
                let Some(project) = self.project(&key) else {
                    return items;
                };
                let agent = *focus != Focus::Shell;
                if agent {
                    items.push(
                        MenuItem::new("New session…", MenuCommand::NewTab)
                            .hint(self.key_hint(GlobalAction::NewClaudeTab)),
                    );
                    if self.active_session().is_some_and(|s| !s.tabs.is_empty()) {
                        items.push(
                            MenuItem::new("Close tab", MenuCommand::CloseTab)
                                .hint(self.key_hint(GlobalAction::CloseClaudeTab)),
                        );
                    }
                }
                items.push(
                    MenuItem::new("Open document…", MenuCommand::OpenDocument)
                        .hint(self.key_hint(GlobalAction::OpenMarkdown)),
                );
                let pane_live = if agent {
                    self.active_claude().is_some()
                } else {
                    self.active_shell().is_some()
                };
                if pane_live {
                    items.push(
                        MenuItem::new("Open link…", MenuCommand::OpenLink)
                            .hint(self.key_hint(GlobalAction::OpenLinkPicker)),
                    );
                }
                if project.plugin.is_some() && pane_live {
                    items.push(
                        MenuItem::new("Send files…", MenuCommand::SendFiles)
                            .hint(self.key_hint(GlobalAction::SendFiles)),
                    );
                }
                if agent
                    && let Some(meta) = &project.remote
                    && let Some(tab) = self.active_session().map(|s| s.active_tab)
                    && let Some(id) = self.session_id_at(&key, tab)
                {
                    let actions = meta
                        .sessions
                        .iter()
                        .find(|s| s.id == id)
                        .map(|s| s.actions.as_slice())
                        .unwrap_or_default();
                    self.push_plugin_actions(
                        &mut items,
                        &meta.plugin,
                        actions,
                        Some(&key),
                        Some(&id),
                    );
                }
                let layout = match self.layout_mode {
                    LayoutMode::Split => "Tabbed layout",
                    LayoutMode::Tabbed => "Split layout",
                };
                items.push(
                    MenuItem::new(layout, MenuCommand::ToggleLayout)
                        .hint(self.key_hint(GlobalAction::ToggleLayout))
                        .separated(),
                );
                if !agent {
                    items.push(
                        MenuItem::new(
                            if self.shell_passthrough {
                                "Passthrough off"
                            } else {
                                "Passthrough on"
                            },
                            MenuCommand::Passthrough,
                        )
                        .hint(self.key_hint(GlobalAction::ToggleShellPassthrough)),
                    );
                }
                if self.settings.prs.enabled() {
                    items.push(
                        MenuItem::new("Pull requests", MenuCommand::PullRequests)
                            .hint(self.key_hint(GlobalAction::PullRequests)),
                    );
                }
                if self.inbox.enabled {
                    items.push(
                        MenuItem::new("Inbox", MenuCommand::Inbox(crate::ui::inbox::Scope::All))
                            .hint(self.key_hint(GlobalAction::Inbox)),
                    );
                }
                if !self.received.files.is_empty() {
                    items.push(
                        MenuItem::new("Received files", MenuCommand::ReceivedFiles)
                            .hint(self.key_hint(GlobalAction::ReceivedFiles)),
                    );
                }
                if !self.settings.plugin_names().is_empty() {
                    items.push(
                        MenuItem::new("Plugins", MenuCommand::Plugins)
                            .hint(self.key_hint(GlobalAction::Plugins)),
                    );
                }
            }
        }
        items
    }

    fn push_plugin_actions(
        &self,
        items: &mut Vec<MenuItem>,
        plugin: &str,
        actions: &[PluginAction],
        project: Option<&str>,
        session_id: Option<&str>,
    ) {
        let start = items.len();
        for action in actions.iter().filter(|a| !a.id.is_empty()) {
            let label = if action.label.is_empty() {
                action.id.clone()
            } else {
                action.label.clone()
            };
            let label = if action.form {
                format!("{label}…")
            } else {
                label
            };
            items.push(MenuItem::new(
                label,
                MenuCommand::Plugin {
                    plugin: plugin.to_string(),
                    action: action.clone(),
                    project: project.map(str::to_string),
                    session_id: session_id.map(str::to_string),
                },
            ));
        }
        if start > 0
            && let Some(first) = items.get_mut(start)
        {
            first.separated = true;
        }
    }

    /// The session id of tab `tab` of project `key`: an open tab's, else the
    /// persisted (or listed) one the sidebar shows.
    fn session_id_at(&self, key: &str, tab: usize) -> Option<String> {
        match self.sessions.get(key) {
            Some(session) => match session.tabs.get(tab)? {
                Tab::Claude(c) => c.session_id.clone(),
                Tab::Markdown(_) => None,
            },
            None => self
                .project(key)?
                .claude_sessions
                .get(tab)?
                .session_id
                .clone(),
        }
    }

    /// Open the menu for `target` (at TUI cell `anchor`, if given), unless
    /// another modal is up or there's nothing to offer. Returns whether it
    /// opened.
    pub fn open_context_menu(&mut self, target: MenuTarget, anchor: Option<Position>) -> bool {
        self.open_context_menu_with(target, anchor, Vec::new())
    }

    /// [`open_context_menu`](Self::open_context_menu) with a frontend's own
    /// items first (the GUI's Copy and Paste). Returns whether it opened.
    pub fn open_context_menu_with(
        &mut self,
        target: MenuTarget,
        anchor: Option<Position>,
        first: Vec<MenuItem>,
    ) -> bool {
        if self.modal.is_some() {
            return false;
        }
        let mut items = self.context_menu(&target);
        if !first.is_empty()
            && let Some(item) = items.first_mut()
        {
            item.separated = true;
        }
        let items: Vec<MenuItem> = first.into_iter().chain(items).collect();
        if items.is_empty() {
            return false;
        }
        self.modal = Some(ModalState::ContextMenu(ContextMenu::new(
            target, items, anchor,
        )));
        true
    }

    /// Choose item `index` of the open menu (a click): close it and run it.
    /// Returns a [`MenuCommand::Frontend`] for the frontend to carry out.
    pub fn pick_menu_item(&mut self, index: usize, body: Rect) -> Option<MenuCommand> {
        let Some(ModalState::ContextMenu(menu)) = self.modal.take() else {
            return None;
        };
        let command = menu.items.get(index)?.command.clone();
        self.run_menu_command(&menu.target, command, body)
    }

    /// Select the sidebar row for `target`, so the sidebar's own operations
    /// (`d`, `u`, `+`, Enter) act on it.
    fn select_target_row(&mut self, target: &MenuTarget) -> bool {
        let row = match target {
            MenuTarget::Group(id) => RowKey::Group(id.clone()),
            MenuTarget::Project(key) => RowKey::Project(key.clone()),
            MenuTarget::Session(key, tab) => RowKey::Session(key.clone(), *tab),
            MenuTarget::Pane(_) => return false,
        };
        self.refresh_sidebar();
        self.sidebar.select_key(&row)
    }

    /// The project `target` is in, if any.
    fn target_project(&self, target: &MenuTarget) -> Option<String> {
        match target {
            MenuTarget::Group(_) => None,
            MenuTarget::Project(key) | MenuTarget::Session(key, _) => Some(key.clone()),
            MenuTarget::Pane(_) => self.active_project_name.clone(),
        }
    }

    /// Show `target`'s project (and tab), opening it if it isn't shown.
    fn show_target(&mut self, target: &MenuTarget, body: Rect) {
        match target {
            MenuTarget::Project(key) => {
                if self.active_project_name.as_deref() != Some(key.as_str()) {
                    self.select_target_row(target);
                    self.open_project(key, None, body);
                }
            }
            MenuTarget::Session(key, tab) => {
                let shown = self.active_project_name.as_deref() == Some(key.as_str())
                    && self.active_session().is_some_and(|s| s.active_tab == *tab);
                if !shown {
                    self.select_target_row(target);
                    self.open_project(key, Some(*tab), body);
                }
            }
            MenuTarget::Group(_) | MenuTarget::Pane(_) => {}
        }
    }

    /// Run `command` on `target`. A [`MenuCommand::Frontend`] is handed back.
    pub fn run_menu_command(
        &mut self,
        target: &MenuTarget,
        command: MenuCommand,
        body: Rect,
    ) -> Option<MenuCommand> {
        if let MenuTarget::Pane(focus) = target {
            self.focus = *focus;
        }
        match command {
            MenuCommand::Frontend(_) => return Some(command),
            MenuCommand::Open => {
                self.select_target_row(target);
                self.open_selected(body);
            }
            MenuCommand::NewTab => {
                self.show_target(target, body);
                if self.target_project(target).as_deref() == self.active_project_name.as_deref()
                    && self.active_project_name.is_some()
                {
                    self.focus = Focus::Claude;
                    crate::dispatch_global_action(self, GlobalAction::NewClaudeTab, body);
                }
            }
            MenuCommand::AddProject => self.open_add_project(),
            MenuCommand::Create { plugin, project } => self.open_plugin_form(&plugin, project),
            MenuCommand::OpenDocument => {
                self.show_target(target, body);
                crate::dispatch_global_action(self, GlobalAction::OpenMarkdown, body);
            }
            MenuCommand::CloseTab => {
                self.show_target(target, body);
                self.close_active_tab();
            }
            MenuCommand::Remove => {
                if self.select_target_row(target) {
                    self.remove_selected();
                }
            }
            MenuCommand::Unload => {
                if let Some(key) = self.target_project(target)
                    && self.sessions.contains_key(&key)
                {
                    self.modal = Some(ModalState::ConfirmUnload(ConfirmUnloadModal {
                        project_name: key,
                    }));
                }
            }
            MenuCommand::Refresh => {
                if let Err(e) = self.reload_store() {
                    crate::push_error(&mut self.error, format!("reload failed: {e}"));
                }
                self.remote.refresh_all();
            }
            MenuCommand::ToggleLayout => {
                crate::dispatch_global_action(self, GlobalAction::ToggleLayout, body);
            }
            MenuCommand::SendFiles => self.open_send_files(),
            MenuCommand::OpenLink => {
                crate::dispatch_global_action(self, GlobalAction::OpenLinkPicker, body);
            }
            MenuCommand::Passthrough => self.toggle_shell_passthrough(),
            MenuCommand::PullRequests => self.open_pr_list(),
            MenuCommand::ReceivedFiles => self.open_received_list(),
            MenuCommand::Inbox(scope) => self.open_inbox_scoped(scope),
            MenuCommand::Plugins => self.open_plugin_list(),
            MenuCommand::RestartPlugin(plugin) => {
                self.control_plugin(&plugin, crate::plugin::Control::Restart);
            }
            MenuCommand::Plugin {
                plugin,
                action,
                project,
                session_id,
            } => self.run_plugin_action(&plugin, action, project, session_id),
        }
        None
    }

    /// `d` in the sidebar: remove the selected project (asking first), or ask
    /// a listed one's plugin.
    pub(crate) fn remove_selected(&mut self) {
        if let Some((name, tab)) = self.sidebar.selected_target()
            && let Some(p) = self.project(&name)
        {
            if p.remote.is_some() {
                self.remove_listed(&name, tab);
            } else {
                self.modal = Some(ModalState::ConfirmDelete(ConfirmDeleteModal {
                    project_name: p.name.clone(),
                }));
            }
        }
    }

    /// Run plugin action `action` on its group, listed project `project`, or
    /// its session `session_id`: straight away, or after its form.
    pub(crate) fn run_plugin_action(
        &mut self,
        plugin: &str,
        action: PluginAction,
        project: Option<String>,
        session_id: Option<String>,
    ) {
        let payload = match &project {
            Some(key) => match self.project(key) {
                Some(p) => Some(plugin::payload(p)),
                None => {
                    self.info = Some("it's gone already".into());
                    return;
                }
            },
            None => None,
        };
        let label = if action.label.is_empty() {
            action.id.clone()
        } else {
            action.label.clone()
        };
        if action.form {
            let heading = self
                .remote
                .group(plugin)
                .map_or_else(|| plugin.to_string(), |g| g.label.clone());
            self.modal = Some(ModalState::PluginForm(PluginFormModal::acting(
                plugin.to_string(),
                heading,
                (action.id.clone(), label),
                project,
                session_id.clone(),
            )));
            self.plugins.submit(
                plugin,
                plugin::Job::ActionForm {
                    action: action.id,
                    project: payload,
                    session_id,
                },
            );
        } else {
            self.info = Some(format!("{label}…"));
            self.plugins.submit(
                plugin,
                plugin::Job::Action {
                    action: action.id,
                    project: payload,
                    session_id,
                    values: Default::default(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use crossterm::event::KeyModifiers;

    use crate::api::tests::{BODY, open_app};
    use crate::plugin::{Capabilities, PluginHost};
    use crate::settings::PluginConfig;

    /// [`open_app`] (local project `p`, loaded and shown) plus listing plugin
    /// `boxes`, an in-process fake whose listing carries actions.
    fn app_with_listing(dir: &std::path::Path) -> App {
        let mut app = open_app(dir);
        let caps = Capabilities {
            projects: true,
            create: true,
            remove: true,
            actions: true,
            ..Default::default()
        };
        let socket = dir.join("boxes.sock");
        let _ = crate::plugin::tests::spawn_fake(&socket, caps);
        let config = PluginConfig {
            socket: Some(socket.display().to_string()),
            command: None,
            startup_timeout: Some(5),
            request_timeout: Some(5),
        };
        app.plugins = PluginHost::new(BTreeMap::from([("boxes".to_string(), config)]), dir.into());
        app.plugins.learn_caps("boxes", caps);
        app.plugins.submit("boxes", plugin::Job::ListProjects);
        finish_job(&mut app);
        app
    }

    fn finish_job(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = app.plugins.try_recv() {
                app.handle_plugin_event(event, BODY);
                return;
            }
            assert!(Instant::now() < deadline, "the plugin job never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn labels(app: &App, target: MenuTarget) -> Vec<String> {
        app.context_menu(&target)
            .into_iter()
            .map(|i| i.label)
            .collect()
    }

    fn command(app: &App, target: &MenuTarget, label: &str) -> MenuCommand {
        app.context_menu(target)
            .into_iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("no {label:?} in the menu"))
            .command
    }

    fn press(app: &mut App, code: KeyCode) {
        crate::handle_key(app, KeyEvent::new(code, KeyModifiers::NONE), BODY).unwrap();
    }

    #[test]
    fn menus_offer_wrks_items_for_each_kind_of_target() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_listing(dir.path());
        assert_eq!(
            labels(&app, MenuTarget::Group(SidebarGroup::LOCAL.into())),
            ["Add project…", "Refresh"]
        );
        // The shown, loaded local project: no Open; Unload and Remove.
        assert_eq!(
            labels(&app, MenuTarget::Project("p".into())),
            ["New session…", "Open document…", "Unload", "Remove…"]
        );
        // A tab of it that isn't shown; a document tab.
        assert_eq!(
            labels(&app, MenuTarget::Session("p".into(), 1)),
            ["Show", "New session…", "Close tab"]
        );
        let shell = labels(&app, MenuTarget::Pane(Focus::Shell));
        assert!(shell.contains(&"Passthrough on".to_string()), "{shell:?}");
        let other = match app.layout_mode {
            LayoutMode::Split => "Tabbed layout",
            LayoutMode::Tabbed => "Split layout",
        };
        assert!(shell.contains(&other.to_string()), "{shell:?}");
        assert!(!shell.contains(&"Close tab".to_string()), "{shell:?}");
        let agent = labels(&app, MenuTarget::Pane(Focus::Claude));
        assert!(agent.contains(&"Close tab".to_string()), "{agent:?}");
        // Gone projects have no menu.
        assert!(labels(&app, MenuTarget::Project("nope".into())).is_empty());
    }

    #[test]
    fn a_listing_plugins_actions_join_its_menus() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_with_listing(dir.path());
        assert_eq!(
            labels(&app, MenuTarget::Group("boxes".into())),
            ["New in fakes…", "New VM…", "Refresh", "Restart plugin"]
        );
        let project = labels(&app, MenuTarget::Project("boxes/b1".into()));
        assert_eq!(
            project,
            [
                "Open",
                "New session…",
                "Open document…",
                "Restart",
                "Remove…"
            ]
        );
        let session = labels(&app, MenuTarget::Session("boxes/b1".into(), 0));
        assert_eq!(session, ["Show", "New session…", "Snapshot…", "Remove…"]);
    }

    #[test]
    fn plugin_actions_run_straight_away_or_after_their_form() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_listing(dir.path());

        let target = MenuTarget::Project("boxes/b1".into());
        let restart = command(&app, &target, "Restart");
        assert_eq!(app.run_menu_command(&target, restart, BODY), None);
        assert!(app.modal.is_none(), "no form for Restart");
        finish_job(&mut app);
        assert_eq!(app.info.as_deref(), Some("restart on boxes/b1/- with 0"));

        let target = MenuTarget::Session("boxes/b1".into(), 0);
        let snapshot = command(&app, &target, "Snapshot…");
        app.run_menu_command(&target, snapshot, BODY);
        finish_job(&mut app);
        let Some(ModalState::PluginForm(form)) = &app.modal else {
            panic!("expected the action's form");
        };
        assert_eq!(form.form.as_ref().unwrap().title, "Run snapshot");
        press(&mut app, KeyCode::Enter);
        finish_job(&mut app);
        assert!(app.modal.is_none(), "a done action closes its form");
        assert_eq!(
            app.info.as_deref(),
            Some("snapshot on boxes/b1/p/main with 0")
        );

        // The group's: no project, and what it makes opens once listed.
        let target = MenuTarget::Group("boxes".into());
        let new_vm = command(&app, &target, "New VM…");
        app.run_menu_command(&target, new_vm, BODY);
        finish_job(&mut app);
        press(&mut app, KeyCode::Enter);
        finish_job(&mut app);
        assert_eq!(app.info.as_deref(), Some("new-vm on -/- with 0"));
        assert_eq!(
            app.remote.pending_open.as_ref().map(|p| p.project.as_str()),
            Some("boxes/b1")
        );
    }

    #[test]
    fn a_failed_listing_offers_its_own_actions_on_the_heading() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_listing(dir.path());
        let marker = crate::plugin::tests::signed_out_marker(&dir.path().join("boxes.sock"));
        std::fs::write(&marker, "").unwrap();
        app.plugins.submit("boxes", plugin::Job::ListProjects);
        finish_job(&mut app);
        let target = MenuTarget::Group("boxes".into());
        assert_eq!(
            labels(&app, target.clone()),
            ["New in fakes…", "Sign in…", "Refresh", "Restart plugin"]
        );
        // The last good listing's projects keep their actions.
        assert!(labels(&app, MenuTarget::Project("boxes/b1".into())).contains(&"Restart".into()));

        // It runs like any group action: its form, then `action`, then a listing.
        let sign_in = command(&app, &target, "Sign in…");
        app.run_menu_command(&target, sign_in, BODY);
        finish_job(&mut app);
        press(&mut app, KeyCode::Enter);
        finish_job(&mut app);
        assert_eq!(app.info.as_deref(), Some("sign-in on -/- with 0"));
        assert!(!marker.exists());
        app.plugins.submit("boxes", plugin::Job::ListProjects);
        finish_job(&mut app);
        assert!(app.remote.group("boxes").unwrap().error.is_none());
        assert_eq!(
            labels(&app, target),
            ["New in fakes…", "New VM…", "Refresh", "Restart plugin"]
        );
    }

    #[test]
    fn the_sidebar_opens_a_rows_menu_and_runs_its_choice() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_listing(dir.path());
        app.focus = Focus::Projects;
        app.refresh_sidebar();
        assert!(app.sidebar.select_key(&RowKey::Project("p".into())));
        press(&mut app, KeyCode::Char('m'));
        let Some(ModalState::ContextMenu(menu)) = &app.modal else {
            panic!("m opens the menu");
        };
        assert_eq!(menu.target, MenuTarget::Project("p".into()));
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none());

        // Down to Unload, Enter: its confirmation.
        press(&mut app, KeyCode::Char('m'));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.modal, Some(ModalState::ConfirmUnload(_))));
        app.modal = None;

        // A click on Remove… (the GUI's path).
        assert!(app.open_context_menu(MenuTarget::Project("p".into()), None));
        assert_eq!(app.pick_menu_item(3, BODY), None);
        assert!(matches!(app.modal, Some(ModalState::ConfirmDelete(_))));
        app.modal = None;

        // A frontend's own items come first and are handed back to it.
        let first = vec![MenuItem::new("Copy", MenuCommand::Frontend("copy"))];
        assert!(app.open_context_menu_with(MenuTarget::Pane(Focus::Claude), None, first));
        assert_eq!(
            app.pick_menu_item(0, BODY),
            Some(MenuCommand::Frontend("copy"))
        );
        assert!(app.modal.is_none());
    }

    #[test]
    fn closing_a_tab_from_its_menu_closes_that_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with_listing(dir.path());
        let target = MenuTarget::Session("p".into(), 1);
        let close = command(&app, &target, "Close tab");
        app.run_menu_command(&target, close, BODY);
        let names: Vec<String> = app.sessions["p"]
            .tabs
            .iter()
            .map(|t| t.name().to_string())
            .collect();
        assert!(!names.contains(&"side".to_string()), "{names:?}");
    }

    fn item(label: &str) -> MenuItem {
        MenuItem::new(label, MenuCommand::Refresh)
    }

    #[test]
    fn keys_move_wrap_and_choose() {
        let mut m = ContextMenu::new(
            MenuTarget::Pane(Focus::Claude),
            vec![item("a"), MenuItem::new("b", MenuCommand::Open), item("c")],
            None,
        );
        let key = |c| KeyEvent::new(c, KeyModifiers::NONE);
        assert!(!m.key(key(KeyCode::Up)));
        assert_eq!(m.selected, 2);
        m.key(key(KeyCode::Down));
        m.key(key(KeyCode::Down));
        assert_eq!(m.selected, 1);
        assert!(m.key(key(KeyCode::Enter)));
        assert_eq!(m.chosen, Some(MenuCommand::Open));
        let mut m = ContextMenu::new(MenuTarget::Pane(Focus::Claude), vec![item("a")], None);
        assert!(m.key(key(KeyCode::Esc)));
        assert_eq!(m.chosen, None);
    }

    #[test]
    fn the_box_stays_on_screen_and_maps_clicks_to_items() {
        let mut items = vec![item("first"), item("second")];
        items.push(item("third").separated());
        let m = ContextMenu::new(
            MenuTarget::Pane(Focus::Claude),
            items,
            Some(Position::new(78, 22)),
        );
        let area = Rect::new(0, 0, 80, 24);
        let r = m.rect(area);
        assert!(r.right() <= 80 && r.bottom() <= 24);
        // Border, two items, a rule, the third item, border.
        assert_eq!(r.height, 6);
        assert_eq!(m.item_at(area, r.x + 2, r.y + 1), Some(0));
        assert_eq!(m.item_at(area, r.x + 2, r.y + 2), Some(1));
        assert_eq!(m.item_at(area, r.x + 2, r.y + 3), None);
        assert_eq!(m.item_at(area, r.x + 2, r.y + 4), Some(2));
        assert!(m.contains(area, r.x, r.y));
        assert!(!m.contains(area, 0, 0));

        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &Theme::default());
        let row: String = (r.x..r.right())
            .map(|x| buf[(x, r.y + 1)].symbol().to_string())
            .collect();
        assert!(row.contains("first"), "{row}");
    }
}
