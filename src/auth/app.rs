//! The app's side of sign-in callbacks: which session a link came from, and
//! opening it once its callback is being forwarded.

use anyhow::Result;
use wrk_plugin::proto::TransferResponse;

use super::{Forward, Note, callback_of};
use crate::transfer::PaneRef;
use crate::{App, Focus, ipc, is_web_link, open_url, plugin, push_error};

impl App {
    /// Open link `url`, shown in the `from` pane of the active project. A
    /// sign-in link whose callback is a loopback port, from a pane of a
    /// plugin that forwards callbacks, is opened once its callback is being
    /// carried to the pane's session.
    pub(crate) fn open_link(&mut self, url: &str, from: Focus) {
        let pane = self.active_project_name.clone().and_then(|key| {
            let session = self.sessions.get(&key)?;
            let pane = match from {
                Focus::Claude => PaneRef::Agent(session.active_claude_tab()?.status_id.clone()),
                Focus::Shell => PaneRef::Shell,
                Focus::Projects => return None,
            };
            Some((key, pane))
        });
        match pane {
            Some((key, pane)) => self.open_link_from(url, &key, &pane),
            None => open_url(url),
        }
    }

    /// Open `url` for pane `pane` of project `key`, forwarding its callback
    /// when it is a sign-in link and the pane is a plugin's that can.
    fn open_link_from(&mut self, url: &str, key: &str, pane: &PaneRef) {
        match callback_of(url).and_then(|callback| {
            let (plugin, project, session_id, to) = self.forward_source(key, pane)?;
            Some(Forward {
                plugin,
                project,
                session_id,
                callback,
                url: url.to_string(),
                to,
            })
        }) {
            Some(forward) => {
                let plugin = forward.plugin.clone();
                self.plugins
                    .submit(&plugin, plugin::Job::Forward(Box::new(forward)));
            }
            None => open_url(url),
        }
    }

    /// The plugin that runs `pane` of project `key` and forwards its
    /// callbacks, with what to ask it: the project, the pane's session, and
    /// how to name the pane. `None` for a pane on this machine.
    fn forward_source(
        &self,
        key: &str,
        pane: &PaneRef,
    ) -> Option<(
        String,
        wrk_plugin::proto::ProjectPayload,
        Option<String>,
        String,
    )> {
        let project = self.project(key)?;
        let plugin = project.plugin.clone()?;
        if !self.plugins.caps(&plugin).is_some_and(|c| c.forward) {
            return None;
        }
        let session = self.sessions.get(key)?;
        let label = self.project_label(key);
        let (session_id, to) = match pane {
            PaneRef::Agent(status_id) => {
                let tab = session
                    .claude_tabs()
                    .find(|t| &t.status_id == status_id && t.pane.is_some())?;
                (tab.session_id.clone(), format!("{label} · {}", tab.name))
            }
            PaneRef::Shell if session.shell.is_some() && session.shell_remote => {
                (session.shell_for.clone(), format!("{label}'s shell"))
            }
            PaneRef::Shell => return None,
        };
        Some((plugin, plugin::payload(project), session_id, to))
    }

    /// A session asked for a link to be opened (`wrk browse`, or its plugin).
    pub(crate) fn handle_browse(&mut self, browse: ipc::BrowseRequest) {
        if !is_web_link(&browse.url) {
            push_error(
                &mut self.error,
                format!("a session asked to open {}: not a web link", browse.url),
            );
            return;
        }
        let from_tab = browse.tab.as_deref().and_then(|tab| {
            self.sessions.iter().find_map(|(key, session)| {
                session
                    .claude_tabs()
                    .any(|t| t.status_id == tab)
                    .then(|| (key.clone(), PaneRef::Agent(tab.to_string())))
            })
        });
        let from = from_tab.or_else(|| {
            browse
                .tab
                .is_none()
                .then_some(browse.project.as_deref())
                .flatten()
                .filter(|key| self.sessions.contains_key(*key))
                .map(|key| (key.to_string(), PaneRef::Shell))
        });
        match from {
            Some((key, pane)) => self.open_link_from(&browse.url, &key, &pane),
            None => open_url(&browse.url),
        }
    }

    /// The plugin answered how to reach a sign-in callback's port: listen for
    /// it here, then open the link (even when that failed, so the person
    /// still sees the sign-in page and wrk's reason why the callback won't
    /// arrive).
    pub(crate) fn finish_forward(&mut self, forward: Forward, result: Result<TransferResponse>) {
        let port = forward.callback.port;
        match result.and_then(|resp| self.forwards.start(&forward, resp)) {
            Ok(()) => {
                self.info = Some(format!(
                    "passing the sign-in callback on port {port} to {}",
                    forward.to
                ));
            }
            Err(e) => push_error(
                &mut self.error,
                format!(
                    "the sign-in callback on port {port} can't reach {}: {e:#}",
                    forward.to
                ),
            ),
        }
        open_url(&forward.url);
    }

