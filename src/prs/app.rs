//! The app's side of pull request tracking: recording a reported PR against
//! its tab's project and session, the event-loop tick, plugins' `list_prs`,
//! the sidebar markers and the `Alt+g` list.

use std::collections::HashMap;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use wrk_plugin::proto::{PullRequest, SessionPr};

use super::{PrMarker, PrRecord, PrRow, markers, now_secs};
use crate::ui::ModalState;
use crate::ui::prs::{PrListModal, PrListRow};
use crate::{App, Focus, Tab, ipc, plugin, push_error};

impl App {
    /// `wrk hook pr` saw the session in tab `report.tab` open a PR: record it
    /// against the tab's project and session (and poll its status at once).
    /// A report for a tab that's gone is dropped, like a stale status push.
    pub(crate) fn handle_pr_report(&mut self, report: ipc::PrReport) {
        if !self.prs.enabled {
            return;
        }
        let found = self.sessions.iter().find_map(|(key, session)| {
            session
                .claude_tabs()
                .find(|t| t.status_id == report.tab)
                .map(|t| (key.clone(), t.session_id.clone(), t.name.clone()))
        });
        let Some((project, tab_session, tab_name)) = found else {
            return;
        };
        let Some(pr) = PullRequest::from_url(report.url.trim(), now_secs()) else {
            return;
        };
        let label = format!("{}#{}", pr.repo, pr.number);
        let record = PrRecord {
            project,
            session_id: report.session_id.or(tab_session),
            tab_name,
            pr,
        };
        if self.prs.report(record) {
            self.info = Some(format!("pull request {label} recorded"));
            self.refresh_pr_list();
        }
    }

    /// Each event-loop pass: fold in finished status polls, poll again when
    /// due, and prune.
    pub(crate) fn tick_prs(&mut self) {
        if !self.prs.enabled {
            return;
        }
        let (changed, error) = self.prs.tick(Instant::now());
        if let Some(error) = error {
            push_error(&mut self.error, format!("pull requests: {error}"));
        }
        if changed {
            self.refresh_pr_list();
        }
    }

    /// Ask `plugin` for its sessions' PRs, if it reports them (on the same
    /// cadence as its project listing).
    pub(crate) fn poll_plugin_prs(&mut self, plugin: &str) {
        if self.prs.enabled && self.plugins.caps(plugin).is_some_and(|c| c.prs) {
            self.plugins.submit(plugin, plugin::Job::ListPrs);
        }
    }

    /// A plugin's `list_prs` answer arrived.
    pub(crate) fn apply_plugin_prs(
        &mut self,
        plugin: &str,
        result: anyhow::Result<Option<Vec<SessionPr>>>,
    ) {
        self.prs
            .set_plugin(plugin, result.map_err(|e| format!("{e:#}")));
        self.refresh_pr_list();
    }

    /// Whether `record`'s session is still around: an open tab, or one the
    /// project remembers (a persisted or listed session).
    fn pr_session_live(&self, record: &PrRecord) -> bool {
        let Some(id) = record.session_id.as_deref() else {
            return false;
        };
        self.pr_session_tab(&record.project, id).is_some()
    }

    /// The tab index of session `id` in `project`: among its open tabs when
    /// it's loaded, else its persisted (or listed) sessions, which become
    /// the tabs, in order, on open.
    pub(crate) fn pr_session_tab(&self, project: &str, id: &str) -> Option<usize> {
        match self.sessions.get(project) {
            Some(session) => session
                .tabs
                .iter()
                .position(|t| matches!(t, Tab::Claude(c) if c.session_id.as_deref() == Some(id))),
            None => self
                .project(project)?
                .claude_sessions
                .iter()
                .position(|s| s.session_id.as_deref() == Some(id)),
        }
    }

    /// Every PR, local and plugin, newest first.
    pub fn pr_rows(&self) -> Vec<PrRow> {
        if !self.prs.enabled {
            return Vec::new();
        }
        self.prs.rows(|r| self.pr_session_live(r))
    }

    /// The sidebar's PR markers, by (project key, session id).
    pub(crate) fn pr_markers(&self) -> HashMap<(String, String), PrMarker> {
        markers(&self.pr_rows())
    }

    /// `Alt+g`: the list of every PR.
    pub(crate) fn open_pr_list(&mut self) {
        if !self.prs.enabled {
            self.info = Some("pull request tracking is off ([prs] enabled = false)".into());
            return;
        }
        self.modal = Some(ModalState::PullRequests(PrListModal::default()));
        self.refresh_pr_list();
    }

