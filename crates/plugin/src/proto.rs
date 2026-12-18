//! Wire types for the wrk session-plugin protocol.
//!
//! wrk connects to the plugin's socket, writes one [`Request`] as a line of
//! JSON, reads one reply line, and closes. A reply is the method's response
//! object plus an `ok` envelope field; `{"ok": false, "error": "…"}` reports a
//! failure, which wrk shows to the user. Use [`ok_reply`] / [`error_reply`] to
//! write replies and [`parse_reply`] to read them so both sides agree on the
//! envelope.
//!
//! Every optional field defaults, and unknown fields are ignored, so a plugin
//! built against an older version of these types keeps working.

use std::collections::BTreeMap;
use std::fmt::Display;

use anyhow::{Result, anyhow};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// One request from wrk to a plugin, internally tagged by `method`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Request {
    /// Handshake: report name, version, and supported [`Capabilities`]
    /// ([`HelloResponse`]). Optional — a plugin that doesn't answer it is
    /// treated as having no optional capabilities.
    Hello,
    /// List the sessions available for a project, for the new-tab picker
    /// ([`ListResponse`]). Only sent when the plugin advertises `list`.
    ListSessions { project: ProjectPayload },
    /// Resolve the command to spawn for one pane ([`AttachResponse`]). The only
    /// method a plugin must implement.
    Attach(AttachRequest),
    /// Best-effort notice that a tab hosting `session_id` closed. Only sent
    /// when the plugin advertises `close`; the reply body is ignored.
    Close {
        project: ProjectPayload,
        session_id: String,
        /// Present (the confirmation form's values, usually empty) only when
        /// the person confirmed the close in the `close_form`. Absent for a
        /// plain close: a plugin that asks for confirmation should only do
        /// anything destructive when this is present. A confirmed close is
        /// answered with an `ok` envelope; an error is shown to the person.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        values: Option<BTreeMap<String, String>>,
    },
    /// Describe the confirmation for closing listed tab `session_id`
    /// ([`FormResponse`]): wrk shows it and sends `close` with the values only
    /// if the person confirms. An error reply refuses the close (the tab
    /// stays). Only sent with `close_form` (and `close_listed`).
    CloseForm {
        project: ProjectPayload,
        session_id: String,
    },
    /// List the projects the plugin provides itself, for its own group in
    /// wrk's sidebar ([`ProjectsResponse`]). Only sent when the plugin
    /// advertises `projects`. These projects are not in `projects.toml`: wrk
    /// shows exactly what the latest listing says, and asks again periodically.
    ListProjects,
    /// Describe the form for creating a project or session ([`FormResponse`]).
    /// `project` is the listed project the person was in, when there was one,
    /// so the form can preselect it. Only sent with the `create` capability.
    CreateForm {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectPayload>,
    },
    /// Create what the filled-in form describes ([`CreateResponse`]): `values`
    /// maps each visible field's `id` to its value. Only sent with `create`.
    Create {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectPayload>,
        #[serde(default)]
        values: BTreeMap<String, String>,
    },
    /// Describe the form for removing one of the plugin's listed projects, or
    /// the session `session_id` in it ([`FormResponse`]): what removing means
    /// is the plugin's to say, and the form is how the person confirms it.
    /// Only sent with the `remove` capability.
    RemoveForm {
        project: ProjectPayload,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// Remove what the filled-in removal form describes ([`RemoveResponse`]),
    /// for the same `project` and `session_id`. Only sent with `remove`.
    Remove {
        project: ProjectPayload,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default)]
        values: BTreeMap<String, String>,
    },
    /// The command that copies one file of an [`Offer`] to its stdout
    /// ([`TransferResponse`]), for a file the person accepted. `session_id`
    /// is the session of the tab the offer named, or for an offer from a
    /// project's shell the session the shell was attached for (if any). Only
    /// sent with `fetch`.
    Fetch {
        project: ProjectPayload,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// The offer's [`Offer::offer`].
        offer: String,
        /// The file's [`OfferedFile::name`].
        file: String,
    },
    /// wrk is done with [`Offer`] `offer`: how it ended, and for a received
    /// one what became of each file. Sent once per offer that names a tab or
    /// project of this plugin, after the last `fetch`. `project` and
    /// `session_id` are as on the offer's `fetch`es. The reply body is
    /// ignored, and so is an error reply, so a plugin that doesn't know this
    /// request changes nothing. Only sent with `fetch`.
    OfferEnded {
        project: ProjectPayload,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// The offer's [`Offer::offer`].
        offer: String,
        outcome: OfferOutcome,
        /// Why wrk refused the offer (with [`OfferOutcome::Refused`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// Each offered file's result (with [`OfferOutcome::Received`]), in
        /// the offer's order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        files: Vec<OfferedResult>,
    },
    /// The command that stores a local file in session `session_id`
    /// ([`TransferResponse`]). wrk writes the file's `size` bytes to the
    /// command's stdin and closes it; the command's last line of output is
    /// where the file now is in the session, which wrk types into the pane.
    /// Only sent with `put`.
    Put {
        project: ProjectPayload,
        /// The session of the pane the file is for: an agent tab's, or for
        /// the shell pane the session its shell was attached for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        /// The file's name (no directory).
        name: String,
        size: u64,
    },
    /// The command that connects to TCP port `port` on the loopback interface
    /// of session `session_id`'s machine ([`TransferResponse`]): its stdin is
    /// written to the port and what the port answers is read from its stdout,
    /// as `ssh -W 127.0.0.1:<port> <host>` does. wrk asks for it when the
    /// person opens a sign-in link from one of the plugin's panes whose
    /// `redirect_uri` is a loopback address (an OAuth callback, such as an
    /// MCP server's login): wrk listens on that port on this machine, and
    /// runs the command once per connection the browser makes to it, so the
    /// callback reaches the program waiting for it in the session. Only sent
    /// with `forward`.
    Forward {
        project: ProjectPayload,
        /// The session of the pane the link came from: an agent tab's, or
        /// for the shell pane the session its shell was attached for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        port: u16,
    },
    /// List the pull requests the plugin's sessions opened ([`PrsResponse`]),
    /// including those of sessions that have since closed. Only sent with the
    /// `prs` capability, on the same cadence as `list_projects`.
    ListPrs,
    /// Describe the form for running [`PluginAction`] `action` (one whose
    /// `form` is set) on what it was listed on: the group (no `project`), a
    /// listed `project`, or its session `session_id` ([`FormResponse`]). Only
    /// sent with the `actions` capability.
    ActionForm {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectPayload>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    /// Run [`PluginAction`] `action` on what it was listed on ([`ActionResponse`]).
    /// `values` is the filled-in [`Request::ActionForm`]'s, or empty for an
    /// action without a form. Only sent with the `actions` capability.
    Action {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<ProjectPayload>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default)]
        values: BTreeMap<String, String>,
    },
}

