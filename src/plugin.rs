//! wrk's host for session plugins.
//!
//! The wire protocol, request/reply client, and daemon launcher live in the
//! `wrk-plugin` crate (shared with plugins written in Rust). This module runs
//! them for the TUI without ever blocking it: the app [`submit`](PluginHost::submit)s
//! a [`Job`], a worker thread connects to the plugin — launching it if nothing
//! is listening — and performs the job, and the outcome comes back as a
//! [`PluginEvent`] that the event loop drains every tick. A slow, hung, or broken
//! plugin costs a "connecting…" placeholder, never a frozen UI.
//!
//! Each plugin's [`PluginState`] is shared by its workers behind a mutex, so:
//! - launches are serialized — concurrent jobs wait for one launch and reuse it;
//! - a daemon that has died since the last job is relaunched (self-healing);
//! - after a failed launch, jobs within [`RETRY_BACKOFF`] fail fast with the same
//!   error instead of each relaunching (one project open queues a job per tab
//!   plus one for the shell).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use serde::de::IgnoredAny;
use wrk_plugin::client;
pub use wrk_plugin::proto::Capabilities;
pub use wrk_plugin::proto::{
    ActionResponse, AttachResponse, CreateResponse, FormResponse, PluginAction, PluginSession,
    ProjectsResponse, RemoveResponse, SessionPr,
};
use wrk_plugin::proto::{
    AttachKind, AttachRequest, ErrorReply, HelloResponse, ListResponse, OfferedFile,
    ProjectPayload, PrsResponse, Request, TransferResponse,
};
pub use wrk_plugin::proto::{OfferOutcome, OfferedResult};

use crate::auth;
use crate::settings::PluginConfig;
use crate::store::Project;
use crate::transfer::{self, Outgoing};

/// How long a failed launch is remembered: jobs in this window report the same
/// failure immediately rather than relaunching.
const RETRY_BACKOFF: Duration = Duration::from_secs(3);

/// The protocol's view of a project.
pub fn payload(project: &Project) -> ProjectPayload {
    ProjectPayload {
        name: project.name.clone(),
        path: project.path.to_string_lossy().into_owned(),
        config: project.plugin_config.clone(),
    }
}

/// Where default plugin sockets and launch logs live: `<runtime>/wrk/plugin/`.
pub fn default_base_dir() -> PathBuf {
    crate::status::runtime_dir().join("plugin")
}

/// Work for a plugin, run off the UI thread.
#[derive(Debug)]
pub enum Job {
    /// Resolve the command for agent tab `tab` (its `WRK_TAB` id).
    Attach {
        project: ProjectPayload,
        tab: String,
        session_id: Option<String>,
        fresh: bool,
        name: String,
    },
    /// Resolve the project's shell pane (`None` result ⇒ use a local shell).
    /// `session_id` is the shown tab's session, for a plugin-listed project
    /// whose shell follows the tab.
    Shell {
        project: ProjectPayload,
        session_id: Option<String>,
    },
    /// List the project's sessions for the new-tab picker.
    List { project: ProjectPayload },
    /// Tell the plugin a tab closed. Fire-and-forget, and never launches it.
    Close {
        project: ProjectPayload,
        session_id: String,
        /// `Some` when the person confirmed a `close_form`: the values are
        /// sent with `close`, and the outcome comes back as a
        /// [`PluginEvent::Closed`]. `None`: a best-effort notice.
        values: Option<BTreeMap<String, String>>,
    },
    /// Fetch the plugin's confirmation for closing listed tab `session_id`.
    CloseForm {
        project: ProjectPayload,
        session_id: String,
    },
    /// List the plugin's own projects for its sidebar group. Launches the
    /// plugin (that's how wrk learns whether it lists any).
    ListProjects,
    /// Fetch the plugin's creation form.
    CreateForm { project: Option<ProjectPayload> },
    /// Create what a filled-in form describes. `ticket` comes back on the
    /// [`PluginEvent::Created`], to tell an API request's create from the
    /// form's (`None`).
    Create {
        project: Option<ProjectPayload>,
        values: BTreeMap<String, String>,
        ticket: Option<u64>,
    },
    /// Fetch the plugin's form for removing listed project `project`, or its
    /// session `session_id`.
    RemoveForm {
        project: ProjectPayload,
        session_id: Option<String>,
    },
    /// Remove what a filled-in removal form describes.
    Remove {
        project: ProjectPayload,
        session_id: Option<String>,
        values: BTreeMap<String, String>,
    },
    /// Fetch the accepted files of `offer`, each to its local path.
    Receive {
        project: ProjectPayload,
        session_id: Option<String>,
        offer: String,
        files: Vec<(OfferedFile, PathBuf)>,
    },
    /// Tell the plugin how offer `offer` ended. Best-effort: never launches
    /// the plugin, and its answer is ignored.
    OfferEnded {
        project: ProjectPayload,
        session_id: Option<String>,
        offer: String,
        outcome: OfferOutcome,
        error: Option<String>,
        files: Vec<OfferedResult>,
    },
    /// Send local files into a session.
    Put(Outgoing),
    /// Ask how to reach a sign-in callback's port in a session.
    Forward(Box<auth::Forward>),
    /// List the pull requests the plugin's sessions opened.
    ListPrs,
    /// Fetch the form for plugin action `action`.
    ActionForm {
        action: String,
        project: Option<ProjectPayload>,
        session_id: Option<String>,
    },
    /// Run plugin action `action` (with its form's values, if it had one).
    Action {
        action: String,
        project: Option<ProjectPayload>,
        session_id: Option<String>,
        values: BTreeMap<String, String>,
    },
    /// Look at the plugin's daemon: is it running, and as which process.
    /// Never launches it, and never waits on a launch in progress.
    Probe,
    /// Stop the plugin's daemon, or restart it (stop, then launch again).
    Control(Control),
}

/// What [`Job::Control`] does to a plugin's daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Restart,
    Stop,
}

/// A plugin daemon as [`Job::Probe`] found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonStatus {
    pub state: DaemonState,
    /// Its control socket.
    pub socket: PathBuf,
    /// Where a daemon wrk launched writes its stdout/stderr.
    pub log: PathBuf,
    /// A `command` is configured, so wrk can (re)start it.
    pub can_start: bool,
    /// The last launch failure, while wrk still reports it.
    pub failure: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonState {
    /// Something listens on the socket. `pid` is the listening process, when
    /// the OS says (Linux and macOS do); `launched_here` when this wrk started it.
    Running {
        pid: Option<u32>,
        launched_here: bool,
    },
    /// Nothing listens, but a job holds the plugin (a launch in progress).
    Starting,
    /// Nothing listens.
    Stopped,
}

/// Which of a plugin's forms a [`PluginEvent::Form`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormFor {
    Create,
    Remove,
    Close,
    /// A plugin action's form (which one is on the form's modal).
    Action,
}

/// A plugin's answer to [`Job::ListProjects`].
#[derive(Debug)]
pub struct Listing {
    pub projects: ProjectsResponse,
    /// The plugin advertises `create`: its group offers a creation form.
    pub can_create: bool,
    /// The plugin advertises `remove`: its projects and sessions can be removed.
    pub can_remove: bool,
    /// The plugin advertises `close_listed`: closing a listed tab ends its
    /// session (wrk sends `close` and drops the tab) rather than detaching.
    pub can_close: bool,
    /// The plugin advertises `close_form` too: closing asks it for a
    /// confirmation first.
    pub can_confirm_close: bool,
    /// The plugin advertises `actions`: the listing's actions are offered.
    pub can_act: bool,
}

