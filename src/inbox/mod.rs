//! The inbox: what sessions need from the user.
//!
//! An agent that stops needing something posts one item per question with
//! `wrk inbox add` (taught by the `wrk-inbox` skill), and marks them answered
//! with `wrk inbox resolve`. A permission prompt (the `Notification` hook)
//! makes a `permission` item that clears itself on the session's next status
//! report. Items are kept in [`InboxStore`] (`$XDG_STATE_HOME/wrk/inbox.json`)
//! until dismissed, and dismissed ones are pruned after `[inbox] keep`.
//!
//! `wrk` and `wrk-gui` may run at once and share the file, so every change is
//! an [`Op`] applied under an exclusive lock to a fresh read of the file
//! ([`Inbox::apply`]), and each instance reloads the file when it changes
//! ([`Inbox::poll`]). Design: `docs/inbox.md`.
//!
//! `app.rs` is the app's side: the socket requests, the status hooks, the
//! list's keys, replies, and the markers.

pub mod app;
pub mod cli;

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::prs::now_secs;
use crate::settings::InboxConfig;

/// A title is cut to this many characters.
pub const TITLE_MAX: usize = 200;
/// A body is cut to this many bytes.
pub const BODY_MAX: usize = 64 * 1024;
/// How often an instance looks for another instance's changes to the file.
const RELOAD_EVERY: Duration = Duration::from_secs(1);
/// How often dismissed items are pruned.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

/// What made an item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// The agent posted it (`wrk inbox add`).
    #[default]
    Question,
    /// wrk made it from a permission prompt.
    Permission,
}

/// How an item was closed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DismissedBy {
    /// Dismissed in the list (or through the API).
    #[default]
    Dismissed,
    /// Replied to from the list.
    Replied,
    /// The user jumped to its session from it and then sent a prompt.
    Answered,
    /// The agent marked it answered (`wrk inbox resolve`).
    Resolved,
    /// The permission prompt it stood for was answered.
    PermissionAnswered,
}

impl DismissedBy {
    pub fn label(self) -> &'static str {
        match self {
            DismissedBy::Dismissed => "dismissed",
            DismissedBy::Replied => "replied",
            DismissedBy::Answered => "answered in session",
            DismissedBy::Resolved => "resolved by the agent",
            DismissedBy::PermissionAnswered => "permission answered",
        }
    }
}

/// A reply waiting for its session's agent to be ready.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingReply {
    pub text: String,
    /// Unix seconds it was written.
    pub at: u64,
    /// Why it couldn't be sent; set, it isn't retried until replied again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dismissal {
    /// Unix seconds.
    pub at: u64,
    pub how: DismissedBy,
    /// What was replied, for [`DismissedBy::Replied`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

/// One question or request from one session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxItem {
    /// Random, stable across instances.
    pub id: String,
    /// Unix seconds.
    pub created_at: u64,
    /// The turn it was posted in: when that turn's prompt was sent (unix
    /// seconds), so one stop's questions share it.
    pub batch: u64,
    pub kind: ItemKind,
    /// The project key (`Project.name`).
    pub project: String,
    /// The agent's session id: what the item belongs to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The tab's name then, for when the session is gone.
    pub tab_name: String,
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<PendingReply>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dismissed: Option<Dismissal>,
}

impl InboxItem {
    pub fn is_open(&self) -> bool {
        self.dismissed.is_none()
    }

    /// Whether it's from session `session_id` of `project`.
    pub fn is_from(&self, project: &str, session_id: Option<&str>) -> bool {
        self.project == project && session_id.is_some() && self.session_id.as_deref() == session_id
    }
}

/// A new item's id: `i-` and eight hex digits.
pub fn new_id() -> String {
    let simple = uuid::Uuid::new_v4().simple().to_string();
    format!("i-{}", &simple[..8])
}

/// `text`'s first line, trimmed and cut to [`TITLE_MAX`] characters.
pub fn clean_title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty());
    let line = line.unwrap_or_default();
    match line.char_indices().nth(TITLE_MAX) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line.to_string(),
    }
}

/// `text` cut to [`BODY_MAX`] bytes (on a character boundary), trimmed.
pub fn clean_body(text: &str) -> String {
    let text = text.trim();
    if text.len() <= BODY_MAX {
        return text.to_string();
    }
    let mut end = BODY_MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…", &text[..end])
}

/// A change to the store. Changes are applied to a fresh read of the file,
/// so two instances never undo each other's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// Add an item. A permission item first closes the session's open one.
    Add(InboxItem),
    /// Close open items.
    Dismiss {
        ids: Vec<String>,
        how: DismissedBy,
        reply: Option<String>,
        at: u64,
    },
    /// Reopen a closed item.
    Restore { id: String },
    /// Set or clear an open item's pending reply.
    SetReply {
        id: String,
        reply: Option<PendingReply>,
    },
    /// Drop items closed longer than `keep` seconds ago.
    Prune { keep: u64, now: u64 },
}