/// The project a request is about: its name, its local directory, and the
/// opaque `[project.plugin_config]` table from wrk's `projects.toml`. A plugin
/// uses these to decide which box / session the request maps to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPayload {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, String>,
}

/// Which pane an [`AttachRequest`] is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachKind {
    /// A primary-pane agent tab.
    Agent,
    /// The project's shell pane. Only sent when the plugin advertises `shell`;
    /// a reply with an empty `command` makes wrk fall back to a local shell.
    Shell,
}

/// Ask the plugin for the process to spawn for one pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachRequest {
    pub project: ProjectPayload,
    /// The session to re-attach, or `None` to let the plugin pick or create one.
    /// On a shell attach for a project the plugin listed (`projects`), it is
    /// the session of the tab on screen, so the shell can follow the tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub kind: AttachKind,
    /// True only when the user explicitly asked for a brand-new session (the
    /// picker's "New session"). With `session_id: None` this means "create a
    /// new one"; `fresh: false` with no id means "attach the project's
    /// current/default session".
    #[serde(default)]
    pub fresh: bool,
    /// The tab's display name — a hint the plugin may use when creating.
    #[serde(default)]
    pub name: String,
    /// wrk's IPC socket (`WRK_SOCK`), sent only when the plugin advertised the
    /// `status` or `fetch` capability. To report the tab's state, connect here and send
    /// the same line `wrk hook` sends —
    /// `{"cmd":"status","tab":"<wrk_tab>","kind":"busy"|"stopped"|"waiting"}` —
    /// and wrk shows it in the sidebar exactly like a local hook. Omit a
    /// `session_id` from those lines unless the session really changed. An
    /// [`Offer`] line offers the tab's files to the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrk_sock: Option<String>,
    /// The tab id (`WRK_TAB`) to tag pushed status with. `None` for the shell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrk_tab: Option<String>,
}

/// Optional features a plugin supports, from its [`HelloResponse`]. All
/// default to `false`, so a plugin that only implements `attach` degrades
/// gracefully: "New session" only, a local shell, no close notices, and the
/// idle-time status heuristic.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    /// `list_sessions` is supported (the picker can show real sessions).
    pub list: bool,
    /// `attach` with `kind: "shell"` can return a shell command for the project.
    pub shell: bool,
    /// The plugin pushes tab status over `wrk_sock` (see
    /// [`AttachRequest::wrk_sock`]).
    pub status: bool,
    /// `close` notices are wanted.
    pub close: bool,
    /// `list_projects` is supported: the plugin lists its own projects, which
    /// wrk shows as a sidebar group of their own.
    pub projects: bool,
    /// `create_form` and `create` are supported: wrk can create projects and
    /// sessions with a form the plugin describes.
    pub create: bool,
    /// `remove_form` and `remove` are supported: wrk can remove the plugin's
    /// listed projects and sessions, with a form the plugin describes.
    pub remove: bool,
    /// Closing one of the plugin's listed tabs (`projects`) ends its session:
    /// wrk sends `close` for it and drops the tab, and the plugin is expected
    /// to stop the session so later listings no longer include it. Without
    /// it, closing a listed tab only detaches its pane and the tab stays.
    /// Enough on its own: it does not need `close` as well.
    pub close_listed: bool,
    /// `close_form` is supported (with `close_listed`): wrk asks the plugin
    /// for a confirmation before closing one of its listed tabs, and sends
    /// `close` with `values` once the person confirms.
    pub close_form: bool,
    /// Sessions can send files to wrk: the plugin pushes an [`Offer`] line
    /// over `wrk_sock`, wrk asks the person, and `fetch`es each accepted
    /// file. Like `status`, it makes agent `attach`es carry `wrk_sock` and
    /// `wrk_tab`.
    pub fetch: bool,
    /// `put` is supported: wrk can send local files into a session (a file
    /// dropped or pasted into one of its panes, or picked with a key).
    pub put: bool,
    /// `forward` is supported: a sign-in link opened from one of the plugin's
    /// panes gets its loopback callback carried to the session's machine.
    pub forward: bool,
    /// `list_prs` is supported: the plugin reports the pull requests its
    /// sessions opened, which wrk shows beside its own.
    pub prs: bool,
    /// `action_form` and `action` are supported: the [`PluginAction`]s a
    /// listing attaches to its group, projects and sessions are offered in
    /// their context menus, and run by the plugin.
    pub actions: bool,
}