/// The outcome of a [`Job`], for the event loop. Errors are for display (the
/// app prefixes the plugin name).
#[derive(Debug)]
pub enum PluginEvent {
    Attached {
        plugin: String,
        project: String,
        tab: String,
        result: Result<AttachResponse>,
    },
    Shell {
        plugin: String,
        project: String,
        /// The session the shell was asked for (see [`Job::Shell`]).
        session_id: Option<String>,
        result: Result<Option<AttachResponse>>,
    },
    Sessions {
        plugin: String,
        project: String,
        result: Result<Vec<PluginSession>>,
    },
    /// `Ok(None)`: the plugin lists no projects of its own.
    Projects {
        plugin: String,
        result: Result<Option<Listing>>,
    },
    Form {
        plugin: String,
        purpose: FormFor,
        result: Result<FormResponse>,
    },
    Created {
        plugin: String,
        result: Result<CreateResponse>,
        ticket: Option<u64>,
    },
    Removed {
        plugin: String,
        result: Result<RemoveResponse>,
    },
    /// A plugin action was run.
    Acted {
        plugin: String,
        result: Result<ActionResponse>,
    },
    /// A confirmed `close` was answered.
    Closed {
        plugin: String,
        project: String,
        session_id: String,
        result: Result<()>,
    },
    /// Each file of an offer, with where it was to go and whether it got there.
    Received {
        plugin: String,
        project: ProjectPayload,
        /// The session that sent them.
        session_id: Option<String>,
        /// The offer's id.
        offer: String,
        files: Vec<(OfferedFile, PathBuf, Result<()>)>,
    },
    /// Each file of `send`, with its path in the session (maybe empty) or why
    /// it didn't get there.
    Sent {
        plugin: String,
        send: Outgoing,
        results: Vec<Result<String>>,
    },
    /// The command that reaches `forward`'s port in its session.
    Forward {
        plugin: String,
        forward: Box<auth::Forward>,
        result: Result<TransferResponse>,
    },
    /// What [`Job::Probe`] found.
    Probed {
        plugin: String,
        status: DaemonStatus,
    },
    /// A [`Job::Control`] finished. `Ok(pid)`: stopped (`None`), or restarted
    /// as `pid` (when known).
    Controlled {
        plugin: String,
        control: Control,
        result: Result<Option<u32>>,
    },
    /// `Ok(None)`: the plugin doesn't report pull requests.
    Prs {
        plugin: String,
        result: Result<Option<Vec<SessionPr>>>,
    },
}

/// Runs plugin jobs on worker threads and collects their results.
pub struct PluginHost {
    configs: BTreeMap<String, PluginConfig>,
    base_dir: PathBuf,
    /// wrk's IPC socket, offered to plugins that push status.
    wrk_sock: Option<String>,
    states: HashMap<String, Arc<Mutex<PluginState>>>,
    /// Each plugin's capabilities as last learned, readable without waiting on
    /// a job (a worker holds a plugin's state lock through a launch).
    caps: Arc<Mutex<HashMap<String, Capabilities>>>,
    events_tx: Sender<PluginEvent>,
    events: Receiver<PluginEvent>,
}

impl PluginHost {
    pub fn new(configs: BTreeMap<String, PluginConfig>, base_dir: PathBuf) -> Self {
        let (events_tx, events) = channel();
        Self {
            configs,
            base_dir,
            wrk_sock: None,
            states: HashMap::new(),
            caps: Arc::new(Mutex::new(HashMap::new())),
            events_tx,
            events,
        }
    }

    /// Pretend a job learned `plugin`'s capabilities.
    #[cfg(test)]
    pub fn learn_caps(&self, plugin: &str, caps: Capabilities) {
        self.caps.lock().unwrap().insert(plugin.to_string(), caps);
    }

    /// `plugin`'s capabilities, once a job has learned them (`None` before).
    pub fn caps(&self, plugin: &str) -> Option<Capabilities> {
        self.caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(plugin)
            .copied()
    }

    /// Set wrk's IPC socket (known only once it has been bound).
    pub fn set_wrk_sock(&mut self, sock: Option<&Path>) {
        self.wrk_sock = sock.map(|p| p.to_string_lossy().into_owned());
    }

    /// Run `job` against `plugin` on a worker thread; its result (if the job
    /// has one) arrives later via [`try_recv`](Self::try_recv).
    pub fn submit(&mut self, plugin: &str, job: Job) {
        let worker = self.worker(plugin);
        let tx = self.events_tx.clone();
        std::thread::spawn(move || {
            if let Some(event) = worker.run(job) {
                let _ = tx.send(event); // receiver gone ⇒ the app is exiting
            }
        });
    }

    /// The next finished job's result, if any.
    pub fn try_recv(&self) -> Option<PluginEvent> {
        self.events.try_recv().ok()
    }

    fn worker(&mut self, plugin: &str) -> Worker {
        let config = self.configs.get(plugin).cloned();
        let socket = socket_path(&self.base_dir, plugin, config.as_ref());
        let state = self
            .states
            .entry(plugin.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(PluginState::new(socket.clone()))))
            .clone();
        Worker {
            plugin: plugin.to_string(),
            config,
            state,
            known_caps: self.caps.clone(),
            wrk_sock: self.wrk_sock.clone(),
            socket,
            log: self.base_dir.join(format!("{plugin}.log")),
        }
    }
}

/// The plugin's control socket: the configured `socket` (with `~` expanded),
/// else `<base_dir>/<name>.sock`.
fn socket_path(base_dir: &Path, name: &str, config: Option<&PluginConfig>) -> PathBuf {
    match config.and_then(|c| c.socket.as_deref()) {
        Some(explicit) => crate::expand_tilde(explicit),
        None => base_dir.join(format!("{name}.sock")),
    }
}

/// What wrk knows about one plugin, shared by its workers.
struct PluginState {
    socket: PathBuf,
    /// From `hello`; `None` until a handshake with the current daemon.
    caps: Option<Capabilities>,
    /// The daemon this wrk launched, kept so it can be reaped when it exits.
    /// Dropping it does not stop the daemon, which may outlive wrk.
    daemon: Option<Child>,
    /// The last launch failure and when it happened, for [`RETRY_BACKOFF`].
    failure: Option<(Instant, String)>,
}

impl PluginState {
    fn new(socket: PathBuf) -> Self {
        Self {
            socket,
            caps: None,
            daemon: None,
            failure: None,
        }
    }

    /// Forget (and reap) a launched daemon that has exited.
    fn reap(&mut self) {
        if let Some(daemon) = self.daemon.as_mut()
            && !matches!(daemon.try_wait(), Ok(None))
        {
            self.daemon = None;
        }
    }
}

/// Everything one job needs, moved onto its thread.
struct Worker {
    plugin: String,
    config: Option<PluginConfig>,
    state: Arc<Mutex<PluginState>>,
    known_caps: Arc<Mutex<HashMap<String, Capabilities>>>,
    wrk_sock: Option<String>,
    socket: PathBuf,
    log: PathBuf,
}

/// A reachable plugin, ready for requests.
struct Connection {
    socket: PathBuf,
    caps: Capabilities,
    timeout: Duration,
}