/// `inbox.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxStore {
    /// Oldest first.
    pub items: Vec<InboxItem>,
}

/// `$XDG_STATE_HOME/wrk/inbox.json` (default `~/.local/state/wrk/inbox.json`).
pub fn store_path() -> PathBuf {
    crate::store::xdg_dir("XDG_STATE_HOME", ".local/state").join("inbox.json")
}

impl InboxStore {
    pub fn load_from(path: &Path) -> Result<InboxStore> {
        match std::fs::read_to_string(path) {
            Ok(text) if text.trim().is_empty() => Ok(InboxStore::default()),
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(InboxStore::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Write the store to `path` atomically (a temporary file renamed over it).
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).context("serializing inbox.json")?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text + "\n").with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&InboxItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Apply `op`; returns whether anything changed.
    pub fn apply(&mut self, op: &Op) -> bool {
        match op {
            Op::Add(item) => {
                if self.get(&item.id).is_some() {
                    return false;
                }
                if item.kind == ItemKind::Permission {
                    for old in self.items.iter_mut().filter(|i| {
                        i.is_open()
                            && i.kind == ItemKind::Permission
                            && i.is_from(&item.project, item.session_id.as_deref())
                    }) {
                        old.dismissed = Some(Dismissal {
                            at: item.created_at,
                            how: DismissedBy::PermissionAnswered,
                            reply: None,
                        });
                    }
                }
                self.items.push(item.clone());
                true
            }
            Op::Dismiss {
                ids,
                how,
                reply,
                at,
            } => {
                let mut changed = false;
                for item in self
                    .items
                    .iter_mut()
                    .filter(|i| i.is_open() && ids.contains(&i.id))
                {
                    item.dismissed = Some(Dismissal {
                        at: *at,
                        how: *how,
                        reply: reply.clone(),
                    });
                    item.reply = None;
                    changed = true;
                }
                changed
            }
            Op::Restore { id } => match self.items.iter_mut().find(|i| &i.id == id) {
                Some(item) if !item.is_open() => {
                    item.dismissed = None;
                    true
                }
                _ => false,
            },
            Op::SetReply { id, reply } => {
                match self.items.iter_mut().find(|i| &i.id == id && i.is_open()) {
                    Some(item) if item.reply != *reply => {
                        item.reply = reply.clone();
                        true
                    }
                    _ => false,
                }
            }
            Op::Prune { keep, now } => {
                let before = self.items.len();
                self.items.retain(|i| {
                    i.dismissed
                        .as_ref()
                        .is_none_or(|d| now.saturating_sub(d.at) <= *keep)
                });
                self.items.len() != before
            }
        }
    }

    /// The open items, oldest first.
    pub fn open(&self) -> impl Iterator<Item = &InboxItem> {
        self.items.iter().filter(|i| i.is_open())
    }

    /// Session `session_id` of `project`'s open items, oldest first.
    pub fn open_from<'a>(
        &'a self,
        project: &'a str,
        session_id: Option<&'a str>,
    ) -> impl Iterator<Item = &'a InboxItem> + 'a {
        self.open().filter(move |i| i.is_from(project, session_id))
    }
}

/// An exclusive `flock` on `<store>.lock`, held until dropped.
struct FileLock(File);

impl FileLock {
    fn take(store: &Path) -> Result<FileLock> {
        if let Some(parent) = store.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let path = store.with_extension("json.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        use std::os::fd::AsRawFd;
        // SAFETY: `file` is open for the duration of the call.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("locking {}", path.display()));
        }
        Ok(FileLock(file))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // SAFETY: the file is still open; closing it would unlock anyway.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// What's known of the file as last read or written, to notice another
/// instance's writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

/// The item jumped to from the list: closed as [`DismissedBy::Answered`] by
/// the session's next prompt, if that comes before `until`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arm {
    pub item: String,
    pub until: Instant,
}

/// A notification banner posted for a batch of items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerRef {
    pub batch: u64,
    /// The banner's id.
    pub id: u64,
    /// The items it stands for; it's taken down once none is open.
    pub items: Vec<String>,
}