/// Reply to [`Request::Hello`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HelloResponse {
    pub name: String,
    pub version: String,
    pub capabilities: Capabilities,
}

/// Lifecycle state of a plugin session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Running,
    Stopped,
    #[default]
    Unknown,
}

/// What a session's agent is doing, as a listing reports it. wrk shows it on
/// tabs that have no live pane (a live pane's own status reports win).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    /// Working on a turn.
    Busy,
    /// Blocked on the person (a permission prompt, a question).
    Waiting,
    /// Done with its turn, or not running.
    Idle,
    /// A status this version of the protocol doesn't know.
    #[serde(other)]
    Unknown,
}

/// One session the plugin offers for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginSession {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub state: SessionState,
    /// The agent's activity, when the plugin knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentStatus>,
    /// A few words shown dimmed after the session's name in the sidebar (what
    /// it has cost, say). Only read from a [`Request::ListProjects`] listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What the session's context menu offers beyond wrk's own items (with
    /// the `actions` capability). Only read from a listing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginAction>,
}

/// Something a plugin can do to its group, a listed project, or a session,
/// offered in that thing's context menu (with the `actions` capability):
/// "Restart", "Snapshot", "New session on this box". Choosing it sends
/// [`Request::Action`], after [`Request::ActionForm`] when `form` is set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginAction {
    /// Sent back as the request's `action`.
    pub id: String,
    /// The menu item's label.
    pub label: String,
    /// Ask for a form first (to confirm, or to collect values).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub form: bool,
}

/// Reply to [`Request::Action`]: like a create's, wrk lists the plugin's
/// projects again and opens `project` (and its tab `session`) once a listing
/// includes them, so an action can make something new as well as change it.
pub type ActionResponse = CreateResponse;

/// Reply to [`Request::ListSessions`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListResponse {
    pub sessions: Vec<PluginSession>,
}

/// One project a plugin lists for its sidebar group ([`Request::ListProjects`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteProject {
    /// Stable across listings: wrk keys the project (and its live panes) by it.
    pub id: String,
    /// Shown in the sidebar.
    pub name: String,
    /// A word or two shown dimmed beside the name ("stopped", "starting"), or
    /// nothing for the ordinary state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// A few words shown dimmed after the name and `state` in the sidebar
    /// (what the machine has cost, say); cut short first on a narrow sidebar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Sent back as [`ProjectPayload::config`] on every request about this
    /// project, so the plugin can tell what it is (a box id, say).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, String>,
    /// The project's sessions, in the order wrk lists them as tabs. Attaching
    /// one sends its `id` as the attach's `session_id`.
    pub sessions: Vec<PluginSession>,
    /// What the project's context menu offers beyond wrk's own items (with
    /// the `actions` capability).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginAction>,
}

/// Reply to [`Request::ListProjects`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectsResponse {
    /// The sidebar group's heading; `None` ⇒ the plugin's name in settings.toml.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// A few words shown dimmed after the group's heading; wrk's own note
    /// (loading, unavailable) wins over it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub projects: Vec<RemoteProject>,
    /// What the group heading's context menu offers beyond wrk's own items
    /// (with the `actions` capability): "New VM", say.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginAction>,
}

/// How a [`FormField`] is edited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    /// One of `options`, cycled with ←/→.
    Select,
    /// A line of text. (Also what an unknown kind falls back to.)
    #[default]
    #[serde(other)]
    Text,
}

/// One choice of a select field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormOption {
    /// What `create` receives.
    pub value: String,
    /// What the person sees; empty ⇒ `value`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// Show a field only while another field has one of some values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShowIf {
    pub field: String,
    pub equals: Vec<String>,
}

/// One input of a [`FormResponse`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormField {
    /// The key of this field's value in [`Request::Create`]'s `values`.
    pub id: String,
    pub label: String,
    pub kind: FieldKind,
    /// wrk refuses to submit while a visible required field is empty.
    pub required: bool,
    /// The initial value (for a select, an option's `value`; else its first).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// Shown dimmed in an empty text field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// A line of guidance shown while the field has focus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// A select's choices.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<FormOption>,
    /// When set, the field is shown (and sent) only while it holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_if: Option<ShowIf>,
}

impl FormField {
    /// Whether the field is shown, given the form's current values.
    pub fn visible(&self, values: &BTreeMap<String, String>) -> bool {
        self.show_if.as_ref().is_none_or(|cond| {
            values
                .get(&cond.field)
                .is_some_and(|v| cond.equals.iter().any(|e| e == v))
        })
    }
}

/// Reply to [`Request::CreateForm`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormResponse {
    /// The dialog's title.
    pub title: String,
    /// A paragraph shown above the fields: what submitting will do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub fields: Vec<FormField>,
    /// The submit action's label; `None` ⇒ "Create" (or "Remove", for a
    /// removal form).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub submit: Option<String>,
}

