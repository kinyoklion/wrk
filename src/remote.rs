//! Projects that session plugins list themselves (the `projects` capability),
//! each plugin's shown as its own group in the sidebar beneath the local
//! projects from `projects.toml`.
//!
//! A listed project lives only in memory. It is rebuilt from every listing
//! as an ordinary plugin-backed [`Project`] (so the plugin attach paths serve
//! it unchanged), tagged with [`RemoteMeta`], keyed `"<plugin>/<id>"` so it
//! can't collide with a local project or another plugin's, and never written
//! to disk. Its tabs mirror the listing's sessions.
//!
//! wrk asks every configured plugin for a listing at startup (which launches
//! it: that's how wrk learns whether it lists projects at all), then every
//! [`REFRESH_EVERY`], after a create, and on `r`. A plugin that says it lists
//! none is not asked again this run.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use wrk_plugin::proto::{AgentStatus, PluginAction, RemoteProject};

use crate::plugin::Listing;
use crate::settings::HarnessKind;
use crate::store::{Project, RemoteMeta, SessionRef};

/// How often each listing plugin is asked again.
pub const REFRESH_EVERY: Duration = Duration::from_secs(20);
/// How long a just-created project or session is looked for in listings.
const OPEN_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long a closed session is kept out of listings that still include it
/// (one may have been in flight as it closed, or the plugin may take a moment
/// to end it). It comes back as a tab after this if the plugin still lists it.
const CLOSED_HOLD: Duration = Duration::from_secs(60);

/// The unique project key (`Project.name`) of plugin `plugin`'s project `id`.
pub fn key(plugin: &str, id: &str) -> String {
    format!("{plugin}/{id}")
}

/// One plugin's sidebar group.
#[derive(Debug, Clone)]
pub struct RemoteGroup {
    pub plugin: String,
    /// The heading: the listing's `group`, else the plugin's name.
    pub label: String,
    /// The listing's note for the heading (`ProjectsResponse::note`); kept
    /// from the last good listing while one fails.
    pub note: Option<String>,
    pub projects: Vec<Project>,
    /// Why the latest listing failed; the projects from the last good one stay.
    pub error: Option<String>,
    /// The plugin advertises `create`.
    pub can_create: bool,
    /// The plugin advertises `remove`.
    pub can_remove: bool,
    /// The plugin advertises `close_listed`: closing a tab ends its session.
    pub can_close: bool,
    /// ... and the plugin confirms it first (`close_form`).
    pub can_confirm_close: bool,
    /// The heading's plugin actions (empty unless the plugin advertises
    /// `actions`, as are its projects' and sessions').
    pub actions: Vec<PluginAction>,
    /// The actions the latest failed listing offered (its error reply's
    /// `actions`); while it keeps failing they replace [`actions`](Self::actions)
    /// on the heading (see [`heading_actions`](Self::heading_actions)).
    pub error_actions: Vec<PluginAction>,
    /// A listing has arrived at least once.
    pub listed: bool,
}

impl RemoteGroup {
    /// What the heading's context menu offers: a failing listing's own
    /// actions ("Sign in…") when it sent any, else the last good listing's.
    pub fn heading_actions(&self) -> &[PluginAction] {
        if self.error.is_some() && !self.error_actions.is_empty() {
            &self.error_actions
        } else {
            &self.actions
        }
    }
}

/// Why a listing failed: the message for the heading and status bar, and the
/// actions the plugin's error reply offered (see [`RemoteGroup::heading_actions`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListingError {
    pub message: String,
    pub actions: Vec<PluginAction>,
}

impl From<String> for ListingError {
    fn from(message: String) -> Self {
        Self {
            message,
            actions: Vec::new(),
        }
    }
}

impl From<&str> for ListingError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// A project (and maybe a tab) to open as soon as a listing includes it: what
/// a create just made.
#[derive(Debug, Clone)]
pub struct PendingOpen {
    pub project: String,
    pub session: Option<String>,
    pub until: Instant,
}