impl Worker {
    fn run(&self, job: Job) -> Option<PluginEvent> {
        let plugin = self.plugin.clone();
        Some(match job {
            Job::Attach {
                project,
                tab,
                session_id,
                fresh,
                name,
            } => {
                let project_name = project.name.clone();
                let result = self.connect(true).and_then(|conn| {
                    let request = Request::Attach(AttachRequest {
                        project,
                        session_id,
                        kind: AttachKind::Agent,
                        fresh,
                        name,
                        // Pushed lines (status, file offers) come here.
                        wrk_sock: self
                            .wrk_sock
                            .clone()
                            .filter(|_| conn.caps.status || conn.caps.fetch),
                        wrk_tab: Some(tab.clone()),
                    });
                    let resp: AttachResponse = client::call(&conn.socket, &request, conn.timeout)?;
                    if resp.is_declined() {
                        return Err(anyhow!("the plugin returned no command to run"));
                    }
                    Ok(resp)
                });
                PluginEvent::Attached {
                    plugin,
                    project: project_name,
                    tab,
                    result,
                }
            }
            Job::Shell {
                project,
                session_id,
            } => {
                let project_name = project.name.clone();
                let asked = session_id.clone();
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.shell {
                        return Ok(None);
                    }
                    let request = Request::Attach(AttachRequest {
                        project,
                        session_id,
                        kind: AttachKind::Shell,
                        fresh: false,
                        name: "shell".into(),
                        // A plugin that sends files may offer them from
                        // the shell too (naming the project, not a tab).
                        wrk_sock: self.wrk_sock.clone().filter(|_| conn.caps.fetch),
                        wrk_tab: None,
                    });
                    let resp: AttachResponse = client::call(&conn.socket, &request, conn.timeout)?;
                    Ok((!resp.is_declined()).then_some(resp))
                });
                PluginEvent::Shell {
                    plugin,
                    project: project_name,
                    session_id: asked,
                    result,
                }
            }
            Job::List { project } => {
                let project_name = project.name.clone();
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.list {
                        return Ok(Vec::new());
                    }
                    let request = Request::ListSessions { project };
                    let list: ListResponse = client::call(&conn.socket, &request, conn.timeout)?;
                    Ok(list.sessions)
                });
                PluginEvent::Sessions {
                    plugin,
                    project: project_name,
                    result,
                }
            }
            Job::Close {
                project,
                session_id,
                values: Some(values),
            } => {
                let project_name = project.name.clone();
                let asked = session_id.clone();
                let result = self.connect(true).and_then(|conn| {
                    let request = Request::Close {
                        project,
                        session_id,
                        values: Some(values),
                    };
                    client::call::<IgnoredAny>(&conn.socket, &request, conn.timeout).map(|_| ())
                });
                PluginEvent::Closed {
                    plugin,
                    project: project_name,
                    session_id: asked,
                    result,
                }
            }
            Job::Close {
                project,
                session_id,
                values: None,
            } => {
                if let Ok(conn) = self.connect(false)
                    && (conn.caps.close || conn.caps.close_listed)
                {
                    let request = Request::Close {
                        project,
                        session_id,
                        values: None,
                    };
                    let _ = client::call::<IgnoredAny>(&conn.socket, &request, conn.timeout);
                }
                return None;
            }
            Job::CloseForm {
                project,
                session_id,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.close_form {
                        return Err(anyhow!("it can't confirm closing a session"));
                    }
                    let request = Request::CloseForm {
                        project,
                        session_id,
                    };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Form {
                    plugin,
                    purpose: FormFor::Close,
                    result,
                }
            }
            Job::ListProjects => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.projects {
                        return Ok(None);
                    }
                    let projects: ProjectsResponse =
                        client::call(&conn.socket, &Request::ListProjects, conn.timeout).map_err(
                            |mut e| {
                                // A failure's actions are offered only by a
                                // plugin that runs them.
                                if !conn.caps.actions
                                    && let Some(reply) = e.downcast_mut::<ErrorReply>()
                                {
                                    reply.actions.clear();
                                }
                                e
                            },
                        )?;
                    Ok(Some(Listing {
                        projects,
                        can_create: conn.caps.create,
                        can_remove: conn.caps.remove,
                        can_close: conn.caps.close_listed,
                        can_confirm_close: conn.caps.close_listed && conn.caps.close_form,
                        can_act: conn.caps.actions,
                    }))
                });
                PluginEvent::Projects { plugin, result }
            }
            Job::CreateForm { project } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.create {
                        return Err(anyhow!("it can't create projects or sessions"));
                    }
                    client::call(&conn.socket, &Request::CreateForm { project }, conn.timeout)
                });
                PluginEvent::Form {
                    plugin,
                    purpose: FormFor::Create,
                    result,
                }
            }
            Job::Create {
                project,
                values,
                ticket,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.create {
                        return Err(anyhow!("it can't create projects or sessions"));
                    }
                    let request = Request::Create { project, values };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Created {
                    plugin,
                    result,
                    ticket,
                }
            }
            Job::RemoveForm {
                project,
                session_id,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.remove {
                        return Err(anyhow!("it can't remove projects or sessions"));
                    }
                    let request = Request::RemoveForm {
                        project,
                        session_id,
                    };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Form {
                    plugin,
                    purpose: FormFor::Remove,
                    result,
                }
            }
            Job::Remove {
                project,
                session_id,
                values,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.remove {
                        return Err(anyhow!("it can't remove projects or sessions"));
                    }
                    let request = Request::Remove {
                        project,
                        session_id,
                        values,
                    };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Removed { plugin, result }
            }
            Job::ActionForm {
                action,
                project,
                session_id,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.actions {
                        return Err(anyhow!("it has no actions"));
                    }
                    let request = Request::ActionForm {
                        action,
                        project,
                        session_id,
                    };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Form {
                    plugin,
                    purpose: FormFor::Action,
                    result,
                }
            }
            Job::Action {
                action,
                project,
                session_id,
                values,
            } => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.actions {
                        return Err(anyhow!("it has no actions"));
                    }
                    let request = Request::Action {
                        action,
                        project,
                        session_id,
                        values,
                    };
                    client::call(&conn.socket, &request, conn.timeout)
                });
                PluginEvent::Acted { plugin, result }
            }
            Job::Receive {
                project,
                session_id,
                offer,
                files,
            } => {
                let conn = self.connect(true).and_then(|conn| {
                    if conn.caps.fetch {
                        Ok(conn)
                    } else {
                        Err(anyhow!("it can't send files"))
                    }
                });
                let files = files
                    .into_iter()
                    .map(|(file, dest)| {
                        let result = conn
                            .as_ref()
                            .map_err(|e| anyhow!("{e:#}"))
                            .and_then(|conn| {
                                let request = Request::Fetch {
                                    project: project.clone(),
                                    session_id: session_id.clone(),
                                    offer: offer.clone(),
                                    file: file.name.clone(),
                                };
                                let resp: TransferResponse =
                                    client::call(&conn.socket, &request, conn.timeout)?;
                                transfer::receive(&resp, &dest, file.size)
                            });
                        (file, dest, result)
                    })
                    .collect();
                PluginEvent::Received {
                    plugin,
                    project,
                    session_id,
                    offer,
                    files,
                }
            }
            Job::OfferEnded {
                project,
                session_id,
                offer,
                outcome,
                error,
                files,
            } => {
                if let Ok(conn) = self.connect(false)
                    && conn.caps.fetch
                {
                    let request = Request::OfferEnded {
                        project,
                        session_id,
                        offer,
                        outcome,
                        error,
                        files,
                    };
                    let _ = client::call::<IgnoredAny>(&conn.socket, &request, conn.timeout);
                }
                return None;
            }
            Job::Put(send) => {
                let conn = self.connect(true).and_then(|conn| {
                    if conn.caps.put {
                        Ok(conn)
                    } else {
                        Err(anyhow!("it can't receive files"))
                    }
                });
                let results = send
                    .files
                    .iter()
                    .map(|path| {
                        let conn = conn.as_ref().map_err(|e| anyhow!("{e:#}"))?;
                        let size = std::fs::metadata(path)
                            .with_context(|| format!("reading {}", path.display()))?
                            .len();
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .ok_or_else(|| anyhow!("{} has no file name", path.display()))?;
                        let request = Request::Put {
                            project: send.project.clone(),
                            session_id: send.session_id.clone(),
                            name,
                            size,
                        };
                        let resp: TransferResponse =
                            client::call(&conn.socket, &request, conn.timeout)?;
                        transfer::send(&resp, path)
                    })
                    .collect();
                PluginEvent::Sent {
                    plugin,
                    send,
                    results,
                }
            }
            Job::Forward(forward) => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.forward {
                        return Err(anyhow!("it can't forward sign-in callbacks"));
                    }
                    let request = Request::Forward {
                        project: forward.project.clone(),
                        session_id: forward.session_id.clone(),
                        port: forward.callback.port,
                    };
                    let resp: TransferResponse =
                        client::call(&conn.socket, &request, conn.timeout)?;
                    if resp.is_declined() {
                        return Err(anyhow!("it can't reach that session's port"));
                    }
                    Ok(resp)
                });
                PluginEvent::Forward {
                    plugin,
                    forward,
                    result,
                }
            }
            Job::ListPrs => {
                let result = self.connect(true).and_then(|conn| {
                    if !conn.caps.prs {
                        return Ok(None);
                    }
                    let prs: PrsResponse =
                        client::call(&conn.socket, &Request::ListPrs, conn.timeout)?;
                    Ok(Some(prs.prs))
                });
                PluginEvent::Prs { plugin, result }
            }
            Job::Probe => PluginEvent::Probed {
                plugin,
                status: self.probe(),
            },
            Job::Control(control) => PluginEvent::Controlled {
                plugin,
                control,
                result: self.control(control),
            },
        })
    }

    /// The daemon's state, without waiting on a job that holds the plugin.
    fn probe(&self) -> DaemonStatus {
        let config = self.config.as_ref();
        let (launched_here, busy, failure) = match self.state.try_lock() {
            Ok(mut state) => {
                state.reap();
                let failure = state
                    .failure
                    .as_ref()
                    .filter(|(at, _)| at.elapsed() < RETRY_BACKOFF)
                    .map(|(_, message)| message.clone());
                (state.daemon.as_ref().map(Child::id), false, failure)
            }
            Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                let state = poisoned.into_inner();
                (state.daemon.as_ref().map(Child::id), false, None)
            }
            Err(std::sync::TryLockError::WouldBlock) => (None, true, None),
        };
        let state = match listener_pid(&self.socket) {
            Some(pid) => DaemonState::Running {
                pid: pid.or(launched_here),
                launched_here: launched_here.is_some(),
            },
            None if busy => DaemonState::Starting,
            None => DaemonState::Stopped,
        };
        DaemonStatus {
            state,
            socket: self.socket.clone(),
            log: self.log.clone(),
            can_start: config
                .and_then(|c| c.command.as_ref())
                .is_some_and(|c| !c.is_empty()),
            failure,
        }
    }

    /// Stop the daemon (whoever started it) and, for a restart, launch it
    /// again. The new daemon's pid, when known.
    fn control(&self, control: Control) -> Result<Option<u32>> {
        let config = self.config.as_ref().ok_or_else(|| {
            anyhow!(
                "there is no [plugin.{}] table in settings.toml",
                self.plugin
            )
        })?;
        if control == Control::Restart && config.command.as_ref().is_none_or(|c| c.is_empty()) {
            return Err(anyhow!(
                "no `command` is configured to start it again; restart it yourself"
            ));
        }
        {
            let mut state = lock(&self.state);
            stop_daemon(&mut state)?;
            state.caps = None;
            state.failure = None;
            self.known_caps
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.plugin);
        }
        if control == Control::Stop {
            return Ok(None);
        }
        self.connect(true)?;
        let mut state = lock(&self.state);
        state.reap();
        Ok(state
            .daemon
            .as_ref()
            .map(Child::id)
            .or_else(|| listener_pid(&state.socket).flatten()))
    }

    /// Reach the plugin, launching it first when `launch` and nothing is
    /// listening, and learn its capabilities on first contact with a daemon.
    fn connect(&self, launch: bool) -> Result<Connection> {
        let config = self.config.as_ref().ok_or_else(|| {
            anyhow!(
                "there is no [plugin.{}] table in settings.toml",
                self.plugin
            )
        })?;
        let timeout = Duration::from_secs(config.request_timeout_secs());
        let mut state = lock(&self.state);
        state.reap();
        if !client::is_live(&state.socket) {
            state.caps = None; // whatever answers next may be a different daemon
            if !launch {
                return Err(anyhow!("it is not running"));
            }
            if let Some((at, message)) = &state.failure
                && at.elapsed() < RETRY_BACKOFF
            {
                return Err(anyhow!("{message}"));
            }
            let Some(command) = config.command.as_deref().filter(|c| !c.is_empty()) else {
                return Err(anyhow!(
                    "nothing is listening on {} and no `command` is configured to start it",
                    state.socket.display()
                ));
            };
            let startup = Duration::from_secs(config.startup_timeout_secs());
            match client::launch(command, &state.socket, &self.log, startup) {
                Ok(daemon) => {
                    state.daemon = Some(daemon);
                    state.failure = None;
                }
                Err(e) => {
                    let message = format!("starting the plugin failed: {e:#}");
                    state.failure = Some((Instant::now(), message.clone()));
                    return Err(anyhow!(message));
                }
            }
        }
        let caps = match state.caps {
            Some(caps) => caps,
            None => {
                // Best effort: a plugin that doesn't answer `hello` just has no
                // optional capabilities.
                let caps = client::call::<HelloResponse>(&state.socket, &Request::Hello, timeout)
                    .map(|hello| hello.capabilities)
                    .unwrap_or_default();
                state.caps = Some(caps);
                self.known_caps
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(self.plugin.clone(), caps);
                caps
            }
        };
        Ok(Connection {
            socket: state.socket.clone(),
            caps,
            timeout,
        })
    }
}