    /// Rebuild the open list's rows from what's known now.
    pub(crate) fn refresh_pr_list(&mut self) {
        if !matches!(self.modal, Some(ModalState::PullRequests(_))) {
            return;
        }
        let rows: Vec<PrListRow> = self
            .pr_rows()
            .into_iter()
            .map(|row| {
                let project = self.project_label(&row.project);
                let session = self.pr_session_label(&row);
                PrListRow {
                    row,
                    project,
                    session,
                }
            })
            .collect();
        let error = self.prs.error.clone();
        if let Some(ModalState::PullRequests(m)) = self.modal.as_mut() {
            m.set_rows(rows, now_secs());
            m.error = error;
        }
    }

    /// What a PR's session is called.
    fn pr_session_label(&self, row: &PrRow) -> String {
        self.session_label(
            &row.project,
            row.session.as_deref(),
            row.tab_name.as_deref(),
        )
    }

    /// What session `id` of `project` is called: its tab's name, else the
    /// name its project recorded, else what the listing calls it, else
    /// `recorded` (the name it had when something was recorded against it),
    /// else its id.
    pub(crate) fn session_label(
        &self,
        project_key: &str,
        id: Option<&str>,
        recorded: Option<&str>,
    ) -> String {
        let id = id.unwrap_or_default();
        let project = self.project(project_key);
        let open_tab = self.sessions.get(project_key).and_then(|s| {
            s.claude_tabs()
                .find(|t| t.session_id.as_deref() == Some(id))
                .map(|t| t.name.clone())
        });
        open_tab
            .or_else(|| project.and_then(|p| p.session_names.get(id).cloned()))
            .or_else(|| {
                project
                    .and_then(|p| p.remote.as_ref())
                    .and_then(|m| m.sessions.iter().find(|s| s.id == id))
                    .and_then(|s| s.name.clone())
            })
            .or_else(|| recorded.filter(|r| !r.is_empty()).map(str::to_string))
            .unwrap_or_else(|| id.to_string())
    }