#[derive(Debug, Default)]
pub struct Remote {
    /// In the order the plugins first answered.
    pub groups: Vec<RemoteGroup>,
    in_flight: HashSet<String>,
    last_asked: HashMap<String, Instant>,
    /// Plugins that answered that they list no projects.
    not_listing: HashSet<String>,
    pub pending_open: Option<PendingOpen>,
    /// Sessions closed from wrk, by (plugin, project key, session id), and
    /// when: left out of listings until one no longer has them (or until
    /// [`CLOSED_HOLD`]).
    closed: HashMap<(String, String, String), Instant>,
}

impl Remote {
    /// The plugins (of `configured`) to ask for a listing now; they're marked
    /// in flight, so a slow plugin is never asked twice at once.
    pub fn due(&mut self, configured: &[String], now: Instant) -> Vec<String> {
        let due: Vec<String> = configured
            .iter()
            .filter(|p| !self.not_listing.contains(*p) && !self.in_flight.contains(*p))
            .filter(|p| {
                self.last_asked
                    .get(*p)
                    .is_none_or(|at| now.duration_since(*at) >= REFRESH_EVERY)
            })
            .cloned()
            .collect();
        for plugin in &due {
            self.in_flight.insert(plugin.clone());
            self.last_asked.insert(plugin.clone(), now);
        }
        due
    }

    /// Ask `plugin` again on the next [`due`](Self::due).
    pub fn refresh_soon(&mut self, plugin: &str) {
        self.last_asked.remove(plugin);
    }

    /// Ask every listing plugin again on the next [`due`](Self::due).
    pub fn refresh_all(&mut self) {
        self.last_asked.clear();
    }

    /// Session `session_id` of listed project `key` was closed from wrk: keep
    /// it out of listings (and so out of the tabs) while the plugin ends it.
    pub fn close_session(&mut self, key: &str, session_id: &str, now: Instant) {
        let Some(project) = self.find_mut(key) else {
            return;
        };
        let Some(plugin) = project.remote.as_ref().map(|m| m.plugin.clone()) else {
            return;
        };
        drop_closed_session(project, session_id);
        self.closed
            .insert((plugin, key.to_string(), session_id.to_string()), now);
    }

    /// A close the plugin refused: stop holding the session out of listings,
    /// so the next one brings its tab back.
    pub fn reopen_session(&mut self, plugin: &str, key: &str, session_id: &str) {
        self.closed
            .remove(&(plugin.to_string(), key.to_string(), session_id.to_string()));
    }

    /// Fold in a listing (or its failure). Returns the keys of projects that
    /// were listed before and aren't any more.
    pub fn apply(
        &mut self,
        plugin: &str,
        result: Result<Option<Listing>, ListingError>,
        home: &Path,
    ) -> Vec<String> {
        self.apply_at(plugin, result, home, Instant::now())
    }

