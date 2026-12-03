//! The pull requests sessions open.
//!
//! A Claude `PostToolUse` hook on Bash runs `wrk hook pr`, which [`detect`]s
//! a `gh pr create` that printed a PR URL and reports it over the socket
//! (`ipc::Request::Pr`). The app records it against the tab's project and
//! session in [`PrStore`] (`$XDG_STATE_HOME/wrk/prs.json`, kept apart from the
//! hand-edited `projects.toml` because status polls rewrite it), and a
//! [`PrPoller`] thread asks `gh` for each open PR's state every `[prs] poll`.
//! Merged and closed PRs aren't polled again, and are pruned once they've
//! been finished longer than `[prs] keep`. Plugins advertising `prs` report
//! their sessions' PRs themselves ([`PrTracker::set_plugin`]); those are held
//! in memory only, and [`PrTracker::rows`] merges both into one view.
//!
//! `app.rs` is the app's side: the report handler, the event-loop tick, the
//! sidebar markers and the `Alt+g` list.

pub mod app;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use wrk_plugin::proto::{Checks, PrState, PullRequest, Review, SessionPr};

use crate::settings::PrsConfig;

/// Merged and closed PRs show in the list for this long after they finished
/// (`m` shows the older ones too).
pub const SHOW_FINISHED_FOR: u64 = 7 * 86_400;

/// The fields `gh pr view --json` is asked for.
const GH_FIELDS: &str = "title,state,isDraft,mergedAt,statusCheckRollup,reviewDecision";

/// Unix seconds now.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// The PR a `PostToolUse` Bash hook event shows a session opening: the last
/// `https://github.com/<owner>/<repo>/pull/<n>` in the command's stdout, when
/// the command ran `gh pr create`. Anything else (`gh pr view`, a URL in a
/// `git log`, a create that failed) is `None`.
pub fn detect(event: &Value) -> Option<String> {
    let command = event.pointer("/tool_input/command")?.as_str()?;
    if !runs_gh_pr_create(command) {
        return None;
    }
    let response = event.get("tool_response")?;
    let stdout = match response {
        Value::String(s) => s.as_str(),
        _ => response.get("stdout")?.as_str()?,
    };
    last_pr_url(stdout)
}

/// Whether `command` runs `gh pr create` (however it's spaced or chained).
fn runs_gh_pr_create(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    words.windows(3).any(|w| w == ["gh", "pr", "create"])
}

/// The last github.com pull request URL in `text`.
pub fn last_pr_url(text: &str) -> Option<String> {
    const PREFIX: &str = "https://github.com/";
    text.match_indices(PREFIX)
        .filter_map(|(at, _)| {
            let candidate: String = text[at..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "-_./:".contains(*c))
                .collect();
            let candidate = candidate.trim_end_matches(['.', '/', ':']);
            PullRequest::from_url(candidate, 0).map(|_| candidate.to_string())
        })
        .last()
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

/// One recorded PR: the session that opened it, and what's known of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrRecord {
    /// The project key (`Project.name`).
    pub project: String,
    /// The agent session that opened it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The tab's name then, for when the session is gone.
    pub tab_name: String,
    pub pr: PullRequest,
}

/// `prs.json`: every PR recorded, keyed by URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrStore {
    pub prs: Vec<PrRecord>,
}

/// `$XDG_STATE_HOME/wrk/prs.json` (default `~/.local/state/wrk/prs.json`).
pub fn store_path() -> PathBuf {
    let dir = directories::ProjectDirs::from("", "", "wrk")
        .and_then(|d| d.state_dir().map(Path::to_path_buf))
        .unwrap_or_else(|| {
            crate::remote::home_dir()
                .join(".local")
                .join("state")
                .join("wrk")
        });
    dir.join("prs.json")
}

impl PrStore {
    /// The store on disk; empty when there's none yet. Under test, always
    /// empty, so no test sees (or later overwrites) the real file.
    pub fn load() -> Result<PrStore> {
        if cfg!(test) {
            return Ok(PrStore::default());
        }
        PrStore::load_from(&store_path())
    }

