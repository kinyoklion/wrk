//! Notification banners. Anything that can reach wrk's socket — a widget, a
//! hook, a script (`wrk api banner`) — can post one. The newest shows on the
//! screen's top row (over the pane borders, so nothing resizes) until it's
//! opened, dismissed, or its `ttl` runs out; opening one shows what it points
//! at (a session, a project, or a widget).
//!
//! Each frontend may also show them as desktop notifications while wrk isn't
//! focused (`[notifications] desktop`): the list records what was posted and
//! what was taken down as [`DesktopEvent`]s, which the frontend drains
//! ([`Notifications::take_desktop_events`]) and passes on — the TUI as the
//! terminal's own notification sequences ([`crate::desktop`]), the window
//! through the platform's notification service.

use std::time::{Duration, Instant};

use crate::ipc::BannerRequest;

/// The banner's rightmost cells (` ✕ `): a click there dismisses instead of
/// opening.
pub const CLOSE_HIT_WIDTH: u16 = 3;

/// At most this many notifications are kept; posting past it drops the oldest,
/// so a chatty widget can't grow the queue without bound.
const MAX_QUEUED: usize = 50;

/// What activating a notification opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotifyTarget {
    /// A session id, as `wrk api sessions` lists it.
    Session(String),
    Project(String),
    Widget(String),
    /// An inbox item, by id: opens the inbox on it.
    Inbox(String),
    /// Nothing: activating it just dismisses it.
    None,
}

#[derive(Debug, Clone)]
pub struct Notification {
    pub id: u64,
    pub title: String,
    pub body: Option<String>,
    pub target: NotifyTarget,
    pub expires: Option<Instant>,
}

impl Notification {
    /// The banner text: `title — body`, on one line.
    pub fn text(&self) -> String {
        let one_line = |s: &str| -> String {
            s.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect()
        };
        match &self.body {
            Some(body) if !body.trim().is_empty() => {
                format!("{} — {}", one_line(&self.title), one_line(body))
            }
            _ => one_line(&self.title),
        }
    }
}

/// What a desktop notification should follow: a banner went up, or came
/// down (opened, dismissed, expired, or pushed out of the queue).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    Posted {
        id: u64,
        title: String,
        body: Option<String>,
        /// The banner's `ttl`, for a notification that can expire with it.
        ttl: Option<Duration>,
    },
    Withdrawn(u64),
}

/// Events kept for a frontend that never drains them (tests, a frontend with
/// desktop notifications off) before the oldest are dropped.
const MAX_DESKTOP_EVENTS: usize = 200;

/// The posted notifications, oldest first.
#[derive(Debug, Default)]
pub struct Notifications {
    list: Vec<Notification>,
    next_id: u64,
    desktop: Vec<DesktopEvent>,
}

impl Notifications {
    /// Queue a notification; returns its id (for `dismiss`).
    pub fn push(&mut self, req: BannerRequest, now: Instant) -> u64 {
        let ttl = req.ttl.map(Duration::from_secs);
        let target = match (req.session, req.project, req.widget) {
            (Some(s), _, _) => NotifyTarget::Session(s),
            (None, Some(p), _) => NotifyTarget::Project(p),
            (None, None, Some(w)) => NotifyTarget::Widget(w),
            (None, None, None) => NotifyTarget::None,
        };
        self.push_to(req.title, req.body, target, ttl, now)
    }

    /// Queue a notification pointing at `target`; returns its id.
    pub fn push_to(
        &mut self,
        title: String,
        body: Option<String>,
        target: NotifyTarget,
        ttl: Option<Duration>,
        now: Instant,
    ) -> u64 {
        self.next_id += 1;
        self.record(DesktopEvent::Posted {
            id: self.next_id,
            title: title.clone(),
            body: body.clone().filter(|b| !b.trim().is_empty()),
            ttl,
        });
        self.list.push(Notification {
            id: self.next_id,
            title,
            body,
            target,
            expires: ttl.map(|ttl| now + ttl),
        });
        if self.list.len() > MAX_QUEUED {
            let dropped = self.list.remove(0);
            self.record(DesktopEvent::Withdrawn(dropped.id));
        }
        self.next_id
    }

    fn record(&mut self, event: DesktopEvent) {
        self.desktop.push(event);
        if self.desktop.len() > MAX_DESKTOP_EVENTS {
            self.desktop.remove(0);
        }
    }

    /// What was posted and taken down since the last call, in order.
    pub fn take_desktop_events(&mut self) -> Vec<DesktopEvent> {
        std::mem::take(&mut self.desktop)
    }