    /// A key in the open PR list.
    pub(crate) fn pr_list_key(&mut self, key: KeyEvent, body: Rect) {
        let Some(ModalState::PullRequests(m)) = self.modal.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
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
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.modal = None,
            KeyCode::Up | KeyCode::Char('k') => m.select_prev(),
            KeyCode::Down | KeyCode::Char('j') => m.select_next(),
            KeyCode::Char('p') if ctrl => m.select_prev(),
            KeyCode::Char('n') if ctrl => m.select_next(),
            KeyCode::Char('/') => m.filtering = true,
            KeyCode::Char('m') => {
                m.show_all = !m.show_all;
                m.clamp();
            }
            KeyCode::Char('r') => {
                self.prs.refresh();
                self.remote.refresh_all();
                self.info = Some("refreshing pull requests…".into());
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                if let Some(url) = m.selected_row().map(|r| r.row.pr.url.clone()) {
                    crate::open_url(&url);
                }
            }
            KeyCode::Char('y') => {
                if let Some(url) = m.selected_row().map(|r| r.row.pr.url.clone()) {
                    crate::copy_to_clipboard(&url);
                    self.info = Some(format!("copied {url}"));
                }
            }
            KeyCode::Char('s') => {
                if let Some(row) = m.selected_row().map(|r| r.row.clone()) {
                    self.modal = None;
                    self.focus_pr_session(&row, body);
                }
            }
            _ => {}
        }
    }

    /// Show the session that opened `row`'s PR, or its project when the
    /// session is gone.
    fn focus_pr_session(&mut self, row: &PrRow, body: Rect) {
        self.focus_session(&row.project, row.session.as_deref(), body);
    }

    /// Show session `id` of `project` (opening the project, and the session
    /// when it's closed), or the project when the session is gone. Returns
    /// whether the session itself is shown.
    pub(crate) fn focus_session(&mut self, project: &str, id: Option<&str>, body: Rect) -> bool {
        if self.project(project).is_none() {
            push_error(
                &mut self.error,
                format!("project '{project}' isn't here any more"),
            );
            return false;
        }
        let tab = id.and_then(|id| self.pr_session_tab(project, id));
        let shown = match tab {
            Some(index) => {
                let target = crate::api::Target::Tab {
                    project: project.to_string(),
                    index,
                };
                self.focus_target(&target, body);
                true
            }
            None => {
                self.hide_widget();
                self.open_project(project, None, body);
                self.focus = Focus::Claude;
                self.info = Some("its session has closed; showing the project".into());
                false
            }
        };
        self.refresh_sidebar();
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::open_app;
    use wrk_plugin::proto::PrState;

    fn report(tab: &str, url: &str) -> ipc::PrReport {
        ipc::PrReport {
            tab: tab.into(),
            session_id: None,
            url: url.into(),
        }
    }

    #[test]
    fn a_report_is_recorded_against_its_tabs_project_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let session_of = |app: &App, tab: &str| {
            app.sessions["p"]
                .claude_tabs()
                .find(|t| t.status_id == tab)
                .and_then(|t| t.session_id.clone())
        };
        let side = session_of(&app, "t-side");
        app.handle_request(
            ipc::Request::Pr(report("t-side", "https://github.com/o/r/pull/5")),
            ipc::Reply::default(),
        );
        let recorded = &app.prs.store.prs;
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].project, "p");
        assert_eq!(recorded[0].tab_name, "side");
        assert_eq!(recorded[0].session_id, side);
        assert_eq!(recorded[0].pr.repo, "o/r");
        assert!(recorded[0].pr.opened_at > 0);

        // The same URL again, a gone tab, and a non-PR URL change nothing.
        app.handle_pr_report(report("t-main", "https://github.com/o/r/pull/5"));
        app.handle_pr_report(report("t-gone", "https://github.com/o/r/pull/6"));
        app.handle_pr_report(report("t-main", "https://example.com/o/r/pull/7"));
        assert_eq!(app.prs.store.prs.len(), 1);

        // The hook's session id wins over the tab's.
        let mut with_id = report("t-main", "https://github.com/o/r/pull/8");
        with_id.session_id = Some("from-hook".into());
        app.handle_pr_report(with_id);
        assert_eq!(
            app.prs.store.prs[1].session_id.as_deref(),
            Some("from-hook")
        );

        // The side tab's row gets a marker.
        if let Some(side) = side {
            let markers = app.pr_markers();
            assert_eq!(markers[&("p".to_string(), side)].count, 1);
        }
    }

    #[test]
    fn reports_are_ignored_while_tracking_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        app.prs.enabled = false;
        app.handle_pr_report(report("t-main", "https://github.com/o/r/pull/5"));
        assert!(app.prs.store.prs.is_empty());
        app.open_pr_list();
        assert!(app.modal.is_none());
    }

    #[test]
    fn the_list_shows_every_pr_and_s_shows_its_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open_app(dir.path());
        let side = app.sessions["p"]
            .claude_tabs()
            .find(|t| t.status_id == "t-side")
            .and_then(|t| t.session_id.clone())
            .expect("the side tab has a session id");
        app.handle_pr_report(report("t-side", "https://github.com/o/r/pull/5"));
        app.prs.store.record(PrRecord {
            project: "p".into(),
            session_id: Some("long-gone".into()),
            tab_name: "old".into(),
            pr: PullRequest {
                state: PrState::Merged,
                checked_at: Some(1),
                ..PullRequest::from_url("https://github.com/o/r/pull/1", 1).unwrap()
            },
        });
        app.open_pr_list();
        let Some(ModalState::PullRequests(m)) = &app.modal else {
            panic!("the list is open");
        };
        assert_eq!(m.rows.len(), 2);
        assert_eq!(m.visible().len(), 1, "a long-merged PR is hidden");
        assert_eq!(m.selected_row().unwrap().session, "side");

        let key = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        app.pr_list_key(key('m'), crate::api::tests::BODY);
        let Some(ModalState::PullRequests(m)) = &app.modal else {
            panic!("still open");
        };
        assert_eq!(m.visible().len(), 2, "m shows it");
        assert!(!m.rows[1].row.session_live);

        app.pr_list_key(key('/'), crate::api::tests::BODY);
        for c in "#1".chars() {
            app.pr_list_key(key(c), crate::api::tests::BODY);
        }
        let Some(ModalState::PullRequests(m)) = &app.modal else {
            panic!("still open");
        };
        assert_eq!(m.visible().len(), 1);
        assert_eq!(m.selected_row().unwrap().row.pr.number, 1);
        app.pr_list_key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
            crate::api::tests::BODY,
        );

        // `s` on the side tab's PR shows that tab.
        app.active_project_name = None;
        app.pr_list_key(key('s'), crate::api::tests::BODY);
        assert!(app.modal.is_none());
        assert_eq!(app.active_project_name.as_deref(), Some("p"));
        let shown = app.sessions["p"].active_claude_tab().unwrap();
        assert_eq!(shown.session_id.as_deref(), Some(side.as_str()));
        assert_eq!(app.focus, Focus::Claude);
    }
}