    pub fn load_from(path: &Path) -> Result<PrStore> {
        match std::fs::read_to_string(path) {
            Ok(text) if text.trim().is_empty() => Ok(PrStore::default()),
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PrStore::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Write the store. A no-op under test, like `store::save`.
    pub fn save(&self) -> Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        self.save_to(&store_path())
    }

    /// Write the store to `path` atomically (a temporary file renamed over it).
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).context("serializing prs.json")?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text + "\n").with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Record a PR; returns false when its URL is already recorded.
    pub fn record(&mut self, record: PrRecord) -> bool {
        if self.find(&record.pr.url).is_some() {
            return false;
        }
        self.prs.push(record);
        true
    }

    pub fn find(&self, url: &str) -> Option<&PrRecord> {
        self.prs.iter().find(|r| r.pr.url == url)
    }

    /// Fold in a successful status poll; returns whether anything changed.
    pub fn apply_status(&mut self, url: &str, status: &PrStatus, now: u64) -> bool {
        let Some(record) = self.prs.iter_mut().find(|r| r.pr.url == url) else {
            return false;
        };
        let pr = &mut record.pr;
        let before = pr.clone();
        if status.title.is_some() {
            pr.title = status.title.clone();
        }
        pr.state = status.state;
        pr.checks = status.checks;
        pr.review = status.review;
        pr.checked_at = Some(now);
        *pr != before
    }

    /// Drop PRs finished (merged or closed, as of their last poll) for longer
    /// than `keep`. Open ones are never pruned. Returns whether any went.
    pub fn prune(&mut self, keep: Duration, now: u64) -> bool {
        let before = self.prs.len();
        self.prs.retain(|r| {
            !r.pr.state.is_finished()
                || r.pr
                    .checked_at
                    .is_none_or(|at| now.saturating_sub(at) <= keep.as_secs())
        });
        self.prs.len() != before
    }

    /// The URLs still worth polling: everything not merged or closed.
    pub fn open_urls(&self) -> Vec<String> {
        self.prs
            .iter()
            .filter(|r| !r.pr.state.is_finished())
            .map(|r| r.pr.url.clone())
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Status from gh
// ---------------------------------------------------------------------------

/// A PR's state as `gh pr view` reports it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrStatus {
    pub title: Option<String>,
    pub state: PrState,
    pub checks: Option<Checks>,
    pub review: Option<Review>,
}

/// Read `gh pr view --json title,state,isDraft,statusCheckRollup,reviewDecision`.
pub fn parse_gh_view(json: &str) -> Result<PrStatus> {
    let v: Value = serde_json::from_str(json.trim()).context("gh printed something unexpected")?;
    let str_of = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let state = match str_of("state") {
        "OPEN" if v.get("isDraft").and_then(Value::as_bool) == Some(true) => PrState::Draft,
        "OPEN" => PrState::Open,
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => PrState::Unknown,
    };
    let review = match str_of("reviewDecision") {
        "APPROVED" => Some(Review::Approved),
        "CHANGES_REQUESTED" => Some(Review::ChangesRequested),
        "REVIEW_REQUIRED" => Some(Review::ReviewRequired),
        _ => None,
    };
    let checks = v
        .get("statusCheckRollup")
        .and_then(Value::as_array)
        .and_then(|items| rollup(items));
    Ok(PrStatus {
        title: Some(str_of("title").to_string()).filter(|t| !t.is_empty()),
        state,
        checks,
        review,
    })
}

/// The combined state of a check rollup: failing if any check failed, else
/// pending if any is still running, else passing; `None` with no checks.
fn rollup(items: &[Value]) -> Option<Checks> {
    let mut seen = None;
    for item in items {
        let field = |k: &str| item.get(k).and_then(Value::as_str).unwrap_or("");
        // A CheckRun has `status` and, once completed, `conclusion`; a
        // StatusContext has `state`.
        let one = if !field("status").is_empty() && field("status") != "COMPLETED" {
            Checks::Pending
        } else {
            match (field("conclusion"), field("state")) {
                ("SUCCESS" | "NEUTRAL" | "SKIPPED" | "STALE", _) | ("", "SUCCESS") => {
                    Checks::Passing
                }
                ("", "PENDING" | "EXPECTED") => Checks::Pending,
                ("", "") => continue,
                _ => Checks::Failing,
            }
        };
        seen = Some(match (seen, one) {
            (Some(Checks::Failing), _) | (_, Checks::Failing) => Checks::Failing,
            (Some(Checks::Pending), _) | (_, Checks::Pending) => Checks::Pending,
            _ => Checks::Passing,
        });
    }
    seen
}