/// Reply to [`Request::Create`]. wrk lists the plugin's projects again, then
/// opens `project` (and its tab `session`) once a listing includes them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreateResponse {
    /// The listed project's `id` to open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The session (tab) to show in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// A line for the status bar ("starting box-3; the session appears once
    /// it's up").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Reply to [`Request::Remove`]. wrk lists the plugin's projects again, so
/// what was removed leaves the sidebar once a listing no longer has it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoveResponse {
    /// A line for the status bar ("terminating box-3").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Reply to [`Request::Attach`]: the process wrk should spawn in the pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttachResponse {
    /// Argv of the process to spawn. Empty ⇒ the plugin declined (for a shell
    /// attach, wrk falls back to a local shell; for an agent it's an error).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Extra environment for the process, merged over wrk's own `WRK_*`
    /// variables (so the plugin can override or forward them).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Working directory; `None` ⇒ the project's local path.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The session id the plugin attached or created. wrk records it and sends
    /// it back on the next attach for this tab, so reopening resumes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// Reply to [`Request::Fetch`] and [`Request::Put`]: the process that moves
/// one file's bytes. It runs locally with no terminal, its stdin (for a
/// `put`) or stdout (for a `fetch`) carrying the file, and exits 0 once the
/// whole file is through. Its stderr's last line is shown if it fails.
///
/// Also the reply to [`Request::Forward`]: the process that carries one
/// connection, its stdin to the session's port and the port's answer to its
/// stdout, exiting when the port closes the connection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferResponse {
    /// Argv of the process. Empty ⇒ the plugin can't move this file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// Extra environment for it, over wrk's own.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

impl TransferResponse {
    /// The plugin returned nothing to run.
    pub fn is_declined(&self) -> bool {
        self.command
            .first()
            .is_none_or(|program| program.is_empty())
    }
}

/// One file of an [`Offer`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfferedFile {
    /// Where it goes, relative to the folder wrk receives into: plain path
    /// components only (`report.md`, `img/chart.png`), so files offered
    /// together keep their layout and a document's relative links still
    /// work. wrk refuses an offer with any other name.
    pub name: String,
    /// Its size in bytes, shown to the person. A fetch that delivers a
    /// different number of bytes fails.
    pub size: u64,
    /// Open it in a markdown tab once it arrives, as `wrk view` would.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

/// Files a session offers to send to wrk. A plugin with the `fetch`
/// capability pushes one as a line on `wrk_sock` (see [`Offer::line`]), like a
/// status line; wrk sends no reply. wrk shows the files and their sizes, and
/// if the person accepts, sends a `fetch` for each one. However it ends, wrk
/// then sends one [`Request::OfferEnded`].
///
/// An offer comes from an agent tab (`tab`) or from a project's shell pane
/// (`project`): exactly one of the two. wrk refuses one naming both or
/// neither.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Offer {
    /// The tab (`wrk_tab`) whose session offers them. Empty for an offer from
    /// a shell pane.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tab: String,
    /// The project (its key: the `project.name` of the shell's attach, which
    /// is also the shell pane's `WRK_PROJECT`) whose remote shell pane offers
    /// them. Empty for an offer from a tab.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The plugin's id for this offer, sent back on each `fetch`.
    pub offer: String,
    pub files: Vec<OfferedFile>,
    /// How long the person has to answer, in seconds from when wrk reads the
    /// offer. Once it passes, wrk takes the prompt down and sends
    /// `offer_ended` with [`OfferOutcome::Expired`]. `None`: the prompt
    /// waits for an answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
}

/// How an [`Offer`] ended, in [`Request::OfferEnded`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfferOutcome {
    /// The person accepted, and every accepted file's `fetch` has finished,
    /// whether it worked or not (see [`OfferedResult`]).
    Received,
    /// The person declined.
    Declined,
    /// Nobody answered within the offer's `expires_in`.
    Expired,
    /// wrk wouldn't ask (a bad file name, a tab that isn't open, …); the
    /// request's `error` says why.
    Refused,
}

/// What became of one file of a received [`Offer`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OfferedResult {
    /// The file's [`OfferedFile::name`].
    pub name: String,
    /// Where it was saved on wrk's machine. `None` when it wasn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Whether it was opened as a document.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub opened: bool,
    /// Why it wasn't saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Offer {
    /// The line to write to `wrk_sock`: `{"cmd":"offer","tab":…}`.
    pub fn line(&self) -> String {
        let mut line = serde_json::json!({ "cmd": "offer" });
        if let (Some(line), Ok(serde_json::Value::Object(fields))) =
            (line.as_object_mut(), serde_json::to_value(self))
        {
            line.extend(fields);
        }
        line.to_string()
    }
}

/// Whether a pull request is open, and how it ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PrState {
    Open,
    /// Open, as a draft.
    Draft,
    Merged,
    /// Closed without merging.
    Closed,
    /// Not polled yet, or a state this version doesn't know.
    #[default]
    #[serde(other)]
    Unknown,
}

impl PrState {
    /// Merged or closed: nothing will change any more.
    pub fn is_finished(self) -> bool {
        matches!(self, PrState::Merged | PrState::Closed)
    }
}

