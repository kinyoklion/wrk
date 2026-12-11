//! The app's side of the inbox: the socket requests (`wrk inbox …` and the
//! API), what the status hooks do to items, jumping and replying, delivering
//! a reply once its session is up, the markers, and the `Alt+i` list's keys.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use serde_json::json;

use super::{
    Arm, DismissedBy, InboxItem, ItemKind, Op, PendingReply, clean_body, clean_title, new_id,
};
use crate::api::{SUBMIT_DELAY, Target};
use crate::ipc::{self, ApiReply};
use crate::notifications::NotifyTarget;
use crate::prs::now_secs;
use crate::status::StatusKind;
use crate::ui::ModalState;
use crate::ui::inbox::{Entry, InboxModal, InboxRow, Scope, Selected};
use crate::{App, push_error};

/// A reply waits this long for its session's agent to be ready.
const REPLY_WAIT: Duration = Duration::from_secs(90);
/// An agent that reported it's ready is typed into once its screen has been
/// quiet this long (so its input box is drawn).
const QUIET_AFTER_READY: Duration = Duration::from_millis(500);
/// An agent without hooks is typed into once its screen has been quiet this
/// long.
const QUIET_WITHOUT_HOOKS: Duration = Duration::from_secs(2);

/// A session row's inbox marker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InboxMarker {
    /// Open items.
    pub count: usize,
    /// One of them is a permission prompt.
    pub permission: bool,
}

/// What the shown agent tab's strip lists: its open items' titles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxStrip {
    pub project: String,
    pub session_id: String,
    pub titles: Vec<String>,
}

impl InboxStrip {
    /// `? 3 open: first · second · …`
    pub fn text(&self) -> String {
        format!("? {} open: {}", self.titles.len(), self.titles.join(" · "))
    }
}

impl App {
    /// The open tab `WRK_TAB` = `tab` names: its project, agent session id
    /// and name.
    fn inbox_tab(&self, tab: &str) -> Option<(String, Option<String>, String)> {
        self.sessions.iter().find_map(|(key, session)| {
            session
                .claude_tabs()
                .find(|t| t.status_id == tab)
                .map(|t| (key.clone(), t.session_id.clone(), t.name.clone()))
        })
    }

    /// Apply a change to the inbox; a failure goes to the status bar.
    fn inbox_apply(&mut self, op: Op) -> bool {
        match self.inbox.apply(op) {
            Ok(changed) => {
                if changed {
                    self.refresh_inbox_list();
                }
                changed
            }
            Err(e) => {
                push_error(&mut self.error, format!("inbox: {e:#}"));
                false
            }
        }
    }

    /// `wrk inbox add`: record the item against the tab's session.
    pub(crate) fn handle_inbox_add(&mut self, req: ipc::InboxAdd) -> ApiReply {
        if !self.inbox.enabled {
            return Err("the inbox is off ([inbox] enabled = false)".into());
        }
        let title = clean_title(&req.title);
        if title.is_empty() {
            return Err("an inbox item needs a title".into());
        }
        let (project, tab_session, tab_name) = self
            .inbox_tab(&req.tab)
            .ok_or_else(|| format!("no session '{}' in this wrk", req.tab))?;
        let now = now_secs();
        let item = InboxItem {
            id: new_id(),
            created_at: now,
            batch: self.inbox_batch(&req.tab, now),
            kind: ItemKind::Question,
            project,
            session_id: req.session_id.or(tab_session),
            tab_name,
            title,
            body: clean_body(&req.body),
            reply: None,
            dismissed: None,
        };
        let id = item.id.clone();
        if self.inbox_apply(Op::Add(item.clone())) {
            self.inbox_banner(&req.tab, &item);
        }
        Ok(json!({ "id": id }))
    }

    /// The batch an item posted now by `tab` joins: its turn, when its
    /// prompt was reported; else (an agent without hooks) the batch of its
    /// recent items, so one stop's questions still share a banner.
    fn inbox_batch(&self, tab: &str, now: u64) -> u64 {
        const WITHOUT_TURNS: u64 = 300;
        self.inbox
            .turns
            .get(tab)
            .copied()
            .or_else(|| {
                self.inbox
                    .banners
                    .get(tab)
                    .map(|b| b.batch)
                    .filter(|&batch| now.saturating_sub(batch) < WITHOUT_TURNS)
            })
            .unwrap_or(now)
    }

    /// `wrk inbox list`: the calling session's open items.
    pub(crate) fn handle_inbox_list(&self, req: &ipc::InboxList) -> ApiReply {
        let (project, session, _) = self
            .inbox_tab(&req.tab)
            .ok_or_else(|| format!("no session '{}' in this wrk", req.tab))?;
        let items: Vec<_> = self
            .inbox
            .store
            .open_from(&project, session.as_deref())
            .map(|i| {
                json!({
                    "id": i.id,
                    "title": i.title,
                    "kind": i.kind,
                    "created_at": i.created_at,
                })
            })
            .collect();
        Ok(json!({ "items": items }))
    }