/// Ask `gh` (the argv `gh`) for one PR's status.
pub fn fetch_status(gh: &[String], url: &str) -> Result<PrStatus> {
    let (program, args) = gh.split_first().ok_or_else(|| anyhow!("no gh command"))?;
    let output = Command::new(program)
        .args(args)
        .args(["pr", "view", url, "--json", GH_FIELDS])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow!("couldn't run `{program}`: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
        return Err(anyhow!(
            "`{program} pr view` failed: {}",
            last.unwrap_or("no output").trim()
        ));
    }
    parse_gh_view(&String::from_utf8_lossy(&output.stdout))
}

// ---------------------------------------------------------------------------
// Poller
// ---------------------------------------------------------------------------

/// One PR's poll result, back from the worker.
#[derive(Debug)]
pub struct PrStatusEvent {
    pub url: String,
    pub result: Result<PrStatus, String>,
}

/// Runs `gh` off the UI thread.
pub struct PrPoller {
    /// The `gh` argv; empty disables polling (tests).
    gh: Vec<String>,
    tx: Sender<PrStatusEvent>,
    rx: Receiver<PrStatusEvent>,
    in_flight: HashSet<String>,
}

impl PrPoller {
    pub fn new(gh: Vec<String>) -> Self {
        let (tx, rx) = channel();
        Self {
            gh,
            tx,
            rx,
            in_flight: HashSet::new(),
        }
    }

    /// Poll `urls` (those not already being polled) on a worker thread.
    pub fn poll(&mut self, urls: Vec<String>) {
        if self.gh.is_empty() {
            return;
        }
        let urls: Vec<String> = urls
            .into_iter()
            .filter(|u| self.in_flight.insert(u.clone()))
            .collect();
        if urls.is_empty() {
            return;
        }
        let gh = self.gh.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for url in urls {
                let result = fetch_status(&gh, &url).map_err(|e| format!("{e:#}"));
                if tx.send(PrStatusEvent { url, result }).is_err() {
                    return; // the app is exiting
                }
            }
        });
    }

    pub fn try_recv(&mut self) -> Option<PrStatusEvent> {
        let event = self.rx.try_recv().ok()?;
        self.in_flight.remove(&event.url);
        Some(event)
    }
}

// ---------------------------------------------------------------------------
// The tracker: store + poller + plugin PRs
// ---------------------------------------------------------------------------

/// Where a listed PR comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrSource {
    /// Recorded by this wrk's own hook.
    Local,
    /// Listed by this plugin (`list_prs`).
    Plugin(String),
}

/// One PR as the sidebar and the list show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRow {
    /// The project key (`Project.name`; `<plugin>/<id>` for a plugin's).
    pub project: String,
    /// The session that opened it: the agent session id, or the plugin's.
    pub session: Option<String>,
    /// The tab's name when it was recorded (local PRs only).
    pub tab_name: Option<String>,
    pub source: PrSource,
    /// The session is still around (a tab or a recorded session).
    pub session_live: bool,
    pub pr: PullRequest,
}

/// Every PR wrk knows: its own, polled, and each plugin's latest answer.
pub struct PrTracker {
    pub enabled: bool,
    pub poll_every: Duration,
    pub keep: Duration,
    pub store: PrStore,
    pub poller: PrPoller,
    /// Each `prs` plugin's last good `list_prs` answer.
    pub plugin: BTreeMap<String, Vec<SessionPr>>,
    /// The last poll failure, until a poll succeeds (the list shows it).
    pub error: Option<String>,
    last_poll: Option<Instant>,
}

impl PrTracker {
    /// From settings, with the store loaded from disk (empty under test, and
    /// no `gh` either, so tests never touch the network).
    pub fn new(config: &PrsConfig) -> (Self, Option<String>) {
        let (store, warning) = match PrStore::load() {
            Ok(store) => (store, None),
            Err(e) => (PrStore::default(), Some(format!("pull requests: {e:#}"))),
        };
        let gh = if cfg!(test) {
            Vec::new()
        } else {
            vec!["gh".to_string()]
        };
        let tracker = Self {
            enabled: config.enabled(),
            poll_every: config.poll(),
            keep: config.keep(),
            store,
            poller: PrPoller::new(gh),
            plugin: BTreeMap::new(),
            error: None,
            last_poll: None,
        };
        (tracker, warning)
    }