/// The combined state of a pull request's checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Checks {
    Pending,
    Passing,
    Failing,
    /// A value this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// A pull request's review decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// A value this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// A pull request a session opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PullRequest {
    /// `https://github.com/<owner>/<repo>/pull/<n>`: what identifies it.
    pub url: String,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    /// From the first status poll.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Unix seconds, when the session opened it.
    pub opened_at: u64,
    pub state: PrState,
    /// `None`: no checks, or not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Checks>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    /// Unix seconds of the last successful status poll.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
}

impl PullRequest {
    /// A pull request known only by its URL, as a session just opened it:
    /// `repo` and `number` parsed from a `github.com` URL (`None` for any
    /// other), the status unknown until it's polled.
    pub fn from_url(url: &str, opened_at: u64) -> Option<PullRequest> {
        let rest = url.strip_prefix("https://github.com/")?;
        let mut parts = rest.split('/');
        let (owner, name, pull, number) =
            (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if owner.is_empty() || name.is_empty() || pull != "pull" || parts.next().is_some() {
            return None;
        }
        let number = number.parse().ok()?;
        Some(PullRequest {
            url: url.to_string(),
            repo: format!("{owner}/{name}"),
            number,
            opened_at,
            ..Default::default()
        })
    }
}

/// One pull request with the session that opened it, as [`PrsResponse`]
/// lists them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionPr {
    /// The [`RemoteProject::id`] the session belongs to.
    pub project: String,
    /// The [`PluginSession::id`] that opened it.
    pub session: String,
    /// False once the session was closed (its PRs are still listed).
    pub session_live: bool,
    #[serde(flatten)]
    pub pr: PullRequest,
}

/// Reply to [`Request::ListPrs`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrsResponse {
    pub prs: Vec<SessionPr>,
}

impl AttachResponse {
    /// The plugin returned nothing to spawn.
    pub fn is_declined(&self) -> bool {
        self.command
            .first()
            .is_none_or(|program| program.is_empty())
    }
}

/// Render a success reply line for `body` (which must serialize to a JSON
/// object): its fields with `"ok": true` in front.
pub fn ok_reply<T: Serialize>(body: &T) -> Result<String> {
    let serde_json::Value::Object(fields) = serde_json::to_value(body)? else {
        return Err(anyhow!("a reply body must serialize to a JSON object"));
    };
    let mut reply = serde_json::Map::with_capacity(fields.len() + 1);
    reply.insert("ok".into(), true.into());
    reply.extend(fields);
    Ok(serde_json::Value::Object(reply).to_string())
}

/// Render an error reply line: `{"ok":false,"error":"<message>"}`.
pub fn error_reply(message: impl Display) -> String {
    serde_json::json!({ "ok": false, "error": message.to_string() }).to_string()
}

/// Render an error reply line that also offers `actions`:
/// `{"ok":false,"error":"<message>","actions":[…]}`. Only a failed
/// [`Request::ListProjects`] reads them (with the `actions` capability): they
/// replace the group heading's actions while the listing keeps failing, so the
/// fix ("Sign in…") is one menu item away. With no actions it is
/// [`error_reply`].
pub fn error_reply_with_actions(message: impl Display, actions: &[PluginAction]) -> String {
    let mut reply = serde_json::json!({ "ok": false, "error": message.to_string() });
    if !actions.is_empty() {
        reply["actions"] = serde_json::to_value(actions).unwrap_or_default();
    }
    reply.to_string()
}

/// A plugin's `{"ok": false}` reply, as the error [`parse_reply`] returns (so
/// `err.downcast_ref::<ErrorReply>()` finds it, through any context added
/// since). It displays as the plugin's message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErrorReply {
    pub message: String,
    /// The reply's `actions` (see [`error_reply_with_actions`]); a malformed
    /// list is ignored.
    pub actions: Vec<PluginAction>,
}

impl Display for ErrorReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ErrorReply {}

