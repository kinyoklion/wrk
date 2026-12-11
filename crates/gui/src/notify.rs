//! Notification banners as the platform's own desktop notifications, while
//! the window isn't focused (`[notifications] desktop` in `settings.toml`).
//!
//! The core records banners posted and taken down
//! (`wrk::frontend::desktop_events`); [`Workspace::tick`] hands them to a
//! [`DesktopNotifier`]. Activating a notification comes back through
//! [`DesktopNotifier::activated`]: the window raises and opens the banner's
//! target, as opening the banner does.
//!
//! * Linux (and the BSDs): freedesktop notifications over the session D-Bus.
//!   A banner's `ttl` is the notification's timeout, and taking the banner
//!   down closes it (`CloseNotification`).
//! * macOS: the notification center (`NSUserNotification`, through
//!   `mac-notification-sys`), only when wrk-gui runs from an app bundle: the
//!   notification is posted as the bundle's app, and an unbundled binary
//!   (a source install) would have to pose as another one. It can neither
//!   expire nor withdraw one.
//!
//! Everything talks to the platform on threads of its own, never the UI's:
//! a notification daemon that's slow or missing never stalls a frame.
//!
//! [`Workspace::tick`]: crate::workspace::Workspace

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// A notification to show.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The banner's id in the core.
    pub id: u64,
    pub title: String,
    pub body: Option<String>,
    /// How long it may stay up (the notification center can't expire one).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub ttl: Option<Duration>,
}

enum Command {
    Show(Shown),
    /// Take one down (the notification center can't).
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Withdraw(u64),
}

/// The platform's notifications, driven from a worker thread.
pub struct DesktopNotifier {
    commands: Sender<Command>,
    activated: Receiver<u64>,
}

impl DesktopNotifier {
    /// Start the worker. It connects to the platform lazily, on the first
    /// notification, so a window that never shows one never connects.
    pub fn start() -> Self {
        let (commands, command_rx) = channel();
        let (activated_tx, activated) = channel();
        std::thread::Builder::new()
            .name("wrk-notify".into())
            .spawn(move || platform::run(command_rx, activated_tx))
            .ok();
        Self {
            commands,
            activated,
        }
    }

    pub fn show(&self, shown: Shown) {
        let _ = self.commands.send(Command::Show(shown));
    }

    /// Take down banner `id`'s notification, where the platform can (a no-op
    /// for one never shown).
    pub fn withdraw(&self, id: u64) {
        let _ = self.commands.send(Command::Withdraw(id));
    }