    /// The one on screen.
    pub fn newest(&self) -> Option<&Notification> {
        self.list.last()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Take the one on screen (to open or dismiss it); the next newest shows.
    pub fn pop_newest(&mut self) -> Option<Notification> {
        let n = self.list.pop()?;
        self.record(DesktopEvent::Withdrawn(n.id));
        Some(n)
    }

    /// Take notification `id` out of the queue (to open it), wherever it is.
    pub fn take(&mut self, id: u64) -> Option<Notification> {
        let at = self.list.iter().position(|n| n.id == id)?;
        let n = self.list.remove(at);
        self.record(DesktopEvent::Withdrawn(id));
        Some(n)
    }

    /// Remove notification `id`; returns whether it was still queued.
    pub fn dismiss(&mut self, id: u64) -> bool {
        self.take(id).is_some()
    }

    /// Drop the notifications whose `ttl` has run out.
    pub fn expire(&mut self, now: Instant) {
        let (gone, kept) = std::mem::take(&mut self.list)
            .into_iter()
            .partition(|n| n.expires.is_some_and(|t| t <= now));
        self.list = kept;
        for n in gone {
            self.record(DesktopEvent::Withdrawn(n.id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(title: &str) -> BannerRequest {
        BannerRequest {
            title: title.into(),
            body: None,
            session: None,
            project: None,
            widget: None,
            ttl: None,
        }
    }

    #[test]
    fn newest_shows_and_popping_reveals_the_next() {
        let now = Instant::now();
        let mut n = Notifications::default();
        let a = n.push(req("first"), now);
        let b = n.push(req("second"), now);
        assert_ne!(a, b);
        assert_eq!(n.newest().unwrap().title, "second");
        assert_eq!(n.pop_newest().unwrap().id, b);
        assert_eq!(n.newest().unwrap().id, a);
        assert!(n.dismiss(a));
        assert!(!n.dismiss(a), "already gone");
        assert!(n.is_empty());
    }

    #[test]
    fn the_target_prefers_session_then_project_then_widget() {
        let now = Instant::now();
        let mut n = Notifications::default();
        n.push(
            BannerRequest {
                session: Some("tab1".into()),
                project: Some("wrk".into()),
                ..req("x")
            },
            now,
        );
        assert_eq!(
            n.newest().unwrap().target,
            NotifyTarget::Session("tab1".into())
        );
        n.push(
            BannerRequest {
                project: Some("wrk".into()),
                widget: Some("prs".into()),
                ..req("x")
            },
            now,
        );
        assert_eq!(
            n.newest().unwrap().target,
            NotifyTarget::Project("wrk".into())
        );
        n.push(req("x"), now);
        assert_eq!(n.newest().unwrap().target, NotifyTarget::None);
    }

    #[test]
    fn a_ttl_expires_it() {
        let now = Instant::now();
        let mut n = Notifications::default();
        n.push(
            BannerRequest {
                ttl: Some(5),
                ..req("brief")
            },
            now,
        );
        n.push(req("sticky"), now);
        n.expire(now + Duration::from_secs(4));
        assert_eq!(n.len(), 2);
        n.expire(now + Duration::from_secs(5));
        assert_eq!(n.len(), 1);
        assert_eq!(n.newest().unwrap().title, "sticky");
    }

    #[test]
    fn the_queue_is_bounded() {
        let now = Instant::now();
        let mut n = Notifications::default();
        for i in 0..MAX_QUEUED + 5 {
            n.push(req(&format!("n{i}")), now);
        }
        assert_eq!(n.len(), MAX_QUEUED);
        assert_eq!(n.newest().unwrap().title, format!("n{}", MAX_QUEUED + 4));
    }

    #[test]
    fn desktop_events_follow_posting_and_taking_down() {
        let now = Instant::now();
        let mut n = Notifications::default();
        let a = n.push(
            BannerRequest {
                body: Some("all green".into()),
                ttl: Some(30),
                ..req("CI")
            },
            now,
        );
        let b = n.push(
            BannerRequest {
                body: Some("  ".into()),
                ..req("waiting")
            },
            now,
        );
        let c = n.push(req("third"), now);
        let d = n.push(req("fourth"), now);
        assert_eq!(
            n.take_desktop_events()[..2],
            [
                DesktopEvent::Posted {
                    id: a,
                    title: "CI".into(),
                    body: Some("all green".into()),
                    ttl: Some(Duration::from_secs(30)),
                },
                DesktopEvent::Posted {
                    id: b,
                    title: "waiting".into(),
                    body: None,
                    ttl: None,
                },
            ]
        );
        assert!(n.take_desktop_events().is_empty(), "drained");

        // Opened, dismissed, taken, expired: each withdraws its own.
        assert_eq!(n.pop_newest().unwrap().id, d);
        assert!(n.dismiss(b));
        assert_eq!(n.take(c).unwrap().id, c);
        assert!(n.take(c).is_none());
        n.expire(now + Duration::from_secs(30));
        assert!(n.is_empty());
        assert_eq!(
            n.take_desktop_events(),
            [
                DesktopEvent::Withdrawn(d),
                DesktopEvent::Withdrawn(b),
                DesktopEvent::Withdrawn(c),
                DesktopEvent::Withdrawn(a),
            ]
        );
    }

    #[test]
    fn undrained_desktop_events_are_bounded() {
        let now = Instant::now();
        let mut n = Notifications::default();
        for i in 0..MAX_DESKTOP_EVENTS + 10 {
            n.push(req(&format!("n{i}")), now);
        }
        let events = n.take_desktop_events();
        assert_eq!(events.len(), MAX_DESKTOP_EVENTS);
        // The queue's own overflow withdraws the oldest banner too.
        let last = (MAX_DESKTOP_EVENTS + 10 - MAX_QUEUED) as u64;
        assert_eq!(events.last(), Some(&DesktopEvent::Withdrawn(last)));
    }

    #[test]
    fn banner_text_is_one_line() {
        let now = Instant::now();
        let mut n = Notifications::default();
        n.push(
            BannerRequest {
                body: Some("line one\nline two".into()),
                ..req("CI\tdone")
            },
            now,
        );
        assert_eq!(n.newest().unwrap().text(), "CI done — line one line two");
    }
}