    /// Record a PR a session opened, and poll it at once. Returns whether it
    /// was new.
    pub fn report(&mut self, record: PrRecord) -> bool {
        let url = record.pr.url.clone();
        if !self.store.record(record) {
            return false;
        }
        self.save();
        self.poller.poll(vec![url]);
        true
    }

    /// Poll every open PR on the next [`tick`](Self::tick).
    pub fn refresh(&mut self) {
        self.last_poll = None;
    }

    /// Drain finished polls, start one when it's due, and prune. Returns
    /// whether what's shown changed, and a newly failing poll's error.
    pub fn tick(&mut self, now: Instant) -> (bool, Option<String>) {
        let mut changed = false;
        let mut new_error = None;
        let secs = now_secs();
        while let Some(event) = self.poller.try_recv() {
            match event.result {
                Ok(status) => {
                    changed |= self.store.apply_status(&event.url, &status, secs);
                    self.error = None;
                }
                Err(error) => {
                    if self.error.as_ref() != Some(&error) {
                        new_error = Some(error.clone());
                        self.error = Some(error);
                        changed = true;
                    }
                }
            }
        }
        if self
            .last_poll
            .is_none_or(|at| now.duration_since(at) >= self.poll_every)
        {
            self.last_poll = Some(now);
            changed |= self.store.prune(self.keep, secs);
            self.poller.poll(self.store.open_urls());
        }
        if changed {
            self.save();
        }
        (changed, new_error)
    }

    fn save(&mut self) {
        if let Err(e) = self.store.save() {
            self.error = Some(format!("{e:#}"));
        }
    }

    /// Fold in a plugin's `list_prs` answer: `Ok(None)` (it doesn't report
    /// PRs) forgets it; a failure keeps the last good answer.
    pub fn set_plugin(&mut self, plugin: &str, result: Result<Option<Vec<SessionPr>>, String>) {
        match result {
            Ok(Some(prs)) => {
                self.plugin.insert(plugin.to_string(), prs);
            }
            Ok(None) => {
                self.plugin.remove(plugin);
            }
            Err(_) => {}
        }
    }

    /// Every PR, newest first, local and plugin ones merged (a URL both know
    /// is the plugin's: its state is the source of truth). `live` says
    /// whether a local PR's session is still around.
    pub fn rows(&self, live: impl Fn(&PrRecord) -> bool) -> Vec<PrRow> {
        let mut rows: Vec<PrRow> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (plugin, prs) in &self.plugin {
            for sp in prs {
                if !seen.insert(sp.pr.url.as_str()) {
                    continue;
                }
                rows.push(PrRow {
                    project: crate::remote::key(plugin, &sp.project),
                    session: Some(sp.session.clone()).filter(|s| !s.is_empty()),
                    tab_name: None,
                    source: PrSource::Plugin(plugin.clone()),
                    session_live: sp.session_live,
                    pr: sp.pr.clone(),
                });
            }
        }
        for record in &self.store.prs {
            if !seen.insert(record.pr.url.as_str()) {
                continue;
            }
            rows.push(PrRow {
                project: record.project.clone(),
                session: record.session_id.clone(),
                tab_name: Some(record.tab_name.clone()).filter(|n| !n.is_empty()),
                source: PrSource::Local,
                session_live: live(record),
                pr: record.pr.clone(),
            });
        }
        rows.sort_by(|a, b| {
            b.pr.opened_at
                .cmp(&a.pr.opened_at)
                .then_with(|| a.pr.url.cmp(&b.pr.url))
        });
        rows
    }
}

// ---------------------------------------------------------------------------
// Sidebar markers
// ---------------------------------------------------------------------------

/// How much a PR wants attention, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PrUrgency {
    /// Merged or closed.
    Done,
    /// Open, nothing failing or pending.
    Open,
    /// Checks still running.
    Pending,
    /// Failing checks, or changes requested.
    Failing,
}

pub fn urgency(pr: &PullRequest) -> PrUrgency {
    if pr.state.is_finished() {
        PrUrgency::Done
    } else if pr.checks == Some(Checks::Failing) || pr.review == Some(Review::ChangesRequested) {
        PrUrgency::Failing
    } else if pr.checks == Some(Checks::Pending) {
        PrUrgency::Pending
    } else {
        PrUrgency::Open
    }
}

/// A session row's PR marker: how many it opened, and the most urgent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrMarker {
    pub count: usize,
    pub urgency: PrUrgency,
}