/// The app's inbox: the store, where it lives, and what's only in memory.
#[derive(Debug)]
pub struct Inbox {
    pub enabled: bool,
    pub config: InboxConfig,
    pub store: InboxStore,
    /// The file; `None` keeps the inbox in memory (tests).
    path: Option<PathBuf>,
    seen: Option<Stamp>,
    next_reload: Instant,
    next_prune: Instant,
    /// Bumped on every change, so views know to rebuild.
    pub generation: u64,
    /// By (project, session id): the item jumped to.
    pub arms: HashMap<(String, String), Arm>,
    /// By tab (`WRK_TAB`): when its current turn's prompt was sent.
    pub turns: HashMap<String, u64>,
    /// By tab: when its agent last reported `session` or `stopped`, the sign
    /// that it's ready for a prompt.
    pub ready: HashMap<String, Instant>,
    /// By item: since when its pending reply has been waiting this run.
    pub waiting: HashMap<String, Instant>,
    /// The banner for each tab's current batch (and its permission prompt).
    pub banners: HashMap<String, BannerRef>,
    /// The last failure to read or write the file.
    pub error: Option<String>,
}

impl Inbox {
    /// The inbox in `inbox.json`; in memory only under test.
    pub fn new(config: &InboxConfig) -> (Inbox, Option<String>) {
        let path = (!cfg!(test)).then(store_path);
        Inbox::at(config, path)
    }

    /// The inbox kept in `path` (`None`: in memory only).
    pub fn at(config: &InboxConfig, path: Option<PathBuf>) -> (Inbox, Option<String>) {
        let now = Instant::now();
        let mut inbox = Inbox {
            enabled: config.enabled(),
            config: config.clone(),
            store: InboxStore::default(),
            path,
            seen: None,
            next_reload: now,
            next_prune: now,
            generation: 0,
            arms: HashMap::new(),
            turns: HashMap::new(),
            ready: HashMap::new(),
            waiting: HashMap::new(),
            banners: HashMap::new(),
            error: None,
        };
        let warning = inbox.reload().err().map(|e| format!("inbox: {e:#}"));
        (inbox, warning)
    }