    /// Show what became of forwarded callbacks. Returns whether anything did.
    pub(crate) fn tick_forwards(&mut self) -> bool {
        let notes = self.forwards.take_notes();
        let happened = !notes.is_empty();
        for note in notes {
            match note {
                Note::Passed { to } => {
                    self.info = Some(format!("passed the sign-in callback to {to}"));
                }
                Note::Failed { to, error } => push_error(
                    &mut self.error,
                    format!("the sign-in callback didn't reach {to}: {error}"),
                ),
            }
        }
        happened
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::api::tests::{BODY, open_app};
    use crate::plugin::{Capabilities, PluginHost};
    use crate::settings::PluginConfig;
    use crate::take_opened;

    /// [`open_app`]'s project `p` as plugin `p`'s, served by an in-process
    /// fake plugin with `caps` (its `forward` command is `cat`).
    fn plugin_app(dir: &Path, caps: Capabilities) -> App {
        let mut app = open_app(dir);
        app.store.projects[0].plugin = Some("p".into());
        let socket = dir.join("p.sock");
        let _ = crate::plugin::tests::spawn_fake(&socket, caps);
        let config = PluginConfig {
            socket: Some(socket.display().to_string()),
            command: None,
            startup_timeout: Some(5),
            request_timeout: Some(5),
        };
        app.plugins = PluginHost::new(BTreeMap::from([("p".to_string(), config)]), dir.into());
        app.plugins.learn_caps("p", caps);
        take_opened();
        app
    }

    fn forwarding() -> Capabilities {
        Capabilities {
            forward: true,
            ..Default::default()
        }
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

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn sign_in(port: u16) -> String {
        format!(
            "https://auth.example.com/authorize?client_id=c&redirect_uri=\
             http%3A%2F%2Flocalhost%3A{port}%2Fcallback&state=s"
        )
    }

    #[test]
    fn a_sign_in_link_from_a_plugin_tab_has_its_callback_forwarded_then_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), forwarding());
        let port = free_port();
        let url = sign_in(port);
        app.open_link(&url, Focus::Claude);
        // Not yet: the link opens once the callback has somewhere to go.
        assert!(take_opened().is_empty());
        finish_job(&mut app);
        assert_eq!(take_opened(), [url]);
        assert!(
            app.info.as_deref().unwrap().contains("p · main"),
            "{:?} {:?}",
            app.info,
            app.error
        );

        // The browser comes back: the fake's `cat` stands in for the port in
        // the session, so the request comes back as the answer.
        let mut browser = TcpStream::connect(("127.0.0.1", port)).unwrap();
        browser
            .write_all(b"GET /callback?code=abc HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        browser.shutdown(Shutdown::Write).unwrap();
        let mut answer = String::new();
        browser.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("GET /callback?code=abc"), "{answer}");

        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.tick_forwards() {
            assert!(Instant::now() < deadline, "no note came");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            app.info.as_deref(),
            Some("passed the sign-in callback to p · main")
        );
    }

    #[test]
    fn other_links_and_local_panes_open_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), forwarding());
        app.open_link("https://github.com/o/r/pull/1", Focus::Claude);
        assert_eq!(take_opened(), ["https://github.com/o/r/pull/1"]);
        // The shell here is a local one.
        let url = sign_in(free_port());
        app.open_link(&url, Focus::Shell);
        assert_eq!(take_opened(), std::slice::from_ref(&url));
        assert!(app.plugins.try_recv().is_none());

        // A plugin that doesn't forward.
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), Capabilities::default());
        app.open_link(&url, Focus::Claude);
        assert_eq!(take_opened(), std::slice::from_ref(&url));

        // Nor a project of this machine.
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        take_opened();
        app.open_link(&url, Focus::Claude);
        assert_eq!(take_opened(), [url]);
    }

    #[test]
    fn a_busy_port_is_reported_and_the_link_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), forwarding());
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = sign_in(taken.local_addr().unwrap().port());
        app.open_link(&url, Focus::Claude);
        finish_job(&mut app);
        assert_eq!(take_opened(), [url]);
        assert!(
            app.error
                .as_deref()
                .unwrap()
                .contains("can't reach p · main"),
            "{:?}",
            app.error
        );
    }

    #[test]
    fn browse_requests_open_links_for_their_tab() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), forwarding());
        let port = free_port();
        let url = sign_in(port);
        // From the tab in the background: still that tab's session.
        app.handle_browse(ipc::BrowseRequest {
            tab: Some("t-side".into()),
            project: Some("p".into()),
            url: url.clone(),
        });
        finish_job(&mut app);
        assert_eq!(take_opened(), std::slice::from_ref(&url));
        assert!(
            app.info.as_deref().unwrap().contains("p · side"),
            "{:?}",
            app.info
        );

        // An unknown tab, or a local shell: just opened.
        let other = sign_in(free_port());
        app.handle_browse(ipc::BrowseRequest {
            tab: Some("gone".into()),
            project: None,
            url: other.clone(),
        });
        app.handle_browse(ipc::BrowseRequest {
            tab: None,
            project: Some("p".into()),
            url: other.clone(),
        });
        assert_eq!(take_opened(), [other.clone(), other]);

        app.handle_browse(ipc::BrowseRequest {
            tab: None,
            project: None,
            url: "file:///etc/passwd".into(),
        });
        assert!(take_opened().is_empty());
        assert!(app.error.as_deref().unwrap().contains("not a web link"));
    }
}