/// How long a stopped daemon gets to exit after `SIGTERM` before `SIGKILL`.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Stop the daemon behind `state`: the one wrk launched, and whatever listens
/// on the socket. Each gets `SIGTERM` (its whole process group when it leads
/// one, as a launched daemon does, so a wrapper script's children go too),
/// then `SIGKILL` after [`STOP_GRACE`]. Nothing running is not an error.
fn stop_daemon(state: &mut PluginState) -> Result<()> {
    state.reap();
    let launched = state.daemon.as_ref().map(Child::id);
    let listening = listener_pid(&state.socket);
    if launched.is_none() && listening.is_none() {
        return Ok(());
    }
    let mut pids: Vec<u32> = launched.into_iter().collect();
    match listening {
        Some(Some(pid)) if !pids.contains(&pid) => pids.push(pid),
        Some(None) if pids.is_empty() => {
            return Err(anyhow!(
                "something is listening on {} but wrk can't tell which process; stop it yourself",
                state.socket.display()
            ));
        }
        _ => {}
    }
    if pids.contains(&std::process::id()) {
        return Err(anyhow!("the plugin's socket is wrk's own"));
    }
    let stopped = |state: &mut PluginState| {
        state.reap();
        state.daemon.is_none() && !client::is_live(&state.socket)
    };
    for signal in [libc::SIGTERM, libc::SIGKILL] {
        for &pid in &pids {
            send_signal(pid, signal);
        }
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if stopped(state) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if stopped(state) {
        Ok(())
    } else {
        Err(anyhow!("it is still running after SIGKILL"))
    }
}

/// Signal `pid`'s process group when it leads one, else just `pid`.
fn send_signal(pid: u32, signal: libc::c_int) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    // SAFETY: plain syscalls on a pid; failures (it already exited) are fine.
    unsafe {
        let target = if libc::getpgid(pid) == pid && pid != libc::getpgrp() {
            -pid
        } else {
            pid
        };
        libc::kill(target, signal);
    }
}