    /// [`apply`](Self::apply) as of `now` (for closed sessions' hold).
    fn apply_at(
        &mut self,
        plugin: &str,
        result: Result<Option<Listing>, ListingError>,
        home: &Path,
        now: Instant,
    ) -> Vec<String> {
        self.in_flight.remove(plugin);
        let position = self.groups.iter().position(|g| g.plugin == plugin);
        match result {
            Ok(None) => {
                self.not_listing.insert(plugin.to_string());
                match position {
                    Some(i) => self
                        .groups
                        .remove(i)
                        .projects
                        .into_iter()
                        .map(|p| p.name)
                        .collect(),
                    None => Vec::new(),
                }
            }
            Err(error) => {
                let group = match position {
                    Some(i) => &mut self.groups[i],
                    None => {
                        self.groups.push(RemoteGroup {
                            plugin: plugin.to_string(),
                            label: plugin.to_string(),
                            note: None,
                            projects: Vec::new(),
                            error: None,
                            can_create: false,
                            can_remove: false,
                            can_close: false,
                            can_confirm_close: false,
                            actions: Vec::new(),
                            error_actions: Vec::new(),
                            listed: false,
                        });
                        self.groups.last_mut().expect("just pushed")
                    }
                };
                group.error = Some(error.message);
                group.error_actions = error.actions;
                Vec::new()
            }
            Ok(Some(mut listing)) => {
                if !listing.can_act {
                    // Actions it can't run aren't offered.
                    listing.projects.actions.clear();
                    for project in &mut listing.projects.projects {
                        project.actions.clear();
                        for session in &mut project.sessions {
                            session.actions.clear();
                        }
                    }
                }
                let old: Vec<Project> = position
                    .map(|i| std::mem::take(&mut self.groups[i].projects))
                    .unwrap_or_default();
                let mut projects: Vec<Project> = listing
                    .projects
                    .projects
                    .iter()
                    .map(|rp| {
                        let key = key(plugin, &rp.id);
                        synthesize(plugin, rp, home, old.iter().find(|p| p.name == key))
                    })
                    .collect();
                // A closed session stays closed until a listing drops it (then
                // forget it), or until the hold runs out (the plugin kept it).
                self.closed.retain(|(of, project_key, session_id), at| {
                    if of != plugin {
                        return true;
                    }
                    let Some(project) = projects.iter_mut().find(|p| &p.name == project_key) else {
                        return false;
                    };
                    let listed = project
                        .claude_sessions
                        .iter()
                        .any(|s| s.session_id.as_deref() == Some(session_id.as_str()));
                    if !listed || now.duration_since(*at) >= CLOSED_HOLD {
                        return false;
                    }
                    drop_closed_session(project, session_id);
                    true
                });
                let vanished = old
                    .iter()
                    .filter(|o| !projects.iter().any(|p| p.name == o.name))
                    .map(|o| o.name.clone())
                    .collect();
                let group = RemoteGroup {
                    plugin: plugin.to_string(),
                    label: listing
                        .projects
                        .group
                        .filter(|g| !g.trim().is_empty())
                        .unwrap_or_else(|| plugin.to_string()),
                    note: clean_note(listing.projects.note.as_deref()),
                    projects,
                    error: None,
                    can_create: listing.can_create,
                    can_remove: listing.can_remove,
                    can_close: listing.can_close,
                    can_confirm_close: listing.can_confirm_close,
                    actions: listing.projects.actions,
                    error_actions: Vec::new(),
                    listed: true,
                };
                match position {
                    Some(i) => self.groups[i] = group,
                    None => self.groups.push(group),
                }
                vanished
            }
        }
    }

    pub fn find(&self, key: &str) -> Option<&Project> {
        self.groups
            .iter()
            .flat_map(|g| &g.projects)
            .find(|p| p.name == key)
    }