    /// Read the file again.
    fn reload(&mut self) -> Result<bool> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        let seen = stamp(path);
        let store = InboxStore::load_from(path)?;
        self.seen = seen;
        if store == self.store {
            return Ok(false);
        }
        self.store = store;
        self.generation += 1;
        Ok(true)
    }

    /// Apply `op` and save: under the file's lock, to a fresh read of it.
    /// Returns whether anything changed.
    pub fn apply(&mut self, op: Op) -> Result<bool> {
        let Some(path) = self.path.clone() else {
            let changed = self.store.apply(&op);
            if changed {
                self.generation += 1;
            }
            return Ok(changed);
        };
        let _lock = FileLock::take(&path)?;
        let mut store = InboxStore::load_from(&path)?;
        let changed = store.apply(&op);
        if changed {
            store.save_to(&path)?;
        }
        self.seen = stamp(&path);
        if store != self.store {
            self.store = store;
            self.generation += 1;
        }
        Ok(changed)
    }

    /// Each tick: pick up another instance's changes (at most once a second)
    /// and prune now and then. Returns whether the items changed.
    pub fn poll(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if now >= self.next_reload {
            self.next_reload = now + RELOAD_EVERY;
            if let Some(path) = &self.path
                && stamp(path) != self.seen
            {
                match self.reload() {
                    Ok(c) => {
                        changed |= c;
                        self.error = None;
                    }
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            }
        }
        if now >= self.next_prune {
            self.next_prune = now + PRUNE_EVERY;
            let prune = Op::Prune {
                keep: self.config.keep().as_secs(),
                now: now_secs(),
            };
            let needed = self.store.clone().apply(&prune);
            if needed {
                match self.apply(prune) {
                    Ok(c) => changed |= c,
                    Err(e) => self.error = Some(format!("{e:#}")),
                }
            }
        }
        // Arms that ran out.
        self.arms.retain(|_, arm| arm.until > now);
        changed
    }

    /// Open items.
    pub fn open_count(&self) -> usize {
        self.store.open().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, session: &str) -> InboxItem {
        InboxItem {
            id: id.into(),
            created_at: 100,
            batch: 90,
            project: "p".into(),
            session_id: Some(session.into()),
            tab_name: "main".into(),
            title: format!("question {id}"),
            ..Default::default()
        }
    }

    fn dismiss(ids: &[&str], how: DismissedBy, at: u64) -> Op {
        Op::Dismiss {
            ids: ids.iter().map(|s| s.to_string()).collect(),
            how,
            reply: None,
            at,
        }
    }

    #[test]
    fn titles_and_bodies_are_cleaned() {
        assert_eq!(clean_title("\n  Pick one \nmore"), "Pick one");
        let long = "x".repeat(TITLE_MAX + 10);
        assert_eq!(clean_title(&long).chars().count(), TITLE_MAX + 1);
        assert_eq!(clean_body("  body \n"), "body");
        let big = "é".repeat(BODY_MAX);
        assert!(clean_body(&big).len() <= BODY_MAX + 4);
        assert!(new_id().starts_with("i-"));
        assert_eq!(new_id().len(), 10);
    }

    #[test]
    fn ops_add_dismiss_restore_and_prune() {
        let mut store = InboxStore::default();
        assert!(store.apply(&Op::Add(item("a", "s1"))));
        assert!(!store.apply(&Op::Add(item("a", "s1"))), "same id twice");
        assert!(store.apply(&Op::Add(item("b", "s1"))));
        assert_eq!(store.open_from("p", Some("s1")).count(), 2);
        assert_eq!(store.open_from("p", None).count(), 0);

        assert!(store.apply(&Op::SetReply {
            id: "a".into(),
            reply: Some(PendingReply {
                text: "yes".into(),
                ..Default::default()
            }),
        }));
        assert!(store.apply(&dismiss(&["a"], DismissedBy::Replied, 200)));
        assert!(!store.apply(&dismiss(&["a"], DismissedBy::Dismissed, 300)));
        let a = store.get("a").unwrap();
        assert_eq!(a.dismissed.as_ref().unwrap().how, DismissedBy::Replied);
        assert!(a.reply.is_none(), "closing drops a pending reply");

        assert!(store.apply(&Op::Restore { id: "a".into() }));
        assert!(!store.apply(&Op::Restore { id: "a".into() }));
        assert!(store.apply(&dismiss(&["a"], DismissedBy::Dismissed, 200)));

        // Pruning drops only items closed longer ago than `keep`.
        assert!(!store.apply(&Op::Prune { keep: 50, now: 240 }));
        assert!(store.apply(&Op::Prune { keep: 50, now: 260 }));
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].id, "b");
    }

    #[test]
    fn a_permission_item_replaces_the_sessions_open_one() {
        let mut store = InboxStore::default();
        let permission = |id: &str, session: &str| InboxItem {
            kind: ItemKind::Permission,
            ..item(id, session)
        };
        store.apply(&Op::Add(item("q", "s1")));
        store.apply(&Op::Add(permission("p1", "s1")));
        store.apply(&Op::Add(permission("other", "s2")));
        store.apply(&Op::Add(permission("p2", "s1")));
        let open: Vec<&str> = store.open().map(|i| i.id.as_str()).collect();
        assert_eq!(open, ["q", "other", "p2"]);
        assert_eq!(
            store.get("p1").unwrap().dismissed.as_ref().unwrap().how,
            DismissedBy::PermissionAnswered
        );
    }

    #[test]
    fn the_store_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inbox.json");
        let mut store = InboxStore::default();
        store.apply(&Op::Add(item("a", "s1")));
        store.apply(&dismiss(&["a"], DismissedBy::Resolved, 5));
        store.apply(&Op::Add(InboxItem {
            body: "body".into(),
            kind: ItemKind::Permission,
            ..item("b", "s2")
        }));
        store.save_to(&path).unwrap();
        assert_eq!(InboxStore::load_from(&path).unwrap(), store);
        assert_eq!(
            InboxStore::load_from(&dir.path().join("missing.json")).unwrap(),
            InboxStore::default()
        );
    }

    #[test]
    fn two_instances_on_one_file_see_each_others_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state").join("inbox.json");
        let config = InboxConfig::default();
        let (mut tui, warning) = Inbox::at(&config, Some(path.clone()));
        assert!(warning.is_none());
        let (mut gui, _) = Inbox::at(&config, Some(path.clone()));

        tui.apply(Op::Add(item("a", "s1"))).unwrap();
        // The other instance's own change applies on top of the file, so it
        // doesn't undo the first one's.
        gui.apply(Op::Add(item("b", "s1"))).unwrap();
        assert_eq!(gui.store.items.len(), 2);

        // The first picks the second's change up on its next poll. (The
        // stamp compares the mtime and length; the add changed the length.)
        assert!(tui.poll(Instant::now() + RELOAD_EVERY));
        assert_eq!(tui.store.items.len(), 2);

        gui.apply(dismiss(&["a"], DismissedBy::Dismissed, 7))
            .unwrap();
        tui.apply(Op::Restore { id: "b".into() }).unwrap();
        assert!(
            !tui.store.get("a").unwrap().is_open(),
            "applied to a fresh read"
        );
    }

    #[test]
    fn arms_run_out() {
        let (mut inbox, _) = Inbox::at(&InboxConfig::default(), None);
        let now = Instant::now();
        inbox.arms.insert(
            ("p".into(), "s1".into()),
            Arm {
                item: "a".into(),
                until: now + Duration::from_secs(5),
            },
        );
        inbox.poll(now);
        assert_eq!(inbox.arms.len(), 1);
        inbox.poll(now + Duration::from_secs(6));
        assert!(inbox.arms.is_empty());
    }
}