    /// The banners whose notifications were activated since the last call.
    pub fn activated(&self) -> Vec<u64> {
        self.activated.try_iter().collect()
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod platform {
    //! `org.freedesktop.Notifications`: `Notify` returns the server's id for
    //! the notification, `CloseNotification` takes it down, and the
    //! `ActionInvoked` signal (the `default` action is a click on the
    //! notification itself) says it was activated.

    use std::collections::HashMap;
    use std::sync::mpsc::{Receiver, Sender};
    use std::sync::{Arc, Mutex};

    use zbus::blocking::{Connection, MessageIterator};
    use zbus::message::Type;
    use zbus::zvariant::Value;

    use super::{Command, Shown};

    const DEST: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    /// The server's id ↔ the banner's, for the notifications still up.
    type Ids = Arc<Mutex<HashMap<u32, u64>>>;

    pub fn run(commands: Receiver<Command>, activated: Sender<u64>) {
        run_on(commands, activated, Connection::session);
    }

    /// `run`, with the bus from `bus` (the session bus; a private one in
    /// tests).
    pub(super) fn run_on(
        commands: Receiver<Command>,
        activated: Sender<u64>,
        bus: impl Fn() -> zbus::Result<Connection>,
    ) {
        let mut conn: Option<Connection> = None;
        let ids: Ids = Arc::default();
        let mut failed = false;
        for command in commands {
            if conn.is_none() {
                if failed {
                    continue;
                }
                match bus().and_then(|c| listen(c, &ids, activated.clone())) {
                    Ok(c) => conn = Some(c),
                    Err(e) => {
                        // Said once: there's no notification service here.
                        log::warn!("desktop notifications unavailable: {e}");
                        failed = true;
                        continue;
                    }
                }
            }
            let Some(c) = conn.as_ref() else { continue };
            let result = match command {
                Command::Show(shown) => notify(c, &shown).map(|server_id| {
                    if let Ok(mut ids) = ids.lock() {
                        ids.insert(server_id, shown.id);
                    }
                }),
                Command::Withdraw(id) => {
                    let server_id = ids.lock().ok().and_then(|mut ids| {
                        let key = ids.iter().find(|(_, v)| **v == id).map(|(k, _)| *k)?;
                        ids.remove(&key);
                        Some(key)
                    });
                    match server_id {
                        Some(server_id) => close(c, server_id),
                        None => Ok(()),
                    }
                }
            };
            if let Err(e) = result {
                log::warn!("desktop notification: {e}");
            }
        }
    }

    /// Listen for the server's signals on `conn`.
    fn listen(conn: Connection, ids: &Ids, activated: Sender<u64>) -> zbus::Result<Connection> {
        let rule = zbus::MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(DEST)?
            .path(PATH)?
            .build();
        let signals = MessageIterator::for_match_rule(rule, &conn, None)?;
        let ids = Arc::clone(ids);
        std::thread::Builder::new()
            .name("wrk-notify-signals".into())
            .spawn(move || {
                for msg in signals {
                    let Ok(msg) = msg else { continue };
                    let header = msg.header();
                    let Some(member) = header.member() else {
                        continue;
                    };
                    match member.as_str() {
                        "ActionInvoked" => {
                            let Ok((server_id, action)) = msg.body().deserialize::<(u32, String)>()
                            else {
                                continue;
                            };
                            let id = ids.lock().ok().and_then(|ids| ids.get(&server_id).copied());
                            if let Some(id) = id
                                && action == "default"
                                && activated.send(id).is_err()
                            {
                                return;
                            }
                        }
                        "NotificationClosed" => {
                            if let Ok((server_id, _reason)) = msg.body().deserialize::<(u32, u32)>()
                                && let Ok(mut ids) = ids.lock()
                            {
                                ids.remove(&server_id);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| zbus::Error::Failure(e.to_string()))?;
        Ok(conn)
    }

    fn notify(conn: &Connection, shown: &Shown) -> zbus::Result<u32> {
        let mut hints: HashMap<&str, Value> = HashMap::new();
        // Ties it to the installed launcher (its name and icon).
        hints.insert("desktop-entry", Value::from("wrk-gui"));
        // -1: the server's default; else the banner's ttl.
        let timeout: i32 = shown
            .ttl
            .map_or(-1, |t| t.as_millis().clamp(1, i32::MAX as u128) as i32);
        let reply = conn.call_method(
            Some(DEST),
            PATH,
            Some(DEST),
            "Notify",
            &(
                "wrk",
                0u32,
                "wrk-gui",
                shown.title.as_str(),
                shown.body.as_deref().unwrap_or(""),
                vec!["default", "Open"],
                hints,
                timeout,
            ),
        )?;
        reply.body().deserialize::<u32>()
    }

    fn close(conn: &Connection, server_id: u32) -> zbus::Result<()> {
        conn.call_method(
            Some(DEST),
            PATH,
            Some(DEST),
            "CloseNotification",
            &(server_id,),
        )?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    //! The notification center. Each notification waits for its answer on a
    //! thread of its own (`wait_for_click`); a click activates it. A
    //! notification there can't be given an expiry or withdrawn.

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, Sender};

    use mac_notification_sys::{Notification, NotificationResponse};

    use super::Command;

    /// Notifications waiting for a click at once. One left in Notification
    /// Center keeps its thread until it's clicked or cleared, so past this
    /// they're sent without waiting (a click on one then does nothing).
    const MAX_WAITING: usize = 16;

    pub fn run(commands: Receiver<Command>, activated: Sender<u64>) {
        // `mac-notification-sys` posts as the app with the bundle id it's
        // given, and to do that replaces `-[NSBundle bundleIdentifier]` for
        // the whole process. With wrk-gui's own id that changes nothing; an
        // unbundled wrk-gui has none and would have to pose as another app
        // (the crate's default is Finder), so it shows no notifications.
        let Some(bundle) = crate::macos::bundle_identifier() else {
            log::info!("desktop notifications need wrk-gui to run from an app bundle");
            for _ in commands {}
            return;
        };
        if let Err(e) = mac_notification_sys::set_application(&bundle) {
            log::warn!("desktop notifications unavailable: {e}");
            for _ in commands {}
            return;
        }
        let waiting = Arc::new(AtomicUsize::new(0));
        for command in commands {
            let Command::Show(shown) = command else {
                continue;
            };
            let activated = activated.clone();
            let waiting = Arc::clone(&waiting);
            let _ = std::thread::Builder::new()
                .name("wrk-notify-wait".into())
                .spawn(move || {
                    let wait = waiting.fetch_add(1, Ordering::SeqCst) < MAX_WAITING;
                    let body = shown.body.clone().unwrap_or_default();
                    let response = Notification::new()
                        .title(&shown.title)
                        .message(&body)
                        .wait_for_click(wait)
                        .send();
                    waiting.fetch_sub(1, Ordering::SeqCst);
                    match response {
                        Ok(NotificationResponse::Click)
                        | Ok(NotificationResponse::ActionButton(_)) => {
                            let _ = activated.send(shown.id);
                        }
                        Ok(_) => {}
                        Err(e) => log::warn!("desktop notification: {e}"),
                    }
                });
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd", target_os = "macos")))]
mod platform {
    use std::sync::mpsc::{Receiver, Sender};

    use super::Command;

    /// No notification service wired up here: drop everything.
    pub fn run(commands: Receiver<Command>, _activated: Sender<u64>) {
        for _ in commands {}
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "freebsd")))]
mod tests {
    //! Against a private `dbus-daemon` serving a fake notification server.
    //! Skipped where there's no `dbus-daemon` to start.

    use std::collections::HashMap;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command as Process, Stdio};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use zbus::blocking::Connection;
    use zbus::blocking::connection::Builder;
    use zbus::zvariant::OwnedValue;

    use super::{Command, Shown, platform};

    #[derive(Debug, Clone, PartialEq)]
    enum Call {
        Notify {
            summary: String,
            body: String,
            actions: Vec<String>,
            timeout: i32,
            desktop_entry: Option<String>,
        },
        Close(u32),
    }

    struct Server {
        calls: Arc<Mutex<Vec<Call>>>,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Server {
        #[allow(clippy::too_many_arguments)]
        fn notify(
            &self,
            _app_name: String,
            _replaces_id: u32,
            _app_icon: String,
            summary: String,
            body: String,
            actions: Vec<String>,
            hints: HashMap<String, OwnedValue>,
            expire_timeout: i32,
        ) -> u32 {
            let desktop_entry = hints
                .get("desktop-entry")
                .and_then(|v| String::try_from(v.clone()).ok());
            let mut calls = self.calls.lock().unwrap();
            calls.push(Call::Notify {
                summary,
                body,
                actions,
                timeout: expire_timeout,
                desktop_entry,
            });
            100 + calls.len() as u32
        }

        fn close_notification(&self, id: u32) {
            self.calls.lock().unwrap().push(Call::Close(id));
        }
    }

    struct Daemon(Child);

    impl Drop for Daemon {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// A private bus: the daemon and its address.
    fn private_bus() -> Option<(Daemon, String)> {
        // Dropping it (on any early return) stops the daemon.
        let mut daemon = Daemon(
            Process::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?,
        );
        let mut line = String::new();
        BufReader::new(daemon.0.stdout.take()?)
            .read_line(&mut line)
            .ok()?;
        let address = line.trim().to_string();
        (!address.is_empty()).then_some((daemon, address))
    }

    fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = f() {
                return v;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn shows_activates_and_withdraws_over_dbus() {
        let Some((_daemon, address)) = private_bus() else {
            eprintln!("no dbus-daemon: skipped");
            return;
        };
        let calls = Arc::new(Mutex::new(Vec::new()));
        let server = Builder::address(address.as_str())
            .unwrap()
            .name("org.freedesktop.Notifications")
            .unwrap()
            .serve_at(
                "/org/freedesktop/Notifications",
                Server {
                    calls: Arc::clone(&calls),
                },
            )
            .unwrap()
            .build()
            .unwrap();

        let (commands, command_rx) = channel();
        let (activated_tx, activated) = channel();
        let client_address = address.clone();
        std::thread::spawn(move || {
            platform::run_on(command_rx, activated_tx, || {
                Builder::address(client_address.as_str())?.build()
            })
        });

        commands
            .send(Command::Show(Shown {
                id: 7,
                title: "CI passed".into(),
                body: Some("ready to merge".into()),
                ttl: Some(Duration::from_secs(5)),
            }))
            .unwrap();
        commands
            .send(Command::Show(Shown {
                id: 8,
                title: "waiting".into(),
                body: None,
                ttl: None,
            }))
            .unwrap();
        wait_for(|| (calls.lock().unwrap().len() == 2).then_some(()));
        assert_eq!(
            calls.lock().unwrap()[..],
            [
                Call::Notify {
                    summary: "CI passed".into(),
                    body: "ready to merge".into(),
                    actions: vec!["default".into(), "Open".into()],
                    timeout: 5000,
                    desktop_entry: Some("wrk-gui".into()),
                },
                Call::Notify {
                    summary: "waiting".into(),
                    body: String::new(),
                    actions: vec!["default".into(), "Open".into()],
                    timeout: -1,
                    desktop_entry: Some("wrk-gui".into()),
                },
            ]
        );

        // A click on the second (server id 102) activates banner 8; another
        // program's notification (id 5) is none of ours.
        let emit = |conn: &Connection, member: &str, id: u32| {
            if member == "ActionInvoked" {
                conn.emit_signal(
                    None::<()>,
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    member,
                    &(id, "default"),
                )
            } else {
                conn.emit_signal(
                    None::<()>,
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    member,
                    &(id, 2u32),
                )
            }
            .unwrap();
        };
        emit(&server, "ActionInvoked", 5);
        emit(&server, "ActionInvoked", 102);
        assert_eq!(activated.recv_timeout(Duration::from_secs(10)).unwrap(), 8);
        assert!(activated.try_recv().is_err());

        // The server closed the second itself; withdrawing it sends nothing,
        // withdrawing the first closes it.
        emit(&server, "NotificationClosed", 102);
        std::thread::sleep(Duration::from_millis(200));
        commands.send(Command::Withdraw(8)).unwrap();
        commands.send(Command::Withdraw(7)).unwrap();
        commands.send(Command::Withdraw(99)).unwrap();
        wait_for(|| (calls.lock().unwrap().len() == 3).then_some(()));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(calls.lock().unwrap()[2..], [Call::Close(101)]);
    }
}