    pub fn find_mut(&mut self, key: &str) -> Option<&mut Project> {
        self.groups
            .iter_mut()
            .flat_map(|g| &mut g.projects)
            .find(|p| p.name == key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    pub fn group(&self, plugin: &str) -> Option<&RemoteGroup> {
        self.groups.iter().find(|g| g.plugin == plugin)
    }

    /// Open `project` (and its tab `session`) once a listing includes it.
    pub fn open_when_listed(&mut self, project: String, session: Option<String>, now: Instant) {
        self.pending_open = Some(PendingOpen {
            project,
            session,
            until: now + OPEN_WAIT,
        });
    }

    /// The pending open, once its project (and session, when one was named)
    /// is listed: the project key and the tab index to show. Forgets it then,
    /// or once it has waited too long.
    pub fn take_ready_open(&mut self, now: Instant) -> Option<(String, Option<usize>)> {
        let pending = self.pending_open.as_ref()?;
        if now >= pending.until {
            self.pending_open = None;
            return None;
        }
        let project = self.find(&pending.project)?;
        let tab = match &pending.session {
            None => None,
            Some(id) => Some(
                project
                    .claude_sessions
                    .iter()
                    .position(|s| s.session_id.as_deref() == Some(id.as_str()))?,
            ),
        };
        let key = project.name.clone();
        self.pending_open = None;
        Some((key, tab))
    }
}

/// A listed project as an ordinary plugin-backed [`Project`]: its sessions
/// become its tab list, its `config` the plugin config sent back on every
/// request, and its cwd the home directory (the pane commands run locally).
/// What the person changed in memory (layout, passthrough) carries over from
/// `previous`, the same project in the last listing.
pub fn synthesize(
    plugin: &str,
    listed: &RemoteProject,
    home: &Path,
    previous: Option<&Project>,
) -> Project {
    Project {
        name: key(plugin, &listed.id),
        path: home.to_path_buf(),
        tags: Vec::new(),
        layout_mode: previous.and_then(|p| p.layout_mode),
        shell_passthrough: previous.and_then(|p| p.shell_passthrough),
        claude_sessions: listed
            .sessions
            .iter()
            .map(|s| SessionRef {
                name: s
                    .name
                    .clone()
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| s.id.clone()),
                session_id: Some(s.id.clone()),
                harness: HarnessKind::default(),
            })
            .collect(),
        session_names: Default::default(),
        documents: Vec::new(),
        plugin: Some(plugin.to_string()),
        plugin_config: listed.config.clone(),
        remote: Some(RemoteMeta {
            plugin: plugin.to_string(),
            id: listed.id.clone(),
            label: if listed.name.is_empty() {
                listed.id.clone()
            } else {
                listed.name.clone()
            },
            state: listed.state.clone().filter(|s| !s.is_empty()),
            note: clean_note(listed.note.as_deref()),
            sessions: listed.sessions.clone(),
            actions: listed.actions.clone(),
        }),
    }
}

/// Take session `session_id` out of a listed project's tabs (and listing).
fn drop_closed_session(project: &mut Project, session_id: &str) {
    project
        .claude_sessions
        .retain(|s| s.session_id.as_deref() != Some(session_id));
    if let Some(meta) = project.remote.as_mut() {
        meta.sessions.retain(|s| s.id != session_id);
    }
}

/// The listing's status for `project`'s session `session_id`.
pub fn listed_status(project: &Project, session_id: Option<&str>) -> Option<AgentStatus> {
    let id = session_id?;
    project
        .remote
        .as_ref()?
        .sessions
        .iter()
        .find(|s| s.id == id)?
        .status
}

/// The note the latest listing gave session `session_id` of `project`.
pub fn listed_note(project: &Project, session_id: Option<&str>) -> Option<String> {
    let id = session_id?;
    let session = project
        .remote
        .as_ref()?
        .sessions
        .iter()
        .find(|s| s.id == id)?;
    clean_note(session.note.as_deref())
}

/// A plugin's note as the sidebar shows it: one line, `None` when blank.
fn clean_note(note: Option<&str>) -> Option<String> {
    let note = note?.split_whitespace().collect::<Vec<_>>().join(" ");
    (!note.is_empty()).then_some(note)
}

/// The user's home directory, the cwd for a listed project's pane commands.
pub fn home_dir() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use wrk_plugin::proto::{PluginSession, ProjectsResponse};

    fn session(id: &str, name: &str, status: Option<AgentStatus>) -> PluginSession {
        PluginSession {
            id: id.into(),
            name: Some(name.into()),
            state: Default::default(),
            status,
            note: None,
            actions: Vec::new(),
        }
    }

    fn listing(projects: Vec<RemoteProject>) -> Result<Option<Listing>, ListingError> {
        Ok(Some(Listing {
            projects: ProjectsResponse {
                group: Some("boxes".into()),
                note: None,
                projects,
                actions: Vec::new(),
            },
            can_create: true,
            can_remove: true,
            can_close: true,
            can_confirm_close: false,
            can_act: true,
        }))
    }

    fn sdk_research(sessions: Vec<PluginSession>) -> RemoteProject {
        RemoteProject {
            id: "i-1".into(),
            name: "dev-box".into(),
            state: Some("running".into()),
            note: None,
            config: BTreeMap::from([("box".to_string(), "i-1".to_string())]),
            sessions,
            actions: Vec::new(),
        }
    }

    #[test]
    fn actions_are_kept_only_from_a_plugin_that_runs_them() {
        use wrk_plugin::proto::PluginAction;
        let act = |id: &str| PluginAction {
            id: id.into(),
            label: id.into(),
            form: false,
        };
        let with_actions = |can_act: bool| {
            let mut s = session("p/main", "main", None);
            s.actions = vec![act("snapshot")];
            let mut project = sdk_research(vec![s]);
            project.actions = vec![act("restart")];
            let mut listed = listing(vec![project]).unwrap().unwrap();
            listed.projects.actions = vec![act("new-vm")];
            listed.can_act = can_act;
            Ok(Some(listed))
        };
        let home = Path::new("/home/me");
        let mut remote = Remote::default();
        remote.apply("boxes", with_actions(true), home);
        let group = remote.group("boxes").unwrap();
        assert_eq!(group.actions, vec![act("new-vm")]);
        let meta = group.projects[0].remote.as_ref().unwrap();
        assert_eq!(meta.actions, vec![act("restart")]);
        assert_eq!(meta.sessions[0].actions, vec![act("snapshot")]);

        remote.apply("boxes", with_actions(false), home);
        let group = remote.group("boxes").unwrap();
        assert!(group.actions.is_empty());
        let meta = group.projects[0].remote.as_ref().unwrap();
        assert!(meta.actions.is_empty() && meta.sessions[0].actions.is_empty());
    }