/// Parse a reply line into `T`, turning an `{"ok": false}` envelope into an
/// `Err` carrying the plugin's message. The envelope's `ok` field is otherwise
/// ignored.
pub fn parse_reply<T: DeserializeOwned>(line: &str) -> Result<T> {
    let line = line.trim();
    if line.is_empty() {
        return Err(anyhow!("the plugin closed the connection without replying"));
    }
    let value: serde_json::Value =
        serde_json::from_str(line).map_err(|e| anyhow!("malformed reply ({e}): {line}"))?;
    if value.get("ok").and_then(serde_json::Value::as_bool) == Some(false) {
        let message = value
            .get("error")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("the plugin reported an unspecified error")
            .to_string();
        let actions = value
            .get("actions")
            .and_then(|a| serde_json::from_value(a.clone()).ok())
            .unwrap_or_default();
        return Err(ErrorReply { message, actions }.into());
    }
    serde_json::from_value(value).map_err(|e| anyhow!("unexpected reply ({e}): {line}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> ProjectPayload {
        ProjectPayload {
            name: "svc".into(),
            path: "/home/me/svc".into(),
            config: BTreeMap::from([("box".to_string(), "i-0abc".to_string())]),
        }
    }

    #[test]
    fn requests_round_trip_with_method_tags() {
        let attach = Request::Attach(AttachRequest {
            project: project(),
            session_id: Some("sess-1".into()),
            kind: AttachKind::Agent,
            fresh: false,
            name: "svc".into(),
            wrk_sock: Some("/run/user/1000/wrk/sock/wrk-7.sock".into()),
            wrk_tab: Some("tab0".into()),
        });
        let json = serde_json::to_string(&attach).unwrap();
        assert!(json.contains(r#""method":"attach""#), "{json}");
        assert!(json.contains(r#""kind":"agent""#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), attach);

        assert_eq!(
            serde_json::to_string(&Request::Hello).unwrap(),
            r#"{"method":"hello"}"#
        );
        let close = Request::Close {
            project: project(),
            session_id: "s".into(),
            values: None,
        };
        let json = serde_json::to_string(&close).unwrap();
        assert!(json.contains(r#""method":"close""#), "{json}");
        // An unconfirmed close carries no `values` at all.
        assert!(!json.contains("values"), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), close);
        let confirmed = Request::Close {
            project: project(),
            session_id: "s".into(),
            values: Some(BTreeMap::new()),
        };
        let json = serde_json::to_string(&confirmed).unwrap();
        assert!(json.contains(r#""values":{}"#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), confirmed);
        let form = Request::CloseForm {
            project: project(),
            session_id: "s".into(),
        };
        let json = serde_json::to_string(&form).unwrap();
        assert!(json.contains(r#""method":"close_form""#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), form);
    }

    #[test]
    fn a_minimal_attach_request_parses() {
        // A plugin must accept a request carrying only the required fields.
        let req: Request = serde_json::from_str(
            r#"{"method":"attach","project":{"name":"p","path":"/p"},"kind":"shell"}"#,
        )
        .unwrap();
        let Request::Attach(a) = req else {
            panic!("not an attach")
        };
        assert_eq!(a.kind, AttachKind::Shell);
        assert!(a.session_id.is_none() && !a.fresh && a.wrk_sock.is_none());
    }

    #[test]
    fn an_error_reply_can_carry_actions() {
        let sign_in = PluginAction {
            id: "sign-in".into(),
            label: "Sign in".into(),
            form: true,
        };
        let line = error_reply_with_actions("not signed in", std::slice::from_ref(&sign_in));
        assert_eq!(
            line,
            r#"{"ok":false,"error":"not signed in","actions":[{"id":"sign-in","label":"Sign in","form":true}]}"#
        );
        let err = parse_reply::<ProjectsResponse>(&line).unwrap_err();
        assert_eq!(err.to_string(), "not signed in");
        let reply = err.downcast_ref::<ErrorReply>().unwrap();
        assert_eq!(reply.actions, vec![sign_in]);
        // Through added context too.
        let err = err.context("listing");
        assert_eq!(err.downcast_ref::<ErrorReply>().unwrap().actions.len(), 1);

        // Without actions it is the plain error reply; malformed ones are ignored.
        assert_eq!(error_reply_with_actions("x", &[]), error_reply("x"));
        let err =
            parse_reply::<ProjectsResponse>(r#"{"ok":false,"error":"x","actions":3}"#).unwrap_err();
        assert!(err.downcast_ref::<ErrorReply>().unwrap().actions.is_empty());
    }

    #[test]
    fn ok_reply_round_trips_through_parse_reply() {
        let resp = AttachResponse {
            command: vec!["ssh".into(), "-t".into(), "box".into()],
            env: BTreeMap::from([("FOO".to_string(), "bar".to_string())]),
            cwd: Some("/srv".into()),
            session_id: Some("sess-9".into()),
        };
        let line = ok_reply(&resp).unwrap();
        assert!(line.starts_with(r#"{"ok":true,"#), "{line}");
        assert_eq!(parse_reply::<AttachResponse>(&line).unwrap(), resp);
    }

    #[test]
    fn error_envelope_becomes_err_with_the_plugins_message() {
        let err = parse_reply::<AttachResponse>(&error_reply("no such box")).unwrap_err();
        assert_eq!(err.to_string(), "no such box");
    }

    #[test]
    fn empty_or_garbage_replies_are_errors() {
        assert!(parse_reply::<HelloResponse>("").is_err());
        assert!(parse_reply::<HelloResponse>("not json").is_err());
        // A non-object body can't be a reply.
        assert!(ok_reply(&"just a string").is_err());
    }

    #[test]
    fn declined_means_nothing_to_run() {
        assert!(AttachResponse::default().is_declined());
        let blank = AttachResponse {
            command: vec![String::new()],
            ..Default::default()
        };
        assert!(blank.is_declined());
        let real = AttachResponse {
            command: vec!["bash".into()],
            ..Default::default()
        };
        assert!(!real.is_declined());
    }

    #[test]
    fn project_listings_and_forms_round_trip_and_tolerate_the_unknown() {
        assert_eq!(
            serde_json::to_string(&Request::ListProjects).unwrap(),
            r#"{"method":"list_projects"}"#
        );
        let create = Request::Create {
            project: Some(project()),
            values: BTreeMap::from([("box".to_string(), "new".to_string())]),
        };
        let json = serde_json::to_string(&create).unwrap();
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), create);
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"method":"create_form"}"#).unwrap(),
            Request::CreateForm { project: None }
        );
        let remove = Request::Remove {
            project: project(),
            session_id: Some("p/main".into()),
            values: BTreeMap::from([("confirm".to_string(), "box-1".to_string())]),
        };
        let json = serde_json::to_string(&remove).unwrap();
        assert!(json.starts_with(r#"{"method":"remove","#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), remove);
        let form = Request::RemoveForm {
            project: project(),
            session_id: None,
        };
        let json = serde_json::to_string(&form).unwrap();
        assert!(!json.contains("session_id"), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), form);
        let removed: RemoveResponse = parse_reply(r#"{"ok":true,"message":"gone"}"#).unwrap();
        assert_eq!(removed.message.as_deref(), Some("gone"));

        let listing: ProjectsResponse = parse_reply(
            r#"{"ok":true,"group":"boxes","projects":[{"id":"b1","name":"box-1","state":"stopped",
                "config":{"box":"b1"},"sessions":[{"id":"p/main","name":"svc-main","status":"thinking"},
                {"id":"p/x","status":"busy","extra":1}]}]}"#,
        )
        .unwrap();
        assert_eq!(listing.group.as_deref(), Some("boxes"));
        let sessions = &listing.projects[0].sessions;
        assert_eq!(sessions[0].status, Some(AgentStatus::Unknown));
        assert_eq!(sessions[1].status, Some(AgentStatus::Busy));

        let form: FormResponse = parse_reply(
            r#"{"ok":true,"title":"New session","fields":[
                {"id":"box","label":"Box","kind":"select","options":[{"value":"b1","label":"box-1"},{"value":"new"}]},
                {"id":"box_name","label":"Name","required":true,"show_if":{"field":"box","equals":["new"]}},
                {"id":"when","label":"When","kind":"calendar"}]}"#,
        )
        .unwrap();
        assert_eq!(form.fields[0].kind, FieldKind::Select);
        assert_eq!(
            form.fields[2].kind,
            FieldKind::Text,
            "unknown kinds read as text"
        );
        let mut values = BTreeMap::from([("box".to_string(), "b1".to_string())]);
        assert!(!form.fields[1].visible(&values));
        values.insert("box".into(), "new".into());
        assert!(form.fields[1].visible(&values));
        assert!(form.fields[0].visible(&values));
    }

    #[test]
    fn actions_ride_listings_and_their_requests_round_trip() {
        let listing: ProjectsResponse = parse_reply(
            r#"{"ok":true,"actions":[{"id":"new-box","label":"New box","form":true}],
                "projects":[{"id":"b1","name":"box-1","actions":[{"id":"restart","label":"Restart"}],
                  "sessions":[{"id":"s1","actions":[{"id":"snap","label":"Snapshot","shiny":1}]}]}]}"#,
        )
        .unwrap();
        assert!(listing.actions[0].form);
        assert_eq!(listing.projects[0].actions[0].id, "restart");
        assert!(
            !listing.projects[0].actions[0].form,
            "form defaults to false"
        );
        assert_eq!(listing.projects[0].sessions[0].actions[0].label, "Snapshot");
        // A listing without actions serializes without them.
        let plain = serde_json::to_string(&ProjectsResponse::default()).unwrap();
        assert!(!plain.contains("actions"), "{plain}");

        for request in [
            Request::ActionForm {
                action: "snap".into(),
                project: Some(project()),
                session_id: Some("s1".into()),
            },
            Request::Action {
                action: "new-box".into(),
                project: None,
                session_id: None,
                values: BTreeMap::from([("name".to_string(), "x".to_string())]),
            },
        ] {
            let json = serde_json::to_string(&request).unwrap();
            assert!(json.contains(r#""method":"action"#), "{json}");
            assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), request);
        }
        let caps: HelloResponse =
            parse_reply(r#"{"ok":true,"name":"x","version":"1","capabilities":{"actions":true}}"#)
                .unwrap();
        assert!(caps.capabilities.actions);
    }

    #[test]
    fn forward_round_trips() {
        let forward = Request::Forward {
            project: project(),
            session_id: Some("s1".into()),
            port: 54545,
        };
        let json = serde_json::to_string(&forward).unwrap();
        assert!(json.starts_with(r#"{"method":"forward","#), "{json}");
        assert!(json.contains(r#""port":54545"#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), forward);
        let caps: HelloResponse =
            parse_reply(r#"{"ok":true,"name":"x","capabilities":{"forward":true}}"#).unwrap();
        assert!(caps.capabilities.forward);
    }

    #[test]
    fn hello_defaults_when_capabilities_are_omitted() {
        let hello: HelloResponse = parse_reply(r#"{"ok":true,"name":"x"}"#).unwrap();
        assert_eq!(hello.capabilities, Capabilities::default());
    }

    #[test]
    fn transfers_round_trip_and_offers_are_status_like_lines() {
        let fetch = Request::Fetch {
            project: project(),
            session_id: Some("s1".into()),
            offer: "o-7".into(),
            file: "img/a.png".into(),
        };
        let json = serde_json::to_string(&fetch).unwrap();
        assert!(json.starts_with(r#"{"method":"fetch","#), "{json}");
        assert_eq!(serde_json::from_str::<Request>(&json).unwrap(), fetch);
        let put: Request = serde_json::from_str(
            r#"{"method":"put","project":{"name":"p","path":"/p"},"name":"a.png","size":3}"#,
        )
        .unwrap();
        assert_eq!(
            put,
            Request::Put {
                project: ProjectPayload {
                    name: "p".into(),
                    path: "/p".into(),
                    config: BTreeMap::new()
                },
                session_id: None,
                name: "a.png".into(),
                size: 3,
            }
        );
        let resp: TransferResponse = parse_reply(r#"{"ok":true,"command":["cat","x"]}"#).unwrap();
        assert!(!resp.is_declined());
        assert!(TransferResponse::default().is_declined());

        let offer = Offer {
            tab: "tab3".into(),
            offer: "o-7".into(),
            expires_in: Some(60),
            files: vec![
                OfferedFile {
                    name: "report.md".into(),
                    size: 12,
                    open: true,
                },
                OfferedFile {
                    name: "img/a.png".into(),
                    size: 3,
                    open: false,
                },
            ],
            ..Default::default()
        };
        let line: serde_json::Value = serde_json::from_str(&offer.line()).unwrap();
        assert_eq!(line["cmd"], "offer");
        assert_eq!(line["tab"], "tab3");
        assert_eq!(line["files"][0]["open"], true);
        assert!(line["files"][1].get("open").is_none(), "false is left out");
        assert!(
            line.get("project").is_none(),
            "an empty project is left out"
        );
        assert_eq!(line["expires_in"], 60);
        assert_eq!(serde_json::from_value::<Offer>(line).unwrap(), offer);

        // From a shell pane: `project` in place of `tab`; an older offer
        // without either new field still reads.
        let shell: Offer = serde_json::from_str(
            r#"{"cmd":"offer","project":"termag/box-1","offer":"o-8","files":[]}"#,
        )
        .unwrap();
        assert_eq!(shell.tab, "");
        assert_eq!(shell.project, "termag/box-1");
        assert_eq!(shell.expires_in, None);
    }

    #[test]
    fn offer_ended_matches_the_documented_line() {
        let line = r#"{"method":"offer_ended","project":{"name":"termag/box-1","path":"/home/me","config":{"box":"box-1"}},"session_id":"p1/main","offer":"o-17","outcome":"received","files":[{"name":"report.md","path":"/home/me/Downloads/wrk/termag/box-1/report.md","opened":true},{"name":"img/chart.png","error":"only 12 KB of the 47 KB it offered arrived"}]}"#;
        let request: Request = serde_json::from_str(line).unwrap();
        let Request::OfferEnded {
            outcome,
            files,
            error,
            ..
        } = &request
        else {
            panic!("{request:?}");
        };
        assert_eq!(*outcome, OfferOutcome::Received);
        assert_eq!(*error, None);
        assert!(files[0].opened && files[0].error.is_none());
        assert_eq!(files[1].path, None);
        let back: serde_json::Value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            back,
            serde_json::from_str::<serde_json::Value>(line).unwrap()
        );

        let refused = Request::OfferEnded {
            project: project(),
            session_id: None,
            offer: "o-1".into(),
            outcome: OfferOutcome::Refused,
            error: Some("a file has no name".into()),
            files: Vec::new(),
        };
        let json = serde_json::to_value(&refused).unwrap();
        assert_eq!(json["outcome"], "refused");
        assert!(json.get("files").is_none() && json.get("session_id").is_none());
        for outcome in ["declined", "expired"] {
            let parsed: OfferOutcome = serde_json::from_value(outcome.into()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), outcome);
        }
    }

    #[test]
    fn pull_requests_round_trip_and_tolerate_the_unknown() {
        assert_eq!(
            serde_json::to_string(&Request::ListPrs).unwrap(),
            r#"{"method":"list_prs"}"#
        );
        let hello: HelloResponse =
            parse_reply(r#"{"ok":true,"capabilities":{"prs":true}}"#).unwrap();
        assert!(hello.capabilities.prs);

        let pr = PullRequest {
            title: Some("Add things".into()),
            state: PrState::Open,
            checks: Some(Checks::Failing),
            review: Some(Review::ChangesRequested),
            checked_at: Some(20),
            ..PullRequest::from_url("https://github.com/o/r/pull/12", 10).unwrap()
        };
        assert_eq!((pr.repo.as_str(), pr.number), ("o/r", 12));
        let listed = PrsResponse {
            prs: vec![SessionPr {
                project: "vm-1".into(),
                session: "s1".into(),
                session_live: true,
                pr: pr.clone(),
            }],
        };
        let line = ok_reply(&listed).unwrap();
        assert!(
            line.contains(r#""url":"https://github.com/o/r/pull/12""#),
            "{line}"
        );
        assert!(line.contains(r#""review":"changes_requested""#), "{line}");
        assert_eq!(parse_reply::<PrsResponse>(&line).unwrap(), listed);

        // Newer states and missing fields still parse.
        let odd: PrsResponse = parse_reply(
            r#"{"ok":true,"prs":[{"project":"p","session":"s","url":"u","state":"queued",
                "checks":"skipped","review":"dismissed","extra":1}]}"#,
        )
        .unwrap();
        let odd = &odd.prs[0];
        assert_eq!(odd.pr.state, PrState::Unknown);
        assert_eq!(odd.pr.checks, Some(Checks::Unknown));
        assert_eq!(odd.pr.review, Some(Review::Unknown));
        assert!(!odd.session_live && odd.pr.number == 0);

        for bad in [
            "https://gitlab.com/o/r/pull/1",
            "https://github.com/o/r/issues/1",
            "https://github.com/o/r/pull/x",
            "https://github.com/o/r/pull/1/files",
        ] {
            assert_eq!(PullRequest::from_url(bad, 0), None, "{bad}");
        }
    }

    #[test]
    fn close_listed_is_its_own_capability() {
        let hello: HelloResponse =
            parse_reply(r#"{"ok":true,"name":"x","capabilities":{"close_listed":true}}"#).unwrap();
        assert!(hello.capabilities.close_listed);
        assert!(!hello.capabilities.close, "it doesn't imply `close`");
    }
}