    /// `wrk inbox resolve`: the calling session marks its own items answered.
    pub(crate) fn handle_inbox_resolve(&mut self, req: &ipc::InboxResolve) -> ApiReply {
        let (project, session, _) = self
            .inbox_tab(&req.tab)
            .ok_or_else(|| format!("no session '{}' in this wrk", req.tab))?;
        let ids: Vec<String> = self
            .inbox
            .store
            .open_from(&project, session.as_deref())
            .filter(|i| req.ids.contains(&i.id))
            .map(|i| i.id.clone())
            .collect();
        let resolved = ids.len();
        if !ids.is_empty() {
            self.inbox_apply(Op::Dismiss {
                ids,
                how: DismissedBy::Resolved,
                reply: None,
                at: now_secs(),
            });
        }
        Ok(json!({ "resolved": resolved }))
    }

    /// `wrk api inbox`: items for a script.
    pub(crate) fn inbox_items(&self, req: &ipc::InboxItemsRequest) -> serde_json::Value {
        let items: Vec<_> = self
            .inbox
            .store
            .items
            .iter()
            .filter(|i| req.all || i.is_open())
            .filter(|i| req.project.as_ref().is_none_or(|p| &i.project == p))
            .filter(|i| {
                req.session
                    .as_ref()
                    .is_none_or(|s| i.session_id.as_ref() == Some(s))
            })
            .map(|i| {
                let mut value = serde_json::to_value(i).unwrap_or_default();
                value["session_name"] = json!(self.session_label(
                    &i.project,
                    i.session_id.as_deref(),
                    Some(&i.tab_name)
                ));
                value
            })
            .collect();
        json!({ "items": items })
    }

    /// Dismiss an open item (`d`, the API).
    pub(crate) fn inbox_dismiss(&mut self, id: &str) -> Result<(), String> {
        match self.inbox.store.get(id) {
            Some(item) if item.is_open() => {
                self.inbox_apply(Op::Dismiss {
                    ids: vec![id.to_string()],
                    how: DismissedBy::Dismissed,
                    reply: None,
                    at: now_secs(),
                });
                Ok(())
            }
            Some(_) => Err(format!("inbox item {id} is already dismissed")),
            None => Err(format!("no inbox item {id}")),
        }
    }

    /// Post (or update) the banner for `item`'s batch: one per stop, however
    /// many questions it asked.
    fn inbox_banner(&mut self, tab: &str, item: &InboxItem) {
        if !self.inbox.config.banner() {
            return;
        }
        let (key, title, body) = match item.kind {
            ItemKind::Permission => (
                format!("{tab}#permission"),
                format!("{} needs permission", item.tab_name),
                Some(item.title.clone()),
            ),
            ItemKind::Question => (tab.to_string(), String::new(), None),
        };
        let mut items = vec![item.id.clone()];
        if let Some(old) = self.inbox.banners.remove(&key) {
            // One banner per batch, and per session for permission prompts.
            self.notifications.dismiss(old.id);
            if item.kind == ItemKind::Question && old.batch == item.batch {
                items = old.items;
                items.push(item.id.clone());
            }
        }
        let open: Vec<&String> = items
            .iter()
            .filter(|id| self.inbox.store.get(id).is_some_and(InboxItem::is_open))
            .collect();
        let count = open.len().max(1);
        // The banner points at the batch's first open item.
        let first = open
            .first()
            .map_or_else(|| item.id.clone(), |id| (*id).clone());
        let (title, body) = match item.kind {
            ItemKind::Permission => (title, body),
            ItemKind::Question if count == 1 => {
                (format!("{}: {}", item.tab_name, item.title), None)
            }
            ItemKind::Question => (format!("{}: {count} questions", item.tab_name), None),
        };
        let id = self.notifications.push_to(
            title,
            body,
            NotifyTarget::Inbox(first),
            None,
            Instant::now(),
        );
        self.inbox.banners.insert(
            key,
            super::BannerRef {
                batch: item.batch,
                id,
                items,
            },
        );
    }