    #[test]
    fn a_listing_becomes_keyed_in_memory_plugin_projects() {
        let mut remote = Remote::default();
        let home = Path::new("/home/me");
        let gone = remote.apply(
            "boxes",
            listing(vec![sdk_research(vec![
                session("p1/main", "web-main", Some(AgentStatus::Busy)),
                session("p1/fix", "web-fix", None),
            ])]),
            home,
        );
        assert!(gone.is_empty());
        let group = remote.group("boxes").unwrap();
        assert_eq!(
            (group.label.as_str(), group.can_create, group.listed),
            ("boxes", true, true)
        );
        let p = remote.find("boxes/i-1").expect("keyed by plugin and id");
        assert_eq!(p.display_name(), "dev-box");
        assert_eq!(p.plugin.as_deref(), Some("boxes"));
        assert_eq!(p.plugin_config["box"], "i-1");
        assert_eq!(p.path, home);
        let tabs: Vec<(&str, Option<&str>)> = p
            .claude_sessions
            .iter()
            .map(|s| (s.name.as_str(), s.session_id.as_deref()))
            .collect();
        assert_eq!(
            tabs,
            [("web-main", Some("p1/main")), ("web-fix", Some("p1/fix"))]
        );
        assert_eq!(listed_status(p, Some("p1/main")), Some(AgentStatus::Busy));
        assert_eq!(listed_status(p, Some("p1/fix")), None);
    }