/// Whether something listens on `socket` (`None`: nothing does) and, when the
/// OS says, which process: `Some(None)` is a listener of unknown pid.
fn listener_pid(socket: &Path) -> Option<Option<u32>> {
    let stream = std::os::unix::net::UnixStream::connect(socket).ok()?;
    Some(peer_pid(&stream))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` and `len` are valid for the call; the fd is open.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &mut len,
        )
    } == 0;
    (ok && cred.pid > 0).then_some(cred.pid as u32)
}

#[cfg(target_vendor = "apple")]
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `pid` and `len` are valid for the call; the fd is open.
    let ok = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    } == 0;
    (ok && pid > 0).then_some(pid as u32)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn peer_pid(_: &std::os::unix::net::UnixStream) -> Option<u32> {
    None
}

fn lock(state: &Mutex<PluginState>) -> MutexGuard<'_, PluginState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use wrk_plugin::proto;

    fn config(command: Option<Vec<String>>, socket: Option<&Path>) -> PluginConfig {
        PluginConfig {
            socket: socket.map(|s| s.display().to_string()),
            command,
            startup_timeout: Some(10),
            request_timeout: Some(5),
        }
    }

    fn host(dir: &Path, config: PluginConfig) -> PluginHost {
        let mut host = PluginHost::new(
            BTreeMap::from([("p".to_string(), config)]),
            dir.to_path_buf(),
        );
        host.set_wrk_sock(Some(&dir.join("wrk.sock")));
        host
    }

    fn project() -> ProjectPayload {
        ProjectPayload {
            name: "svc".into(),
            path: "/home/me/svc".into(),
            config: BTreeMap::new(),
        }
    }

    fn attach_job() -> Job {
        Job::Attach {
            project: project(),
            tab: "tab0".into(),
            session_id: None,
            fresh: true,
            name: "main".into(),
        }
    }

    fn action(id: &str, label: &str, form: bool) -> wrk_plugin::proto::PluginAction {
        wrk_plugin::proto::PluginAction {
            id: id.into(),
            label: label.into(),
            form,
        }
    }

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    /// A minimal plugin: answers `hello` with `caps`, and `attach` with a
    /// command plus a session id naming the serving process (to tell a
    /// relaunched daemon from the original). Each attach request is sent to
    /// `seen`, and each closed session id to `closed`, if given.
    fn serve_fake(
        listener: UnixListener,
        caps: Capabilities,
        seen: Option<std::sync::mpsc::Sender<AttachRequest>>,
        closed: Option<std::sync::mpsc::Sender<String>>,
    ) {
        // While `<socket>.signed-out` exists, `list_projects` fails offering
        // a "Sign in" action, which removes it.
        let signed_out = listener
            .local_addr()
            .ok()
            .and_then(|a| a.as_pathname().map(signed_out_marker));
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).unwrap_or(0) == 0 {
                continue; // liveness probe
            }
            let reply = match serde_json::from_str::<Request>(&line).unwrap() {
                Request::Hello => proto::ok_reply(&HelloResponse {
                    name: "fake".into(),
                    version: "0".into(),
                    capabilities: caps,
                }),
                Request::Attach(request) => {
                    if let Some(seen) = &seen {
                        let _ = seen.send(request);
                    }
                    proto::ok_reply(&AttachResponse {
                        command: vec!["fake-agent".into()],
                        session_id: Some(format!("pid-{}", std::process::id())),
                        ..Default::default()
                    })
                }
                Request::ListSessions { .. } => proto::ok_reply(&ListResponse {
                    sessions: vec![PluginSession {
                        id: "s1".into(),
                        name: Some("one".into()),
                        state: Default::default(),
                        status: None,
                        note: None,
                        actions: Vec::new(),
                    }],
                }),
                Request::Close {
                    session_id, values, ..
                } => {
                    if values.is_some() && session_id == "stuck" {
                        Ok(proto::error_reply("it has uncommitted changes"))
                    } else {
                        if let Some(closed) = &closed {
                            let _ = closed.send(session_id);
                        }
                        proto::ok_reply(&serde_json::json!({}))
                    }
                }
                Request::ListProjects if signed_out.as_ref().is_some_and(|m| m.exists()) => {
                    Ok(proto::error_reply_with_actions(
                        "not signed in: run `fake login`",
                        &[action("sign-in", "Sign in", true)],
                    ))
                }
                Request::ListProjects => proto::ok_reply(&ProjectsResponse {
                    group: Some("fakes".into()),
                    note: None,
                    projects: vec![wrk_plugin::proto::RemoteProject {
                        id: "b1".into(),
                        name: "box-1".into(),
                        sessions: vec![PluginSession {
                            id: "p/main".into(),
                            name: Some("svc-main".into()),
                            state: Default::default(),
                            status: Some(wrk_plugin::proto::AgentStatus::Busy),
                            note: None,
                            actions: vec![action("snapshot", "Snapshot", true)],
                        }],
                        actions: vec![action("restart", "Restart", false)],
                        ..Default::default()
                    }],
                    actions: vec![action("new-vm", "New VM", true)],
                }),
                Request::ActionForm { action, .. } => proto::ok_reply(&FormResponse {
                    title: format!("Run {action}"),
                    ..Default::default()
                }),
                // Says what it ran on; `new-vm` makes box-1; `sign-in` signs in.
                Request::Action {
                    action,
                    project,
                    session_id,
                    values,
                } => proto::ok_reply(&CreateResponse {
                    project: {
                        if action == "sign-in"
                            && let Some(marker) = &signed_out
                        {
                            let _ = std::fs::remove_file(marker);
                        }
                        (action == "new-vm").then(|| "b1".to_string())
                    },
                    session: None,
                    message: Some(format!(
                        "{action} on {}/{} with {}",
                        project.map_or_else(|| "-".to_string(), |p| p.name),
                        session_id.as_deref().unwrap_or("-"),
                        values.len()
                    )),
                }),
                Request::CreateForm { .. } => proto::ok_reply(&FormResponse {
                    title: "New".into(),
                    ..Default::default()
                }),
                Request::Create { values, .. } => match values.get("name") {
                    Some(name) => proto::ok_reply(&CreateResponse {
                        project: Some("b1".into()),
                        session: Some(format!("{name}/main")),
                        message: None,
                    }),
                    None => Ok(proto::error_reply("name is required")),
                },
                Request::CloseForm { session_id, .. } => match session_id.as_str() {
                    "main" => Ok(proto::error_reply("the main session can't be closed")),
                    _ => proto::ok_reply(&FormResponse {
                        title: format!("Close {session_id}?"),
                        ..Default::default()
                    }),
                },
                Request::RemoveForm { session_id, .. } => proto::ok_reply(&FormResponse {
                    title: format!("Remove {}", session_id.as_deref().unwrap_or("box-1")),
                    ..Default::default()
                }),
                Request::Remove {
                    session_id, values, ..
                } => match values.get("confirm").map(String::as_str) {
                    Some("yes") => proto::ok_reply(&RemoveResponse {
                        message: Some(format!(
                            "removed {}",
                            session_id.as_deref().unwrap_or("box-1")
                        )),
                    }),
                    _ => Ok(proto::error_reply("not confirmed")),
                },
                // An offer's files are their own names; `missing` isn't there.
                Request::Fetch { offer, file, .. } => match file.as_str() {
                    "missing" => Ok(proto::error_reply("no such file")),
                    _ => proto::ok_reply(&TransferResponse {
                        command: sh(&format!("printf %s '{offer}:{file}'")),
                        ..Default::default()
                    }),
                },
                // Each `offer_ended` is appended to `<socket>.offers-ended`.
                Request::OfferEnded { .. } => {
                    if let Some(log) = listener
                        .local_addr()
                        .ok()
                        .and_then(|a| a.as_pathname().map(offers_ended_log))
                        && let Ok(mut file) = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(log)
                    {
                        let _ = writeln!(file, "{}", line.trim_end());
                    }
                    proto::ok_reply(&serde_json::json!({}))
                }
                // A put stores nothing: it reports the bytes it took.
                Request::Put {
                    session_id, name, ..
                } => proto::ok_reply(&TransferResponse {
                    command: sh(&format!(
                        "echo /inbox/{}/{name}:$(wc -c | tr -d ' ')",
                        session_id.as_deref().unwrap_or("-")
                    )),
                    ..Default::default()
                }),
                // A forwarded connection is answered with what it sent.
                Request::Forward { .. } => proto::ok_reply(&TransferResponse {
                    command: vec!["cat".into()],
                    ..Default::default()
                }),
                Request::ListPrs => proto::ok_reply(&proto::PrsResponse {
                    prs: vec![proto::SessionPr {
                        project: "b1".into(),
                        session: "p/main".into(),
                        session_live: true,
                        pr: proto::PullRequest {
                            state: proto::PrState::Open,
                            title: Some("Fake change".into()),
                            ..proto::PullRequest::from_url("https://github.com/o/r/pull/7", 1)
                                .unwrap()
                        },
                    }],
                }),
            };
            let _ = (&stream).write_all(format!("{}\n", reply.unwrap()).as_bytes());
        }
    }

    /// The file whose presence makes the fake plugin on `socket` fail its
    /// listings as signed out (see [`serve_fake`]).
    pub(crate) fn signed_out_marker(socket: &Path) -> PathBuf {
        let mut marker = socket.as_os_str().to_owned();
        marker.push(".signed-out");
        PathBuf::from(marker)
    }

    /// Where the fake plugin on `socket` writes each `offer_ended` it gets,
    /// one request line each (see [`serve_fake`]).
    pub(crate) fn offers_ended_log(socket: &Path) -> PathBuf {
        let mut log = socket.as_os_str().to_owned();
        log.push(".offers-ended");
        PathBuf::from(log)
    }

    /// The `offer_ended` requests the fake plugin on `socket` has received so
    /// far, waiting up to a few seconds for at least `count` of them.
    pub(crate) fn offers_ended(socket: &Path, count: usize) -> Vec<Request> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let got: Vec<Request> = std::fs::read_to_string(offers_ended_log(socket))
                .unwrap_or_default()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect();
            if got.len() >= count || Instant::now() >= deadline {
                return got;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// An in-process fake plugin on `socket` (no launch needed).
    pub(crate) fn spawn_fake(
        socket: &Path,
        caps: Capabilities,
    ) -> std::sync::mpsc::Receiver<AttachRequest> {
        let listener = UnixListener::bind(socket).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || serve_fake(listener, caps, Some(tx), None));
        rx
    }

    /// [`spawn_fake`], reporting the session ids it is told closed instead.
    fn spawn_fake_closes(socket: &Path, caps: Capabilities) -> std::sync::mpsc::Receiver<String> {
        let listener = UnixListener::bind(socket).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || serve_fake(listener, caps, None, Some(tx)));
        rx
    }

    /// Not a real test: the body of a fake plugin *daemon*. Other tests launch
    /// this very test binary running only this test ([`fake_daemon_command`]),
    /// so the real launch path is exercised without depending on any other
    /// program being installed.
    #[test]
    #[ignore = "the body of a fake plugin daemon, launched by other tests"]
    fn fake_plugin_daemon() {
        let Some(socket) = std::env::var_os(client::SOCKET_ENV) else {
            return;
        };
        let all = Capabilities {
            list: true,
            shell: true,
            status: true,
            close: true,
            projects: true,
            create: true,
            remove: true,
            close_listed: true,
            close_form: true,
            fetch: true,
            put: true,
            forward: true,
            prs: true,
            actions: true,
        };
        serve_fake(UnixListener::bind(socket).unwrap(), all, None, None);
    }

    fn fake_daemon_command() -> Vec<String> {
        let exe = std::env::current_exe().unwrap();
        vec![
            exe.display().to_string(),
            "--exact".into(),
            "plugin::tests::fake_plugin_daemon".into(),
            "--ignored".into(),
            "--nocapture".into(),
        ]
    }

    /// Kills any daemon the host launched when the test ends, even on failure.
    struct StopDaemons(Vec<Arc<Mutex<PluginState>>>);

    impl StopDaemons {
        fn of(host: &PluginHost) -> Self {
            Self(host.states.values().cloned().collect())
        }
    }

    impl Drop for StopDaemons {
        fn drop(&mut self) {
            for state in &self.0 {
                if let Some(mut daemon) = lock(state).daemon.take() {
                    let _ = daemon.kill();
                    let _ = daemon.wait();
                }
            }
        }
    }

    fn attached(event: Option<PluginEvent>) -> Result<AttachResponse> {
        match event {
            Some(PluginEvent::Attached { result, .. }) => result,
            other => panic!("expected an attach result, got {other:?}"),
        }
    }

    fn probed(host: &mut PluginHost) -> DaemonStatus {
        match host.worker("p").run(Job::Probe) {
            Some(PluginEvent::Probed { status, .. }) => status,
            other => panic!("expected a probe, got {other:?}"),
        }
    }

    fn controlled(host: &mut PluginHost, control: Control) -> Result<Option<u32>> {
        match host.worker("p").run(Job::Control(control)) {
            Some(PluginEvent::Controlled { result, .. }) => result,
            other => panic!("expected a control result, got {other:?}"),
        }
    }

    #[test]
    fn probes_restarts_and_stops_a_launched_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = host(dir.path(), config(Some(fake_daemon_command()), None));
        let status = probed(&mut host);
        assert_eq!(status.state, DaemonState::Stopped);
        assert!(status.can_start);
        assert_eq!(status.log, dir.path().join("p.log"));

        attached(host.worker("p").run(attach_job())).expect("launch + attach");
        let _stop = StopDaemons::of(&host);
        let DaemonState::Running {
            pid: Some(first),
            launched_here: true,
        } = probed(&mut host).state
        else {
            panic!("expected the launched daemon running");
        };

        let second = controlled(&mut host, Control::Restart)
            .expect("restart")
            .expect("the new daemon's pid");
        assert_ne!(second, first, "a new daemon answers");
        assert_eq!(
            probed(&mut host).state,
            DaemonState::Running {
                pid: Some(second),
                launched_here: true,
            }
        );
        assert!(host.caps("p").is_some_and(|c| c.projects), "caps relearned");
        attached(host.worker("p").run(attach_job())).expect("the new daemon attaches");

        assert_eq!(controlled(&mut host, Control::Stop).expect("stop"), None);
        assert_eq!(probed(&mut host).state, DaemonState::Stopped);
        assert!(
            host.caps("p").is_none(),
            "a stopped daemon's caps are forgotten"
        );
        // Stopping what isn't running is fine.
        assert_eq!(
            controlled(&mut host, Control::Stop).expect("stop again"),
            None
        );
    }

    #[test]
    fn stops_a_daemon_another_wrk_launched() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("shared.sock");
        let other_dir = dir.path().join("other");
        std::fs::create_dir(&other_dir).unwrap();
        let mut other = host(
            &other_dir,
            config(Some(fake_daemon_command()), Some(&socket)),
        );
        attached(other.worker("p").run(attach_job())).expect("the other wrk launches it");
        let _stop = StopDaemons::of(&other);
        let theirs = lock(&other.states["p"]).daemon.as_ref().map(Child::id);

        let mut host = host(dir.path(), config(None, Some(&socket)));
        let status = probed(&mut host);
        assert!(!status.can_start);
        assert_eq!(
            status.state,
            DaemonState::Running {
                pid: theirs.filter(|_| cfg!(any(target_os = "linux", target_vendor = "apple"))),
                launched_here: false,
            }
        );
        let err = controlled(&mut host, Control::Restart).unwrap_err();
        assert!(format!("{err:#}").contains("no `command`"), "{err:#}");
        assert!(client::is_live(&socket), "a refused restart stops nothing");

        assert_eq!(controlled(&mut host, Control::Stop).expect("stop"), None);
        assert_eq!(probed(&mut host).state, DaemonState::Stopped);
    }

    #[test]
    fn launches_a_missing_plugin_and_relaunches_it_after_it_dies() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = host(dir.path(), config(Some(fake_daemon_command()), None));
        let first = attached(host.worker("p").run(attach_job())).expect("launch + attach");
        let _stop = StopDaemons::of(&host);
        assert_eq!(first.command, ["fake-agent"]);

        // A second job reuses the running daemon rather than launching another.
        let again = attached(host.worker("p").run(attach_job())).unwrap();
        assert_eq!(again.session_id, first.session_id);

        // Kill it behind wrk's back; the next job relaunches it.
        {
            let mut state = lock(&host.states["p"]);
            let daemon = state.daemon.as_mut().expect("wrk launched it");
            daemon.kill().unwrap();
            daemon.wait().unwrap();
        }
        let healed = attached(host.worker("p").run(attach_job())).expect("relaunched");
        assert_ne!(healed.session_id, first.session_id, "a new daemon answered");
    }

    /// The first live test's failure: the launch command dies at once. Every
    /// job of the burst a project open queues must fail fast with the reason,
    /// without relaunching once per job.
    #[test]
    fn a_broken_launch_fails_fast_once_for_a_burst_of_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("launches");
        let script = format!(
            "echo x >> '{}'; echo \"env: 'python3': No such file or directory\" >&2; exit 127",
            count.display()
        );
        let mut host = host(dir.path(), config(Some(sh(&script)), None));
        let started = Instant::now();
        for _ in 0..3 {
            host.submit("p", attach_job());
        }
        let mut errors = Vec::new();
        while errors.len() < 3 {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "jobs did not fail fast"
            );
            match host.try_recv() {
                Some(event) => errors.push(attached(Some(event)).unwrap_err().to_string()),
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        for error in &errors {
            assert!(error.contains("127"), "{error}");
            assert!(
                error.contains("'python3': No such file or directory"),
                "{error}"
            );
        }
        let launches = std::fs::read_to_string(&count).unwrap();
        assert_eq!(launches.lines().count(), 1, "relaunched within the backoff");
    }

    #[test]
    fn status_coordinates_are_offered_only_to_plugins_that_push_status() {
        for status in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("fake.sock");
            let seen = spawn_fake(
                &socket,
                Capabilities {
                    status,
                    ..Default::default()
                },
            );
            let mut host = host(dir.path(), config(None, Some(&socket)));
            attached(host.worker("p").run(attach_job())).unwrap();
            let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.wrk_tab.as_deref(), Some("tab0"));
            assert_eq!(request.wrk_sock.is_some(), status, "status cap = {status}");
        }
    }

    #[test]
    fn plugins_that_send_files_get_the_socket_to_offer_them_on() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let seen = spawn_fake(
            &socket,
            Capabilities {
                fetch: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        assert_eq!(host.caps("p"), None, "not learned yet");
        attached(host.worker("p").run(attach_job())).unwrap();
        let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(request.wrk_sock.is_some());
        assert!(host.caps("p").is_some_and(|c| c.fetch && !c.put));

        // Its shell may offer files too, so its attach gets the socket (but
        // no tab: an offer from it names the project). Without `fetch`, not.
        for fetch in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("fake.sock");
            let caps = Capabilities {
                shell: true,
                status: true,
                fetch,
                ..Default::default()
            };
            let seen = spawn_fake(&socket, caps);
            let mut shell_host = super::tests::host(dir.path(), config(None, Some(&socket)));
            let shell = Job::Shell {
                project: project(),
                session_id: None,
            };
            shell_host.worker("p").run(shell);
            let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.kind, AttachKind::Shell);
            assert_eq!(request.wrk_sock.is_some(), fetch, "fetch = {fetch}");
            assert_eq!(request.wrk_tab, None);
        }
    }

    fn fake_project_payload(name: &str) -> ProjectPayload {
        ProjectPayload {
            name: name.into(),
            ..project()
        }
    }

    #[test]
    fn an_offer_is_fetched_file_by_file() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                fetch: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        let got = dir.path().join("got");
        // The fake sends "<offer>:<file>": 7 bytes for o1:a.md.
        let file = |name: &str, size| OfferedFile {
            name: name.into(),
            size,
            open: false,
        };
        let job = Job::Receive {
            project: fake_project_payload("vm/dev"),
            session_id: Some("s1".into()),
            offer: "o1".into(),
            files: vec![
                (file("a.md", 7), got.join("a.md")),
                (file("missing", 1), got.join("missing")),
                (file("img/b.png", 3), got.join("img/b.png")),
            ],
        };
        let Some(PluginEvent::Received { project, files, .. }) = host.worker("p").run(job) else {
            panic!("expected a receive result");
        };
        assert_eq!(project.name, "vm/dev");
        assert!(files[0].2.is_ok(), "{:?}", files[0].2);
        assert_eq!(
            std::fs::read_to_string(got.join("a.md")).unwrap(),
            "o1:a.md"
        );
        assert_eq!(files[1].2.as_ref().unwrap_err().to_string(), "no such file");
        let err = files[2].2.as_ref().unwrap_err().to_string();
        assert!(err.contains("more than the 3 B"), "{err}");
        assert!(!got.join("img/b.png").exists());
    }

    #[test]
    fn files_are_put_into_the_session_and_say_where_they_went() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                put: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        let local = dir.path().join("shot.png");
        std::fs::write(&local, "12345").unwrap();
        let send = Outgoing {
            plugin: "p".into(),
            project: project(),
            session_id: Some("s1".into()),
            target: transfer::PaneRef::Shell,
            files: vec![local, dir.path().join("gone.png")],
            to: "svc".into(),
        };
        let Some(PluginEvent::Sent { results, send, .. }) = host.worker("p").run(Job::Put(send))
        else {
            panic!("expected a put result");
        };
        assert_eq!(send.target, transfer::PaneRef::Shell);
        assert_eq!(results[0].as_ref().unwrap(), "/inbox/s1/shot.png:5");
        assert!(results[1].is_err());
    }

    #[test]
    fn a_plugin_without_transfers_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(&socket, Capabilities::default());
        let mut host = host(dir.path(), config(None, Some(&socket)));
        let job = Job::Receive {
            project: project(),
            session_id: None,
            offer: "o1".into(),
            files: vec![(OfferedFile::default(), dir.path().join("x"))],
        };
        let Some(PluginEvent::Received { files, .. }) = host.worker("p").run(job) else {
            panic!("expected a receive result");
        };
        assert_eq!(
            files[0].2.as_ref().unwrap_err().to_string(),
            "it can't send files"
        );
    }

    #[test]
    fn optional_methods_respect_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(&socket, Capabilities::default());
        let mut host = host(dir.path(), config(None, Some(&socket)));
        // No `shell` cap ⇒ a local shell; no `list` cap ⇒ no sessions to offer.
        let shell = Job::Shell {
            project: project(),
            session_id: None,
        };
        match host.worker("p").run(shell) {
            Some(PluginEvent::Shell { result, .. }) => assert!(result.unwrap().is_none()),
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(Job::List { project: project() }) {
            Some(PluginEvent::Sessions { result, .. }) => assert!(result.unwrap().is_empty()),
            other => panic!("{other:?}"),
        }
        // No `projects` cap ⇒ no sidebar group; no `create` cap ⇒ no form.
        match host.worker("p").run(Job::ListProjects) {
            Some(PluginEvent::Projects { result, .. }) => assert!(result.unwrap().is_none()),
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(Job::CreateForm { project: None }) {
            Some(PluginEvent::Form { result, .. }) => {
                assert!(result.unwrap_err().to_string().contains("can't create"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_failed_listings_actions_come_only_from_a_plugin_that_runs_them() {
        for actions in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("fake.sock");
            let caps = Capabilities {
                projects: true,
                actions,
                ..Default::default()
            };
            let _seen = spawn_fake(&socket, caps);
            std::fs::write(signed_out_marker(&socket), "").unwrap();
            let mut host = host(dir.path(), config(None, Some(&socket)));
            match host.worker("p").run(Job::ListProjects) {
                Some(PluginEvent::Projects { result, .. }) => {
                    let err = result.unwrap_err();
                    assert!(err.to_string().contains("not signed in"), "{err}");
                    let offered: Vec<String> = err
                        .downcast_ref::<ErrorReply>()
                        .expect("the plugin's error reply")
                        .actions
                        .iter()
                        .map(|a| a.id.clone())
                        .collect();
                    let expected: &[&str] = if actions { &["sign-in"] } else { &[] };
                    assert_eq!(offered, expected, "actions cap: {actions}");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn a_listing_plugin_lists_projects_and_creates_from_forms() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                projects: true,
                create: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        match host.worker("p").run(Job::ListProjects) {
            Some(PluginEvent::Projects { result, .. }) => {
                let listing = result.unwrap().expect("it lists projects");
                assert!(listing.can_create);
                assert_eq!(listing.projects.group.as_deref(), Some("fakes"));
                assert_eq!(listing.projects.projects[0].sessions[0].id, "p/main");
            }
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(Job::CreateForm { project: None }) {
            Some(PluginEvent::Form { result, .. }) => assert_eq!(result.unwrap().title, "New"),
            other => panic!("{other:?}"),
        }
        let create = |values: &[(&str, &str)]| Job::Create {
            project: None,
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ticket: Some(7),
        };
        match host.worker("p").run(create(&[("name", "svc")])) {
            Some(PluginEvent::Created { result, ticket, .. }) => {
                assert_eq!(result.unwrap().session.as_deref(), Some("svc/main"));
                assert_eq!(ticket, Some(7), "the ticket comes back with the result");
            }
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(create(&[])) {
            Some(PluginEvent::Created { result, .. }) => {
                assert_eq!(result.unwrap_err().to_string(), "name is required");
            }
            other => panic!("{other:?}"),
        }
        // It doesn't remove: wrk says so without asking.
        let remove_form = || Job::RemoveForm {
            project: project(),
            session_id: Some("p/main".into()),
        };
        match host.worker("p").run(remove_form()) {
            Some(PluginEvent::Form {
                result, purpose, ..
            }) => {
                assert_eq!(purpose, FormFor::Remove);
                assert!(result.unwrap_err().to_string().contains("can't remove"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_plugin_lists_its_sessions_pull_requests_only_with_prs() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                projects: true,
                prs: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        match host.worker("p").run(Job::ListPrs) {
            Some(PluginEvent::Prs { plugin, result }) => {
                assert_eq!(plugin, "p");
                let prs = result.unwrap().expect("it reports PRs");
                assert_eq!(prs.len(), 1);
                assert_eq!(
                    (prs[0].project.as_str(), prs[0].session.as_str()),
                    ("b1", "p/main")
                );
                assert_eq!(prs[0].pr.number, 7);
                assert_eq!(prs[0].pr.title.as_deref(), Some("Fake change"));
            }
            other => panic!("{other:?}"),
        }

        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(&socket, Capabilities::default());
        let mut host = super::tests::host(dir.path(), config(None, Some(&socket)));
        match host.worker("p").run(Job::ListPrs) {
            Some(PluginEvent::Prs { result, .. }) => assert!(result.unwrap().is_none()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_removing_plugin_describes_and_carries_out_removals() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                projects: true,
                remove: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        match host.worker("p").run(Job::ListProjects) {
            Some(PluginEvent::Projects { result, .. }) => {
                let listing = result.unwrap().unwrap();
                assert!(listing.can_remove && !listing.can_create);
            }
            other => panic!("{other:?}"),
        }
        let form = Job::RemoveForm {
            project: project(),
            session_id: Some("p/main".into()),
        };
        match host.worker("p").run(form) {
            Some(PluginEvent::Form {
                result, purpose, ..
            }) => {
                assert_eq!(purpose, FormFor::Remove);
                assert_eq!(result.unwrap().title, "Remove p/main");
            }
            other => panic!("{other:?}"),
        }
        let remove = |confirm: &str| Job::Remove {
            project: project(),
            session_id: None,
            values: BTreeMap::from([("confirm".to_string(), confirm.to_string())]),
        };
        match host.worker("p").run(remove("yes")) {
            Some(PluginEvent::Removed { result, .. }) => {
                assert_eq!(result.unwrap().message.as_deref(), Some("removed box-1"));
            }
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(remove("no")) {
            Some(PluginEvent::Removed { result, .. }) => {
                assert_eq!(result.unwrap_err().to_string(), "not confirmed");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn listing_returns_the_plugins_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let _seen = spawn_fake(
            &socket,
            Capabilities {
                list: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        match host.worker("p").run(Job::List { project: project() }) {
            Some(PluginEvent::Sessions { result, .. }) => {
                assert_eq!(result.unwrap()[0].id, "s1");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_close_notice_never_launches_the_plugin() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("launched");
        let script = format!("touch '{}'", marker.display());
        let mut host = host(dir.path(), config(Some(sh(&script)), None));
        let job = Job::Close {
            values: None,
            project: project(),
            session_id: "s1".into(),
        };
        assert!(host.worker("p").run(job).is_none());
        assert!(!marker.exists());
    }

    #[test]
    fn close_notices_go_to_plugins_that_want_them() {
        // (close, close_listed) ⇒ whether the notice is delivered.
        for (close, close_listed, delivered) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("fake.sock");
            let closed = spawn_fake_closes(
                &socket,
                Capabilities {
                    close,
                    close_listed,
                    ..Default::default()
                },
            );
            let mut host = host(dir.path(), config(None, Some(&socket)));
            let job = Job::Close {
                values: None,
                project: project(),
                session_id: "s1".into(),
            };
            assert!(host.worker("p").run(job).is_none());
            let got = closed.recv_timeout(Duration::from_millis(500)).ok();
            assert_eq!(
                got.as_deref(),
                delivered.then_some("s1"),
                "close={close} close_listed={close_listed}"
            );
        }
    }

    #[test]
    fn closing_can_be_confirmed_and_reports_its_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("fake.sock");
        let closed = spawn_fake_closes(
            &socket,
            Capabilities {
                close_listed: true,
                close_form: true,
                ..Default::default()
            },
        );
        let mut host = host(dir.path(), config(None, Some(&socket)));
        let form = |id: &str| Job::CloseForm {
            project: project(),
            session_id: id.into(),
        };
        match host.worker("p").run(form("wt")) {
            Some(PluginEvent::Form {
                purpose, result, ..
            }) => {
                assert_eq!(purpose, FormFor::Close);
                assert_eq!(result.unwrap().title, "Close wt?");
            }
            other => panic!("{other:?}"),
        }
        match host.worker("p").run(form("main")) {
            Some(PluginEvent::Form { result, .. }) => {
                assert!(result.unwrap_err().to_string().contains("main session"));
            }
            other => panic!("{other:?}"),
        }
        let confirmed = |id: &str| Job::Close {
            project: project(),
            session_id: id.into(),
            values: Some(BTreeMap::new()),
        };
        match host.worker("p").run(confirmed("wt")) {
            Some(PluginEvent::Closed { result, .. }) => assert!(result.is_ok()),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            closed
                .recv_timeout(Duration::from_millis(500))
                .ok()
                .as_deref(),
            Some("wt")
        );
        match host.worker("p").run(confirmed("stuck")) {
            Some(PluginEvent::Closed { result, .. }) => {
                assert!(result.unwrap_err().to_string().contains("uncommitted"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_listing_says_whether_closing_a_tab_ends_its_session() {
        for close_listed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("fake.sock");
            let _seen = spawn_fake(
                &socket,
                Capabilities {
                    projects: true,
                    close_listed,
                    ..Default::default()
                },
            );
            let mut host = host(dir.path(), config(None, Some(&socket)));
            match host.worker("p").run(Job::ListProjects) {
                Some(PluginEvent::Projects { result, .. }) => {
                    assert_eq!(result.unwrap().unwrap().can_close, close_listed);
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn an_unconfigured_plugin_is_reported_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let mut host = PluginHost::new(BTreeMap::new(), dir.path().to_path_buf());
        let err = attached(host.worker("ghost").run(attach_job())).unwrap_err();
        assert!(err.to_string().contains("[plugin.ghost]"), "{err}");
    }
}