    /// Take down the banners whose items have all been closed.
    fn withdraw_answered_banners(&mut self) {
        let store = &self.inbox.store;
        let done: Vec<String> = self
            .inbox
            .banners
            .iter()
            .filter(|(_, b)| {
                !b.items
                    .iter()
                    .any(|id| store.get(id).is_some_and(InboxItem::is_open))
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in done {
            if let Some(banner) = self.inbox.banners.remove(&key) {
                self.notifications.dismiss(banner.id);
            }
        }
    }

    /// A status hook for session `session_id` of `project` (tab
    /// `update.tab`): start a turn, close what it answered, clear permission
    /// items, note the agent is ready, or make a permission item.
    pub(crate) fn inbox_status(
        &mut self,
        project: &str,
        session_id: Option<&str>,
        update: &ipc::StatusUpdate,
    ) {
        if !self.inbox.enabled {
            return;
        }
        let now = now_secs();
        match update.kind {
            StatusKind::Busy => {
                self.inbox.turns.insert(update.tab.clone(), now);
            }
            StatusKind::Stopped | StatusKind::Session => {
                self.inbox.ready.insert(update.tab.clone(), Instant::now());
            }
            _ => {}
        }
        let Some(session_id) = session_id else {
            return;
        };
        if update.kind == StatusKind::Waiting {
            if self.inbox.config.permissions()
                && is_permission_prompt(update)
                && let Some((project, _, tab_name)) = self.inbox_tab(&update.tab)
            {
                let item = InboxItem {
                    id: new_id(),
                    created_at: now,
                    batch: now,
                    kind: ItemKind::Permission,
                    project,
                    session_id: Some(session_id.to_string()),
                    tab_name,
                    title: update
                        .message
                        .as_deref()
                        .map(clean_title)
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| "Needs your permission".into()),
                    ..Default::default()
                };
                if self.inbox_apply(Op::Add(item.clone())) {
                    self.inbox_banner(&update.tab, &item);
                }
            }
            return;
        }
        // Anything but waiting: the permission prompt was answered.
        let permissions: Vec<String> = self
            .inbox
            .store
            .open_from(project, Some(session_id))
            .filter(|i| i.kind == ItemKind::Permission)
            .map(|i| i.id.clone())
            .collect();
        if !permissions.is_empty() {
            self.inbox_apply(Op::Dismiss {
                ids: permissions,
                how: DismissedBy::PermissionAnswered,
                reply: None,
                at: now,
            });
        }
        // A prompt: it answers the item jumped to, if that's still armed.
        if update.kind == StatusKind::Busy
            && let Some(arm) = self
                .inbox
                .arms
                .remove(&(project.to_string(), session_id.to_string()))
            && arm.until > Instant::now()
        {
            self.inbox_apply(Op::Dismiss {
                ids: vec![arm.item],
                how: DismissedBy::Answered,
                reply: None,
                at: now,
            });
        }
    }

    /// Each event-loop pass: pick up the other instance's changes, prune,
    /// let arms run out, and send replies whose session is now ready.
    /// Returns whether anything changed on screen.
    pub(crate) fn tick_inbox(&mut self, now: Instant) -> bool {
        if !self.inbox.enabled {
            return false;
        }
        let mut changed = self.inbox.poll(now);
        if changed {
            self.refresh_inbox_list();
        }
        changed |= self.deliver_pending_replies(now);
        if !self.inbox.banners.is_empty() {
            self.withdraw_answered_banners();
        }
        changed
    }

    /// The running agent tab of session `session_id` in `project`: where to
    /// type, and its `WRK_TAB`.
    fn running_agent(&self, project: &str, session_id: Option<&str>) -> Option<(Target, String)> {
        let session_id = session_id?;
        let session = self.sessions.get(project)?;
        session.tabs.iter().enumerate().find_map(|(index, t)| {
            let tab = t.as_claude()?;
            (tab.session_id.as_deref() == Some(session_id) && tab.pane.is_some()).then(|| {
                (
                    Target::Tab {
                        project: project.to_string(),
                        index,
                    },
                    tab.status_id.clone(),
                )
            })
        })
    }

    /// Type `text` into the agent and press Enter a moment later.
    fn type_reply(&mut self, target: &Target, status_id: String, text: &str) -> Result<(), String> {
        self.type_into(target, text)?;
        self.pending_submits
            .push((Instant::now() + SUBMIT_DELAY, status_id));
        Ok(())
    }

    /// Reply to an item: typed into its session now when the agent is
    /// running, else held until it is (the session is opened). Returns
    /// whether it's held.
    pub(crate) fn inbox_reply(&mut self, id: &str, text: &str, body: Rect) -> Result<bool, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("an empty reply".into());
        }
        let item = match self.inbox.store.get(id) {
            Some(item) if item.is_open() => item.clone(),
            Some(_) => return Err(format!("inbox item {id} is already dismissed")),
            None => return Err(format!("no inbox item {id}")),
        };
        if let Some((target, status_id)) =
            self.running_agent(&item.project, item.session_id.as_deref())
        {
            self.type_reply(&target, status_id, text)?;
            self.inbox_apply(Op::Dismiss {
                ids: vec![item.id],
                how: DismissedBy::Replied,
                reply: Some(text.to_string()),
                at: now_secs(),
            });
            return Ok(false);
        }
        if self.project(&item.project).is_none() {
            return Err(format!("project '{}' isn't here any more", item.project));
        }
        let Some(session_id) = item.session_id.as_deref() else {
            return Err("its session isn't known; jump to the project and reply there".into());
        };
        if self.pr_session_tab(&item.project, session_id).is_none() {
            return Err("its session has closed; jump to the project and reply there".into());
        }
        self.inbox_apply(Op::SetReply {
            id: item.id.clone(),
            reply: Some(PendingReply {
                text: text.to_string(),
                at: now_secs(),
                error: None,
            }),
        });
        self.inbox.waiting.insert(item.id.clone(), Instant::now());
        self.focus_session(&item.project, Some(session_id), body);
        self.info = Some("the reply is sent once the session is ready".into());
        Ok(true)
    }

    /// Send the pending replies whose agent is now ready; give up on those
    /// that waited too long. Returns whether any changed.
    fn deliver_pending_replies(&mut self, now: Instant) -> bool {
        let pending: Vec<InboxItem> = self
            .inbox
            .store
            .open()
            .filter(|i| i.reply.as_ref().is_some_and(|r| r.error.is_none()))
            .cloned()
            .collect();
        let mut changed = false;
        for item in pending {
            let Some(session) = self.sessions.get(&item.project) else {
                continue; // retried once its project is opened
            };
            let Some(tab) = session
                .claude_tabs()
                .find(|t| t.session_id.is_some() && t.session_id == item.session_id)
            else {
                continue;
            };
            let since = *self.inbox.waiting.entry(item.id.clone()).or_insert(now);
            let ready = tab.pane.as_ref().is_some_and(|pane| {
                let hooked = self
                    .inbox
                    .ready
                    .get(&tab.status_id)
                    .is_some_and(|&at| at >= since);
                let quiet = pane.idle_for();
                (hooked && quiet >= QUIET_AFTER_READY)
                    || (tab.status.event.is_none()
                        && pane.output_generation() > 0
                        && quiet >= QUIET_WITHOUT_HOOKS
                        && now.duration_since(since) >= QUIET_WITHOUT_HOOKS)
            });
            let text = item
                .reply
                .as_ref()
                .map(|r| r.text.clone())
                .unwrap_or_default();
            if ready
                && let Some((target, status_id)) =
                    self.running_agent(&item.project, item.session_id.as_deref())
            {
                self.inbox.waiting.remove(&item.id);
                match self.type_reply(&target, status_id, &text) {
                    Ok(()) => {
                        self.inbox_apply(Op::Dismiss {
                            ids: vec![item.id.clone()],
                            how: DismissedBy::Replied,
                            reply: Some(text),
                            at: now_secs(),
                        });
                        self.info = Some(format!("reply sent to {}", item.tab_name));
                    }
                    Err(e) => self.fail_reply(&item, text, e),
                }
                changed = true;
            } else if now.duration_since(since) >= REPLY_WAIT {
                self.inbox.waiting.remove(&item.id);
                let e = format!("the session wasn't ready within {} s", REPLY_WAIT.as_secs());
                self.fail_reply(&item, text, e);
                changed = true;
            }
        }
        changed
    }

    fn fail_reply(&mut self, item: &InboxItem, text: String, error: String) {
        push_error(
            &mut self.error,
            format!("inbox: reply to {} not sent: {error}", item.tab_name),
        );
        self.inbox_apply(Op::SetReply {
            id: item.id.clone(),
            reply: Some(PendingReply {
                text,
                at: now_secs(),
                error: Some(error),
            }),
        });
    }

    /// Jump to an item's session. A question is armed: the session's next
    /// prompt within `[inbox] arm_for` closes it as answered.
    pub(crate) fn inbox_jump(&mut self, id: &str, body: Rect) {
        let Some(item) = self.inbox.store.get(id).cloned() else {
            return;
        };
        if item.is_open()
            && item.kind == ItemKind::Question
            && let Some(session_id) = &item.session_id
        {
            self.inbox.arms.insert(
                (item.project.clone(), session_id.clone()),
                Arm {
                    item: item.id.clone(),
                    until: Instant::now() + self.inbox.config.arm_for(),
                },
            );
        }
        self.modal = None;
        self.focus_session(&item.project, item.session_id.as_deref(), body);
    }

    /// Open items by (project key, session id), for the sidebar.
    pub(crate) fn inbox_markers(&self) -> HashMap<(String, String), InboxMarker> {
        let mut markers: HashMap<(String, String), InboxMarker> = HashMap::new();
        if !self.inbox.enabled {
            return markers;
        }
        for item in self.inbox.store.open() {
            let Some(session) = &item.session_id else {
                continue;
            };
            let marker = markers
                .entry((item.project.clone(), session.clone()))
                .or_default();
            marker.count += 1;
            marker.permission |= item.kind == ItemKind::Permission;
        }
        markers
    }

    /// Open items, for the status bar.
    pub fn inbox_open_count(&self) -> usize {
        if self.inbox.enabled {
            self.inbox.open_count()
        } else {
            0
        }
    }

    /// Open items of `project` (of one of its sessions, given `session_id`).
    pub(crate) fn inbox_open_in(&self, project: &str, session_id: Option<&str>) -> usize {
        if !self.inbox.enabled {
            return 0;
        }
        self.inbox
            .store
            .open()
            .filter(|i| {
                i.project == project
                    && session_id.is_none_or(|s| i.session_id.as_deref() == Some(s))
            })
            .count()
    }

    /// The strip over the shown agent tab, while its session has open items.
    pub fn inbox_strip(&self) -> Option<InboxStrip> {
        if !self.inbox.enabled {
            return None;
        }
        let project = self.active_project_name.as_ref()?;
        let tab = self.sessions.get(project)?.active_claude_tab()?;
        let session_id = tab.session_id.as_ref()?;
        let mut items: Vec<&InboxItem> = self
            .inbox
            .store
            .open_from(project, Some(session_id))
            .collect();
        if items.is_empty() {
            return None;
        }
        items.sort_by_key(|i| (i.kind != ItemKind::Permission, i.created_at));
        Some(InboxStrip {
            project: project.clone(),
            session_id: session_id.clone(),
            titles: items.iter().map(|i| i.title.clone()).collect(),
        })
    }

    /// `Alt+i`: the list, scoped to the shown session while its strip shows,
    /// else everything.
    pub(crate) fn open_inbox(&mut self) {
        let scope = match self.inbox_strip() {
            Some(strip) if self.focus == crate::Focus::Claude => {
                Scope::Session(strip.project, strip.session_id)
            }
            _ => Scope::All,
        };
        self.open_inbox_scoped(scope);
    }

    /// The list, limited to `scope`.
    pub fn open_inbox_scoped(&mut self, scope: Scope) {
        if !self.inbox.enabled {
            self.info = Some("the inbox is off ([inbox] enabled = false)".into());
            return;
        }
        self.modal = Some(ModalState::Inbox(InboxModal::new(scope)));
        self.refresh_inbox_list();
    }

    /// The list, with item `id` selected (a banner was opened).
    pub(crate) fn open_inbox_on(&mut self, id: &str) {
        self.open_inbox_scoped(Scope::All);
        if let Some(ModalState::Inbox(m)) = self.modal.as_mut() {
            m.show_dismissed = self.inbox.store.get(id).is_some_and(|i| !i.is_open());
            m.select(&Selected::Item(id.to_string()));
        }
    }

    /// Rebuild the open list's rows from the store.
    pub(crate) fn refresh_inbox_list(&mut self) {
        if !matches!(self.modal, Some(ModalState::Inbox(_))) {
            return;
        }
        let rows: Vec<InboxRow> = self
            .inbox
            .store
            .items
            .iter()
            .map(|item| InboxRow {
                project: self.project_label(&item.project),
                session: self.session_label(
                    &item.project,
                    item.session_id.as_deref(),
                    Some(&item.tab_name),
                ),
                running: self
                    .running_agent(&item.project, item.session_id.as_deref())
                    .is_some(),
                item: item.clone(),
            })
            .collect();
        let error = self.inbox.error.clone();
        if let Some(ModalState::Inbox(m)) = self.modal.as_mut() {
            m.set_rows(rows, now_secs());
            m.error = error;
        }
    }

    /// A key in the open list.
    pub(crate) fn inbox_key(&mut self, key: KeyEvent, body: Rect) {
        let Some(ModalState::Inbox(m)) = self.modal.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(reply) = m.replying.as_mut() {
            match key.code {
                KeyCode::Esc => m.replying = None,
                KeyCode::Enter => {
                    let text = reply.to_string();
                    let Some(id) = m.selected_row().map(|r| r.item.id.clone()) else {
                        m.replying = None;
                        return;
                    };
                    match self.inbox_reply(&id, &text, body) {
                        Ok(pending) => {
                            if let Some(ModalState::Inbox(m)) = self.modal.as_mut() {
                                m.replying = None;
                            }
                            if pending {
                                // The session was opened to take it.
                                self.modal = None;
                            } else {
                                self.info = Some("reply sent".into());
                            }
                        }
                        Err(e) => push_error(&mut self.error, format!("inbox: {e}")),
                    }
                }
                _ => {
                    reply.handle_key(key);
                }
            }
            return;
        }
        if m.filtering {
            match key.code {
                KeyCode::Esc => {
                    m.query.clear();
                    m.filtering = false;
                    m.clamp();
                }
                KeyCode::Enter => m.filtering = false,
                KeyCode::Up => m.select_prev(),
                KeyCode::Down => m.select_next(),
                _ => {
                    if m.query.handle_key(key) == crate::ui::input::Edit::Changed {
                        m.selected = 0;
                        m.clamp();
                    }
                }
            }
            return;
        }
        if std::mem::take(&mut m.confirm_all) {
            if key.code == KeyCode::Char('d') {
                let ids: Vec<String> = m
                    .selected_group()
                    .iter()
                    .filter(|r| r.item.is_open())
                    .map(|r| r.item.id.clone())
                    .collect();
                self.inbox_apply(Op::Dismiss {
                    ids,
                    how: DismissedBy::Dismissed,
                    reply: None,
                    at: now_secs(),
                });
            }
            return;
        }
        let entry = m.selected_entry();
        let row = m.selected_row().cloned();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.modal = None,
            KeyCode::Up | KeyCode::Char('k') => m.select_prev(),
            KeyCode::Down | KeyCode::Char('j') => m.select_next(),
            KeyCode::Char('p') if ctrl => m.select_prev(),
            KeyCode::Char('n') if ctrl => m.select_next(),
            KeyCode::PageDown => m.body_scroll = m.body_scroll.saturating_add(5),
            KeyCode::PageUp => m.body_scroll = m.body_scroll.saturating_sub(5),
            KeyCode::Char('/') => m.filtering = true,
            KeyCode::Char('a') => {
                m.show_dismissed = !m.show_dismissed;
                m.clamp();
            }
            KeyCode::Char('p') => {
                let project = match &entry {
                    Some(Entry::Heading { key, .. }) => Some(key.project.clone()),
                    _ => row.as_ref().map(|r| r.item.project.clone()),
                };
                m.scope = match (&m.scope, project) {
                    (Scope::Project(_), _) | (_, None) => Scope::All,
                    (_, Some(p)) => Scope::Project(p),
                };
                m.clamp();
            }
            KeyCode::Char('s') => {
                let session = match &entry {
                    Some(Entry::Heading { key, .. }) => m
                        .selected_group()
                        .first()
                        .and_then(|r| Some((key.project.clone(), r.item.session_id.clone()?))),
                    _ => row
                        .as_ref()
                        .and_then(|r| Some((r.item.project.clone(), r.item.session_id.clone()?))),
                };
                m.scope = match (&m.scope, session) {
                    (Scope::Session(..), _) | (_, None) => Scope::All,
                    (_, Some((p, s))) => Scope::Session(p, s),
                };
                m.clamp();
            }
            KeyCode::Enter | KeyCode::Char('o') => match (&entry, &row) {
                (_, Some(row)) => {
                    let id = row.item.id.clone();
                    self.inbox_jump(&id, body);
                }
                (Some(Entry::Heading { .. }), None) => {
                    let first = m.selected_group().first().map(|r| r.item.clone());
                    if let Some(item) = first {
                        self.modal = None;
                        self.focus_session(&item.project, item.session_id.as_deref(), body);
                    }
                }
                _ => {}
            },
            KeyCode::Char('r') => match &row {
                Some(r) if r.item.is_open() && r.item.kind == ItemKind::Permission => {
                    // A permission prompt is answered in its pane.
                    let id = r.item.id.clone();
                    self.inbox_jump(&id, body);
                }
                Some(r) if r.item.is_open() => {
                    let draft = r
                        .item
                        .reply
                        .as_ref()
                        .map(|p| p.text.clone())
                        .unwrap_or_default();
                    m.replying = Some(draft.as_str().into());
                }
                _ => {}
            },
            KeyCode::Char('d') => match (&entry, &row) {
                (_, Some(r)) if r.item.is_open() => {
                    let id = r.item.id.clone();
                    let _ = self.inbox_dismiss(&id);
                }
                (_, Some(r)) => {
                    let id = r.item.id.clone();
                    self.inbox_apply(Op::Restore { id });
                }
                (Some(Entry::Heading { open, .. }), None) if *open > 0 => m.confirm_all = true,
                _ => {}
            },
            _ => {}
        }
    }
}