    #[test]
    fn relisting_keeps_in_memory_choices_and_reports_what_vanished() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        remote.apply("boxes", listing(vec![sdk_research(vec![])]), home);
        remote.find_mut("boxes/i-1").unwrap().layout_mode = Some(crate::store::LayoutMode::Split);
        remote.apply("boxes", listing(vec![sdk_research(vec![])]), home);
        assert_eq!(
            remote.find("boxes/i-1").unwrap().layout_mode,
            Some(crate::store::LayoutMode::Split)
        );
        assert_eq!(remote.apply("boxes", listing(vec![]), home), ["boxes/i-1"]);
        assert!(!remote.contains("boxes/i-1"));
    }

    #[test]
    fn a_failed_listing_keeps_the_last_projects_and_says_why() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        remote.apply("boxes", listing(vec![sdk_research(vec![])]), home);
        remote.apply("boxes", Err("not signed in".into()), home);
        let group = remote.group("boxes").unwrap();
        assert_eq!(group.error.as_deref(), Some("not signed in"));
        assert_eq!(group.projects.len(), 1);
        // A plugin that fails before it ever listed still gets a group, to say so.
        remote.apply("other", Err("starting the plugin failed".into()), home);
        assert!(remote.group("other").unwrap().projects.is_empty());
    }

    #[test]
    fn a_failed_listings_actions_replace_the_headings_until_it_lists_again() {
        let act = |id: &str| PluginAction {
            id: id.into(),
            label: id.into(),
            form: false,
        };
        let failed = |actions: Vec<PluginAction>| {
            Err(ListingError {
                message: "not signed in".into(),
                actions,
            })
        };
        let mut remote = Remote::default();
        let home = Path::new("/h");
        // Never listed: the failure's actions are all the heading has.
        remote.apply("boxes", failed(vec![act("sign-in")]), home);
        assert_eq!(
            remote.group("boxes").unwrap().heading_actions(),
            [act("sign-in")]
        );

        let mut good = listing(vec![sdk_research(vec![])]);
        if let Ok(Some(l)) = &mut good {
            l.can_act = true;
            l.projects.actions = vec![act("new-vm")];
            l.projects.projects[0].actions = vec![act("restart")];
        }
        remote.apply("boxes", good, home);
        let group = remote.group("boxes").unwrap();
        assert_eq!(group.heading_actions(), [act("new-vm")]);
        assert!(group.error_actions.is_empty());

        // A failure with actions offers them in place of the listing's; the
        // projects keep theirs.
        remote.apply("boxes", failed(vec![act("sign-in")]), home);
        let group = remote.group("boxes").unwrap();
        assert_eq!(group.heading_actions(), [act("sign-in")]);
        assert_eq!(
            group.projects[0].remote.as_ref().unwrap().actions,
            [act("restart")]
        );
        // One without keeps the last good listing's.
        remote.apply("boxes", failed(Vec::new()), home);
        assert_eq!(
            remote.group("boxes").unwrap().heading_actions(),
            [act("new-vm")]
        );
    }

    #[test]
    fn notes_follow_each_listing_and_a_failure_keeps_the_last() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        let noted = |group: Option<&str>, main: Option<&str>| {
            let mut main_session = session("p1/main", "web-main", None);
            main_session.note = main.map(str::to_string);
            let mut project = sdk_research(vec![main_session, session("p1/fix", "web-fix", None)]);
            // The project's note rides along with the session's.
            project.note = main.map(|n| format!("Dec {n}"));
            let mut l = listing(vec![project]);
            if let Ok(Some(l)) = &mut l {
                l.projects.note = group.map(str::to_string);
            }
            l
        };
        remote.apply(
            "boxes",
            noted(Some("today $8,\n Dec $140"), Some("$12")),
            home,
        );
        let note = |remote: &Remote, id| listed_note(remote.find("boxes/i-1").unwrap(), Some(id));
        assert_eq!(
            remote.group("boxes").unwrap().note.as_deref(),
            Some("today $8, Dec $140"),
            "one line"
        );
        let project_note = |remote: &Remote| {
            let p = remote.find("boxes/i-1").unwrap();
            p.remote.as_ref().unwrap().note.clone()
        };
        assert_eq!(note(&remote, "p1/main").as_deref(), Some("$12"));
        assert_eq!(project_note(&remote).as_deref(), Some("Dec $12"));
        assert_eq!(note(&remote, "p1/fix"), None);
        assert_eq!(note(&remote, "p1/gone"), None);

        remote.apply("boxes", Err("not signed in".into()), home);
        assert_eq!(
            remote.group("boxes").unwrap().note.as_deref(),
            Some("today $8, Dec $140")
        );
        assert_eq!(note(&remote, "p1/main").as_deref(), Some("$12"));
        assert_eq!(project_note(&remote).as_deref(), Some("Dec $12"));

        remote.apply("boxes", noted(Some("  "), None), home);
        assert_eq!(remote.group("boxes").unwrap().note, None, "blank is none");
        assert_eq!(note(&remote, "p1/main"), None);
        assert_eq!(project_note(&remote), None, "listed without one");
    }

    #[test]
    fn listings_are_due_at_startup_then_periodically_never_twice_at_once() {
        let mut remote = Remote::default();
        let plugins = vec!["boxes".to_string(), "claude-ext".to_string()];
        let t0 = Instant::now();
        assert_eq!(remote.due(&plugins, t0), plugins);
        assert!(
            remote.due(&plugins, t0 + REFRESH_EVERY * 2).is_empty(),
            "in flight"
        );
        remote.apply("boxes", listing(vec![]), Path::new("/h"));
        remote.apply("claude-ext", Ok(None), Path::new("/h"));
        assert!(remote.due(&plugins, t0 + Duration::from_secs(1)).is_empty());
        // claude-ext lists nothing: never asked again.
        assert_eq!(remote.due(&plugins, t0 + REFRESH_EVERY), ["boxes"]);
        remote.apply("boxes", listing(vec![]), Path::new("/h"));
        remote.refresh_soon("boxes");
        assert_eq!(remote.due(&plugins, t0 + REFRESH_EVERY), ["boxes"]);
    }

    #[test]
    fn a_created_session_is_opened_once_a_listing_has_it() {
        let mut remote = Remote::default();
        let now = Instant::now();
        let home = Path::new("/h");
        remote.open_when_listed("boxes/i-1".into(), Some("p2/main".into()), now);
        assert_eq!(remote.take_ready_open(now), None, "not listed yet");
        remote.apply(
            "boxes",
            listing(vec![sdk_research(vec![session("p1/main", "a", None)])]),
            home,
        );
        assert_eq!(
            remote.take_ready_open(now),
            None,
            "the project, but not the session yet"
        );
        remote.apply(
            "boxes",
            listing(vec![sdk_research(vec![
                session("p1/main", "a", None),
                session("p2/main", "b", None),
            ])]),
            home,
        );
        assert_eq!(
            remote.take_ready_open(now),
            Some(("boxes/i-1".into(), Some(1)))
        );
        assert!(remote.pending_open.is_none());

        remote.open_when_listed("boxes/nope".into(), None, now);
        assert_eq!(remote.take_ready_open(now + OPEN_WAIT), None);
        assert!(remote.pending_open.is_none(), "gave up");
    }

    #[test]
    fn a_closed_session_stays_out_of_listings_until_the_plugin_ends_it() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        let t0 = Instant::now();
        let both = || {
            listing(vec![sdk_research(vec![
                session("p1/main", "a", None),
                session("p1/fix", "b", None),
            ])])
        };
        let tabs = |remote: &Remote| -> Vec<String> {
            let p = remote.find("boxes/i-1").unwrap();
            assert_eq!(
                p.claude_sessions.len(),
                p.remote.as_ref().unwrap().sessions.len(),
                "the tabs and the listing's sessions agree"
            );
            p.claude_sessions
                .iter()
                .filter_map(|s| s.session_id.clone())
                .collect()
        };
        remote.apply_at("boxes", both(), home, t0);
        assert!(remote.group("boxes").unwrap().can_close);

        remote.close_session("boxes/i-1", "p1/fix", t0);
        assert_eq!(tabs(&remote), ["p1/main"], "gone at once");
        // A listing that was in flight as it closed still has it: held out.
        remote.apply_at("boxes", both(), home, t0 + Duration::from_secs(1));
        assert_eq!(tabs(&remote), ["p1/main"]);
        // The plugin ended it: the hold is forgotten…
        remote.apply_at(
            "boxes",
            listing(vec![sdk_research(vec![session("p1/main", "a", None)])]),
            home,
            t0 + Duration::from_secs(2),
        );
        assert!(remote.closed.is_empty());
        // …so a session listed under that id later is a new tab.
        remote.apply_at("boxes", both(), home, t0 + Duration::from_secs(3));
        assert_eq!(tabs(&remote), ["p1/main", "p1/fix"]);
    }

    #[test]
    fn a_closed_session_the_plugin_keeps_comes_back_after_the_hold() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        let t0 = Instant::now();
        let one = || listing(vec![sdk_research(vec![session("p1/main", "a", None)])]);
        remote.apply_at("boxes", one(), home, t0);
        remote.close_session("boxes/i-1", "p1/main", t0);
        remote.apply_at("boxes", one(), home, t0 + CLOSED_HOLD / 2);
        assert!(remote.find("boxes/i-1").unwrap().claude_sessions.is_empty());
        remote.apply_at("boxes", one(), home, t0 + CLOSED_HOLD);
        assert_eq!(remote.find("boxes/i-1").unwrap().claude_sessions.len(), 1);
        assert!(remote.closed.is_empty());
    }

    #[test]
    fn closed_sessions_of_other_plugins_and_vanished_projects() {
        let mut remote = Remote::default();
        let home = Path::new("/h");
        let t0 = Instant::now();
        let one = || listing(vec![sdk_research(vec![session("p1/main", "a", None)])]);
        remote.close_session("boxes/nope", "s", t0);
        assert!(remote.closed.is_empty(), "nothing listed to close");
        remote.apply_at("other", one(), home, t0);
        remote.apply_at("boxes", one(), home, t0);
        remote.close_session("other/i-1", "p1/main", t0);
        remote.close_session("boxes/i-1", "p1/main", t0);
        remote.apply_at("boxes", listing(vec![]), home, t0);
        assert_eq!(
            remote
                .closed
                .keys()
                .map(|(plugin, key, _)| (plugin.as_str(), key.as_str()))
                .collect::<Vec<_>>(),
            [("other", "other/i-1")],
            "a project that's gone takes its holds with it; another plugin's stay"
        );
    }
}