/// Each (project key, session) that opened PRs, and its marker.
pub fn markers(rows: &[PrRow]) -> HashMap<(String, String), PrMarker> {
    let mut out: HashMap<(String, String), PrMarker> = HashMap::new();
    for row in rows {
        let Some(session) = &row.session else {
            continue;
        };
        let u = urgency(&row.pr);
        out.entry((row.project.clone(), session.clone()))
            .and_modify(|m| {
                m.count += 1;
                m.urgency = m.urgency.max(u);
            })
            .or_insert(PrMarker {
                count: 1,
                urgency: u,
            });
    }
    out
}

/// Whether the list shows `pr` by default: anything open, and finished ones
/// for [`SHOW_FINISHED_FOR`] after their last poll.
pub fn shown_by_default(pr: &PullRequest, now: u64) -> bool {
    !pr.state.is_finished()
        || pr
            .checked_at
            .is_none_or(|at| now.saturating_sub(at) <= SHOW_FINISHED_FOR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(command: &str, stdout: &str) -> Value {
        json!({
            "session_id": "s-1",
            "hook_event_name": "PostToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": command },
            "tool_response": { "stdout": stdout, "stderr": "", "interrupted": false },
        })
    }

    #[test]
    fn detects_only_a_created_pr() {
        let url = "https://github.com/kinyoklion/wrk/pull/126";
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            (
                "--fill",
                "gh pr create --fill",
                "\nCreating pull request for feat/x into main in kinyoklion/wrk\n\nhttps://github.com/kinyoklion/wrk/pull/126\n",
                Some(url),
            ),
            (
                "heredoc body",
                "gh pr create --base main --title \"feat: x\" --body \"$(cat <<'EOF'\n## Summary\nSee https://github.com/o/r/pull/1\nEOF\n)\"",
                "https://github.com/kinyoklion/wrk/pull/126\n",
                Some(url),
            ),
            (
                "chained after git push",
                "git push -u origin feat/x && gh  pr\tcreate --fill",
                "remote: Create a pull request for 'feat/x' on GitHub by visiting:\nremote:      https://github.com/kinyoklion/wrk/pull/new/feat/x\nhttps://github.com/kinyoklion/wrk/pull/126",
                Some(url),
            ),
            ("failed create, no URL", "gh pr create --fill", "", None),
            (
                "an existing PR's URL in an error is still output, but there is no PR URL on stdout",
                "gh pr create --fill",
                "a pull request for branch \"x\" into branch \"main\" already exists:\n",
                None,
            ),
            (
                "gh pr view must not record",
                "gh pr view 126",
                "title:\tfeat: x\nurl:\thttps://github.com/kinyoklion/wrk/pull/126\n",
                None,
            ),
            (
                "gh pr list must not record",
                "gh pr list",
                "126\tfeat: x\thttps://github.com/kinyoklion/wrk/pull/126",
                None,
            ),
            (
                "trailing punctuation",
                "gh pr create -f",
                "Opened https://github.com/kinyoklion/wrk/pull/126.",
                Some(url),
            ),
        ];
        for (name, command, stdout, want) in cases {
            assert_eq!(
                detect(&event(command, stdout)).as_deref(),
                *want,
                "case: {name}"
            );
        }
    }

    #[test]
    fn detection_tolerates_odd_events() {
        assert_eq!(detect(&json!({})), None);
        assert_eq!(
            detect(&json!({"tool_input":{"command":"gh pr create"}})),
            None
        );
        // A plain-string tool response still counts.
        assert_eq!(
            detect(&json!({
                "tool_input": {"command": "gh pr create --fill"},
                "tool_response": "https://github.com/o/r/pull/9\n",
            }))
            .as_deref(),
            Some("https://github.com/o/r/pull/9")
        );
        assert_eq!(
            last_pr_url("https://github.com/o/r/pull/1 and https://github.com/o/r/pull/2"),
            Some("https://github.com/o/r/pull/2".into())
        );
    }

    fn record(url: &str, opened_at: u64) -> PrRecord {
        PrRecord {
            project: "wrk".into(),
            session_id: Some("s-1".into()),
            tab_name: "main".into(),
            pr: PullRequest::from_url(url, opened_at).unwrap(),
        }
    }

    #[test]
    fn the_store_round_trips_and_dedups_by_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/wrk/prs.json");
        assert_eq!(PrStore::load_from(&path).unwrap(), PrStore::default());
        let mut store = PrStore::default();
        assert!(store.record(record("https://github.com/o/r/pull/1", 10)));
        assert!(
            !store.record(record("https://github.com/o/r/pull/1", 20)),
            "dup"
        );
        assert!(store.record(record("https://github.com/o/r/pull/2", 30)));
        store.save_to(&path).unwrap();
        let back = PrStore::load_from(&path).unwrap();
        assert_eq!(back, store);
        assert_eq!(back.prs[0].pr.opened_at, 10, "the first report wins");
        // No temporary file is left beside it.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["prs.json"]);
        // An unknown field from a newer wrk doesn't break it.
        std::fs::write(
            &path,
            r#"{"prs":[{"project":"p","pr":{"url":"u","x":1}}],"y":2}"#,
        )
        .unwrap();
        assert_eq!(PrStore::load_from(&path).unwrap().prs[0].project, "p");
    }

    #[test]
    fn status_polls_fold_in_and_finished_prs_are_pruned_after_keep() {
        let mut store = PrStore::default();
        store.record(record("https://github.com/o/r/pull/1", 10));
        store.record(record("https://github.com/o/r/pull/2", 10));
        let merged = PrStatus {
            title: Some("one".into()),
            state: PrState::Merged,
            ..Default::default()
        };
        assert!(store.apply_status("https://github.com/o/r/pull/1", &merged, 100));
        assert!(!store.apply_status("https://github.com/o/r/pull/nope", &merged, 100));
        assert_eq!(store.prs[0].pr.title.as_deref(), Some("one"));
        assert_eq!(store.prs[0].pr.checked_at, Some(100));
        assert_eq!(store.open_urls(), ["https://github.com/o/r/pull/2"]);

        let keep = Duration::from_secs(50);
        assert!(!store.prune(keep, 150), "finished just 50s ago");
        assert!(store.prune(keep, 151));
        assert_eq!(store.prs.len(), 1, "open ones are never pruned");
        assert!(!store.prune(Duration::ZERO, 10_000));
    }

    #[test]
    fn gh_output_is_read_into_a_status() {
        let status = parse_gh_view(
            r#"{"title":"feat: x","state":"OPEN","isDraft":false,"mergedAt":null,
                "reviewDecision":"CHANGES_REQUESTED","statusCheckRollup":[
                {"__typename":"CheckRun","status":"COMPLETED","conclusion":"SUCCESS"},
                {"__typename":"CheckRun","status":"IN_PROGRESS","conclusion":""},
                {"__typename":"StatusContext","state":"SUCCESS"}]}"#,
        )
        .unwrap();
        assert_eq!(
            status,
            PrStatus {
                title: Some("feat: x".into()),
                state: PrState::Open,
                checks: Some(Checks::Pending),
                review: Some(Review::ChangesRequested),
            }
        );
        let draft = parse_gh_view(
            r#"{"title":"t","state":"OPEN","isDraft":true,"reviewDecision":"",
                "statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"},
                {"status":"IN_PROGRESS"}]}"#,
        )
        .unwrap();
        assert_eq!(draft.state, PrState::Draft);
        assert_eq!(draft.checks, Some(Checks::Failing), "failing beats pending");
        assert_eq!(draft.review, None);
        let merged = parse_gh_view(r#"{"state":"MERGED","statusCheckRollup":[]}"#).unwrap();
        assert_eq!((merged.state, merged.checks), (PrState::Merged, None));
        let ok = parse_gh_view(r#"{"state":"CLOSED","statusCheckRollup":[{"state":"SUCCESS"}]}"#)
            .unwrap();
        assert_eq!(
            (ok.state, ok.checks),
            (PrState::Closed, Some(Checks::Passing))
        );
        assert!(parse_gh_view("gh: not found").is_err());
    }

    #[test]
    fn the_poller_runs_gh_off_thread_and_reports_failures() {
        let script = r#"case "$*" in
            *pull/1*) echo '{"title":"one","state":"OPEN","statusCheckRollup":[]}' ;;
            *) echo 'GraphQL: Could not resolve to a PullRequest' >&2; exit 1 ;;
        esac"#;
        let gh = vec!["sh".into(), "-c".into(), script.into(), "gh".into()];
        let mut poller = PrPoller::new(gh);
        poller.poll(vec![
            "https://github.com/o/r/pull/1".into(),
            "https://github.com/o/r/pull/2".into(),
        ]);
        poller.poll(vec!["https://github.com/o/r/pull/1".into()]); // in flight
        let mut events = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while events.len() < 2 && Instant::now() < deadline {
            match poller.try_recv() {
                Some(e) => events.push(e),
                None => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[0].result.as_ref().unwrap().title.as_deref(),
            Some("one")
        );
        let error = events[1].result.as_ref().unwrap_err();
        assert!(error.contains("Could not resolve"), "{error}");
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            poller.try_recv().is_none(),
            "the in-flight one wasn't polled twice"
        );
        assert!(poller.in_flight.is_empty());
    }

    fn session_pr(project: &str, session: &str, url: &str, opened_at: u64) -> SessionPr {
        SessionPr {
            project: project.into(),
            session: session.into(),
            session_live: true,
            pr: PullRequest::from_url(url, opened_at).unwrap(),
        }
    }

    #[test]
    fn plugin_prs_merge_with_local_ones_newest_first() {
        let (mut tracker, _) = PrTracker::new(&PrsConfig::default());
        tracker
            .store
            .record(record("https://github.com/o/r/pull/1", 10));
        tracker
            .store
            .record(record("https://github.com/o/r/pull/3", 30));
        tracker.set_plugin(
            "boxes",
            Ok(Some(vec![
                session_pr("vm-1", "s9", "https://github.com/o/r/pull/2", 20),
                // The same PR as a local one: the plugin's wins.
                session_pr("vm-1", "s9", "https://github.com/o/r/pull/3", 30),
            ])),
        );
        let rows = tracker.rows(|_| false);
        let summary: Vec<(u64, &str, &PrSource)> = rows
            .iter()
            .map(|r| (r.pr.number, r.project.as_str(), &r.source))
            .collect();
        let boxes = PrSource::Plugin("boxes".into());
        assert_eq!(
            summary,
            [
                (3, "boxes/vm-1", &boxes),
                (2, "boxes/vm-1", &boxes),
                (1, "wrk", &PrSource::Local)
            ]
        );
        // A failed answer keeps the last; "no PRs" forgets them.
        tracker.set_plugin("boxes", Err("down".into()));
        assert_eq!(tracker.rows(|_| true).len(), 3);
        tracker.set_plugin("boxes", Ok(None));
        assert_eq!(tracker.rows(|_| true).len(), 2);
    }

    #[test]
    fn markers_count_a_sessions_prs_and_take_the_most_urgent() {
        let row = |session: &str, n: u64, state: PrState, checks: Option<Checks>| PrRow {
            project: "wrk".into(),
            session: Some(session.into()),
            tab_name: None,
            source: PrSource::Local,
            session_live: true,
            pr: PullRequest {
                state,
                checks,
                ..PullRequest::from_url(&format!("https://github.com/o/r/pull/{n}"), 0).unwrap()
            },
        };
        let rows = vec![
            row("a", 1, PrState::Merged, None),
            row("a", 2, PrState::Open, Some(Checks::Pending)),
            row("b", 3, PrState::Closed, None),
            row("c", 4, PrState::Open, Some(Checks::Failing)),
            row("c", 5, PrState::Open, Some(Checks::Passing)),
        ];
        let m = markers(&rows);
        let get = |s: &str| m[&("wrk".to_string(), s.to_string())];
        assert_eq!(
            get("a"),
            PrMarker {
                count: 2,
                urgency: PrUrgency::Pending
            }
        );
        assert_eq!(get("b").urgency, PrUrgency::Done);
        assert_eq!(get("c").urgency, PrUrgency::Failing);
        let changes = PullRequest {
            review: Some(Review::ChangesRequested),
            ..Default::default()
        };
        assert_eq!(urgency(&changes), PrUrgency::Failing);
    }

    #[test]
    fn finished_prs_leave_the_default_list_after_a_week() {
        let mut pr = PullRequest::from_url("https://github.com/o/r/pull/1", 0).unwrap();
        assert!(shown_by_default(&pr, 1 << 40));
        pr.state = PrState::Merged;
        pr.checked_at = Some(100);
        assert!(shown_by_default(&pr, 100 + SHOW_FINISHED_FOR));
        assert!(!shown_by_default(&pr, 101 + SHOW_FINISHED_FOR));
    }
}