/// Whether a `waiting` hook is a permission prompt (not Claude's "waiting
/// for your input" reminder).
fn is_permission_prompt(update: &ipc::StatusUpdate) -> bool {
    match update.notification_type.as_deref() {
        Some(kind) => kind == "permission_prompt",
        None => update
            .message
            .as_deref()
            .is_some_and(|m| m.to_lowercase().contains("permission")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::{BODY, open_app};
    use crate::{Focus, Tab};

    fn add(app: &mut App, tab: &str, title: &str) -> String {
        let reply = app
            .handle_inbox_add(ipc::InboxAdd {
                tab: tab.into(),
                session_id: None,
                title: title.into(),
                body: format!("about {title}"),
            })
            .expect("added");
        reply["id"].as_str().unwrap().to_string()
    }

    fn status(app: &mut App, tab: &str, kind: StatusKind) {
        app.handle_status_update(ipc::StatusUpdate {
            tab: tab.into(),
            kind,
            session_id: None,
            source: None,
            message: None,
            notification_type: None,
        });
    }

    fn session_of(app: &App, tab: &str) -> String {
        app.sessions["p"]
            .claude_tabs()
            .find(|t| t.status_id == tab)
            .and_then(|t| t.session_id.clone())
            .expect("a session id")
    }

    fn is_open(app: &App, id: &str) -> bool {
        app.inbox.store.get(id).unwrap().is_open()
    }

    fn how(app: &App, id: &str) -> DismissedBy {
        app.inbox
            .store
            .get(id)
            .unwrap()
            .dismissed
            .as_ref()
            .unwrap()
            .how
    }

    fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[test]
    fn items_are_recorded_against_the_tabs_session_and_batched_by_turn() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let side = session_of(&app, "t-side");
        status(&mut app, "t-side", StatusKind::Busy);
        let a = add(&mut app, "t-side", "First?\nignored second line");
        let b = add(&mut app, "t-side", "Second?");
        let item = app.inbox.store.get(&a).unwrap().clone();
        assert_eq!(item.project, "p");
        assert_eq!(item.session_id.as_deref(), Some(side.as_str()));
        assert_eq!(item.tab_name, "side");
        assert_eq!(item.title, "First?");
        assert_eq!(item.body, "about First?\nignored second line");
        assert_eq!(item.batch, app.inbox.store.get(&b).unwrap().batch);

        // One banner for the batch, counting its questions.
        assert_eq!(app.notifications.len(), 1);
        assert_eq!(
            app.notifications.newest().unwrap().title,
            "side: 2 questions"
        );
        assert_eq!(
            app.notifications.newest().unwrap().target,
            NotifyTarget::Inbox(a.clone())
        );

        // A gone tab and an empty title are refused; nothing is recorded.
        assert!(
            app.handle_inbox_add(ipc::InboxAdd {
                tab: "t-gone".into(),
                session_id: None,
                title: "x".into(),
                body: String::new(),
            })
            .is_err()
        );
        assert!(
            app.handle_inbox_add(ipc::InboxAdd {
                tab: "t-side".into(),
                session_id: None,
                title: "  ".into(),
                body: String::new(),
            })
            .is_err()
        );
        assert_eq!(app.inbox.store.items.len(), 2);

        // The sidebar marker and the list for the session.
        assert_eq!(app.inbox_markers()[&("p".to_string(), side)].count, 2);
        let listed = app
            .handle_inbox_list(&ipc::InboxList {
                tab: "t-side".into(),
            })
            .unwrap();
        assert_eq!(listed["items"].as_array().unwrap().len(), 2);
        let other = app
            .handle_inbox_list(&ipc::InboxList {
                tab: "t-main".into(),
            })
            .unwrap();
        assert!(other["items"].as_array().unwrap().is_empty());
    }

    #[test]
    fn without_a_turn_one_stops_questions_still_share_a_batch() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let now = 10_000;
        assert_eq!(app.inbox_batch("t-main", now), now, "nothing yet");
        // An agent without hooks: the batch of its banner a moment ago.
        let banner = |batch| super::super::BannerRef {
            batch,
            id: 1,
            items: vec![],
        };
        app.inbox.banners.insert("t-main".into(), banner(now - 10));
        assert_eq!(app.inbox_batch("t-main", now), now - 10);
        // Long ago, it's a new stop.
        app.inbox.banners.insert("t-main".into(), banner(now - 400));
        assert_eq!(app.inbox_batch("t-main", now), now);
        // A reported prompt decides.
        app.inbox.turns.insert("t-main".into(), now - 50);
        assert_eq!(app.inbox_batch("t-main", now), now - 50);
    }

    #[test]
    fn a_session_resolves_only_its_own_items() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let mine = add(&mut app, "t-side", "Mine?");
        let theirs = add(&mut app, "t-main", "Theirs?");
        let answer = app
            .handle_inbox_resolve(&ipc::InboxResolve {
                tab: "t-side".into(),
                ids: vec![mine.clone(), theirs.clone(), "i-nope".into()],
            })
            .unwrap();
        assert_eq!(answer["resolved"], 1);
        assert_eq!(how(&app, &mine), DismissedBy::Resolved);
        assert!(is_open(&app, &theirs));
        // Its banner comes down; the other session's stays.
        assert_eq!(app.notifications.len(), 2);
        app.tick_inbox(Instant::now());
        assert_eq!(app.notifications.len(), 1);
        assert_eq!(app.notifications.newest().unwrap().title, "main: Theirs?");
    }

    #[test]
    fn a_prompt_after_a_jump_answers_only_the_item_jumped_from() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let a = add(&mut app, "t-side", "A?");
        let b = add(&mut app, "t-side", "B?");
        // A prompt without a jump closes nothing.
        status(&mut app, "t-side", StatusKind::Busy);
        assert!(is_open(&app, &a) && is_open(&app, &b));

        app.inbox_jump(&a, BODY);
        assert_eq!(app.focus, Focus::Claude);
        let shown = app.sessions["p"].active_claude_tab().unwrap();
        assert_eq!(shown.status_id, "t-side");
        // Jumping again from another item moves the arm.
        app.inbox_jump(&b, BODY);
        status(&mut app, "t-side", StatusKind::Busy);
        assert!(is_open(&app, &a));
        assert_eq!(how(&app, &b), DismissedBy::Answered);

        // An arm that ran out closes nothing.
        app.inbox_jump(&a, BODY);
        for arm in app.inbox.arms.values_mut() {
            arm.until = Instant::now() - Duration::from_secs(1);
        }
        status(&mut app, "t-side", StatusKind::Busy);
        assert!(is_open(&app, &a));
    }

    #[test]
    fn permission_prompts_make_an_item_that_clears_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let waiting = |app: &mut App, notification_type: Option<&str>, message: &str| {
            app.handle_status_update(ipc::StatusUpdate {
                tab: "t-side".into(),
                kind: StatusKind::Waiting,
                session_id: None,
                source: None,
                message: Some(message.into()),
                notification_type: notification_type.map(str::to_string),
            });
        };
        waiting(
            &mut app,
            Some("idle_prompt"),
            "Claude is waiting for your input",
        );
        assert!(app.inbox.store.items.is_empty(), "not a permission prompt");
        waiting(&mut app, None, "Claude needs your permission to use Bash");
        waiting(
            &mut app,
            Some("permission_prompt"),
            "Claude needs your permission to use Edit",
        );
        let open: Vec<InboxItem> = app.inbox.store.open().cloned().collect();
        assert_eq!(open.len(), 1, "one per session");
        assert_eq!(open[0].kind, ItemKind::Permission);
        assert_eq!(open[0].title, "Claude needs your permission to use Edit");
        assert_eq!(
            app.notifications.newest().unwrap().title,
            "side needs permission"
        );
        assert!(app.inbox_markers().values().any(|m| m.permission));

        status(&mut app, "t-side", StatusKind::Stopped);
        assert_eq!(how(&app, &open[0].id), DismissedBy::PermissionAnswered);

        app.inbox.config.permissions = Some(false);
        waiting(&mut app, Some("permission_prompt"), "again");
        assert_eq!(app.inbox.store.open().count(), 0);
    }

    #[test]
    fn a_reply_to_a_running_session_is_typed_in_and_closes_the_item() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let a = add(&mut app, "t-side", "Which one?");
        let b = add(&mut app, "t-side", "And then?");
        app.open_inbox_scoped(Scope::All);
        let Some(ModalState::Inbox(m)) = app.modal.as_mut() else {
            panic!("the list is open");
        };
        assert!(m.select(&Selected::Item(a.clone())));
        app.inbox_key(key('r'), BODY);
        for c in "the second".chars() {
            app.inbox_key(key(c), BODY);
        }
        app.inbox_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), BODY);
        let item = app.inbox.store.get(&a).unwrap();
        let dismissal = item.dismissed.as_ref().unwrap();
        assert_eq!(dismissal.how, DismissedBy::Replied);
        assert_eq!(dismissal.reply.as_deref(), Some("the second"));
        assert!(is_open(&app, &b));
        assert_eq!(app.pending_submits.len(), 1, "Enter follows");
        let Some(ModalState::Inbox(m)) = &app.modal else {
            panic!("the list stays open");
        };
        assert!(m.replying.is_none());
        let pane = app.sessions["p"]
            .claude_tabs()
            .find(|t| t.status_id == "t-side")
            .and_then(|t| t.pane.as_ref())
            .expect("a pane");
        let shown = crate::api::tests::wait_for(pane, |s| s.contains("the second"));
        assert!(shown.contains("the second"), "{shown}");
    }

    #[test]
    fn a_reply_to_a_stopped_session_waits_for_it_to_be_ready() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let a = add(&mut app, "t-side", "Which one?");
        // The agent isn't running.
        let pane = app
            .sessions
            .get_mut("p")
            .unwrap()
            .claude_tabs_mut()
            .find(|t| t.status_id == "t-side")
            .unwrap()
            .pane
            .take();
        assert!(app.inbox_reply(&a, "later", BODY).unwrap(), "held");
        assert_eq!(
            app.inbox
                .store
                .get(&a)
                .unwrap()
                .reply
                .as_ref()
                .unwrap()
                .text,
            "later"
        );
        assert!(is_open(&app, &a));

        // Still not running: it keeps waiting, and gives up after a while.
        let now = Instant::now();
        app.tick_inbox(now);
        assert!(
            app.inbox
                .store
                .get(&a)
                .unwrap()
                .reply
                .as_ref()
                .unwrap()
                .error
                .is_none()
        );

        // The agent comes back and reports it's ready; once its screen is
        // quiet, the reply goes in.
        if let Some(Tab::Claude(tab)) = app
            .sessions
            .get_mut("p")
            .unwrap()
            .tabs
            .iter_mut()
            .find(|t| matches!(t, Tab::Claude(c) if c.status_id == "t-side"))
        {
            tab.pane = pane;
        }
        status(&mut app, "t-side", StatusKind::Session);
        let later = Instant::now() + QUIET_AFTER_READY;
        std::thread::sleep(QUIET_AFTER_READY);
        app.tick_inbox(later);
        assert_eq!(how(&app, &a), DismissedBy::Replied);

        // A held reply whose session never gets ready is kept with an error.
        let b = add(&mut app, "t-side", "Another?");
        app.sessions
            .get_mut("p")
            .unwrap()
            .claude_tabs_mut()
            .find(|t| t.status_id == "t-side")
            .unwrap()
            .pane = None;
        assert!(app.inbox_reply(&b, "never", BODY).unwrap());
        app.tick_inbox(Instant::now() + REPLY_WAIT + Duration::from_secs(1));
        let item = app.inbox.store.get(&b).unwrap();
        assert!(item.is_open());
        assert!(item.reply.as_ref().unwrap().error.is_some());
    }

    #[test]
    fn list_keys_dismiss_restore_scope_and_jump() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let a = add(&mut app, "t-side", "A?");
        let b = add(&mut app, "t-main", "B?");
        app.open_inbox_scoped(Scope::All);
        let select = |app: &mut App, id: &str| {
            let Some(ModalState::Inbox(m)) = app.modal.as_mut() else {
                panic!("open");
            };
            assert!(m.select(&Selected::Item(id.to_string())));
        };
        select(&mut app, &a);
        app.inbox_key(key('d'), BODY);
        assert_eq!(how(&app, &a), DismissedBy::Dismissed);
        app.inbox_key(key('a'), BODY);
        select(&mut app, &a);
        app.inbox_key(key('d'), BODY);
        assert!(is_open(&app, &a), "d restores in the dismissed view");
        app.inbox_key(key('a'), BODY);

        select(&mut app, &b);
        app.inbox_key(key('s'), BODY);
        let Some(ModalState::Inbox(m)) = &app.modal else {
            panic!("open");
        };
        assert!(matches!(m.scope, Scope::Session(..)));
        assert_eq!(m.open_in_scope(), 1);
        app.inbox_key(key('s'), BODY);
        let Some(ModalState::Inbox(m)) = &app.modal else {
            panic!("open");
        };
        assert_eq!(m.scope, Scope::All);

        // `d` twice on a heading dismisses the session's open items.
        let Some(ModalState::Inbox(m)) = app.modal.as_mut() else {
            panic!("open");
        };
        m.selected = m
            .entries()
            .iter()
            .position(|e| matches!(e, Entry::Heading { label, .. } if label.ends_with("side")))
            .unwrap();
        app.inbox_key(key('d'), BODY);
        assert!(is_open(&app, &a), "asks first");
        app.inbox_key(key('d'), BODY);
        assert!(!is_open(&app, &a));

        select(&mut app, &b);
        app.active_project_name = None;
        app.inbox_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), BODY);
        assert!(app.modal.is_none());
        assert_eq!(app.active_project_name.as_deref(), Some("p"));
        assert_eq!(
            app.sessions["p"].active_claude_tab().unwrap().status_id,
            "t-main"
        );
        assert_eq!(app.inbox.arms.len(), 1);
        let strip = app.inbox_strip().expect("the strip shows");
        assert_eq!(strip.text(), "? 1 open: B?");
    }

    #[test]
    fn the_inbox_off_takes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        app.inbox.enabled = false;
        assert!(
            app.handle_inbox_add(ipc::InboxAdd {
                tab: "t-side".into(),
                session_id: None,
                title: "x".into(),
                body: String::new(),
            })
            .is_err()
        );
        app.open_inbox();
        assert!(app.modal.is_none());
    }
}
