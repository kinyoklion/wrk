# Tracking the pull requests sessions open

Status: design, for review. Spans two repos: **wrk** (standalone feature and
the shared wire types) and **hangar** (the same data for VM and host sessions,
in its web UI and through wrk).

## Goal

Every pull request a Claude session opens is recorded against that session,
kept after the session ends, and shown with its live state (open / merged /
closed, checks, reviews):

- **wrk alone:** a marker on sidebar session rows that opened PRs, and a list
  of every PR across projects (`Alt+g`).
- **hangar's web UI:** the same, per session card and as a list across VMs.
- **wrk + hangar:** hangar's sessions show up in wrk's marker and list exactly
  like local ones, with the data coming from the hangar daemon.

Out of scope for now: PRs opened outside `gh pr create` (the browser, the
GitHub MCP server), non-Claude harnesses (Kimi doesn't run hooks), and acting
on PRs (merging, commenting) from wrk or the web UI.

## Detection: a `PostToolUse` hook on Bash

Both projects already install Claude hooks. Each adds one more:
`PostToolUse`, matcher `Bash`. Claude passes the hook a JSON event on stdin
that includes `session_id`, `tool_input.command` and `tool_response.stdout`.

The hook records a PR when **both** of these are true:

1. the command contains `gh pr create`, and
2. stdout contains a PR URL, `https://github.com/<owner>/<repo>/pull/<n>`.
   `gh` prints exactly one on success; take the last match. Only github.com
   is matched (GitHub Enterprise hosts are out of scope for now).

Anything else exits 0 without doing anything. The hook must never fail or
print anything, because Claude shows hook output. Matching on the command
keeps us from picking up PR URLs that just show up in output (`gh pr view`,
`gh pr list`, a `git log`).

The parsing is the same in both projects and small enough to write twice: a
Rust function in wrk and a few lines of Python in `wrk-guest`. Both get the
same table of test cases: `gh pr create` with `--fill`, with a heredoc body,
chained after `git push &&`, a failed create with no URL, and `gh pr view`
(which must not be recorded).

## Shared wire types (wrk, `crates/plugin/src/proto.rs`)

```rust
/// A pull request a session opened.
pub struct PullRequest {
    pub url: String,            // canonical identity
    pub repo: String,           // "owner/name"
    pub number: u64,
    pub title: Option<String>,  // from the first status poll
    pub opened_at: u64,         // unix seconds, when the hook saw it
    pub state: PrState,         // Open | Draft | Merged | Closed | Unknown (default)
    pub checks: Option<Checks>, // Pending | Passing | Failing; None = none/unknown
    pub review: Option<Review>, // Approved | ChangesRequested | ReviewRequired
    pub checked_at: Option<u64>,// last successful status poll
}

/// One PR with the session that opened it, as a plugin lists them.
pub struct SessionPr {
    pub project: String,        // the RemoteProject id
    pub session: String,        // the PluginSession id
    pub session_live: bool,     // false once the session was closed
    #[serde(flatten)] pub pr: PullRequest,
}
```

All fields get `#[serde(default)]` and unknown enum values fall back to
`Unknown`, so older or newer peers still parse each other.

A new capability, `Capabilities.prs`, and a new request,
`Request::ListPrs` → `PrsResponse { prs: Vec<SessionPr> }`. It's a separate
request, not a field on `PluginSession`, because a listing only carries live
sessions and this list has to keep PRs from sessions that have since closed.
Document both in `crates/plugin/README.md`, whose tables and doctests are
kept in step with `proto`.

## wrk standalone

- **Hook:** `install-hooks` adds `PostToolUse`/`Bash` → `wrk hook pr`, behind
  the same `WRK_SOCK` guard and marker as the existing hooks (so
  re-installing upgrades it). `cmd_hook` already reads the stdin event. For
  `pr` it runs the detector and, on a match, sends a new
  `ipc::Request::Pr(PrReport { tab, session_id, url })`. It's sent only when
  `WRK_SOCK` is set, and best-effort like the rest of `wrk hook`.
- **Store:** `$XDG_STATE_HOME/wrk/prs.json` (default
  `~/.local/state/wrk/prs.json`), not `projects.toml`, which is
  hand-edited config and shouldn't churn with status polls. It holds a list
  of `{project, session_id, tab_name, pr: PullRequest}`, keyed by `url`.
  Reporting the same URL twice is a no-op. It's written atomically (tmp +
  rename) whenever it changes.
  `App::handle_pr_report` resolves `tab` → project and session the same way
  `handle_status_update` does.
- **Status poll:** a worker thread, never the UI thread, runs
  `gh pr view <url> --json title,state,isDraft,mergedAt,statusCheckRollup,reviewDecision`
  for each PR that isn't Merged/Closed. It runs every `PR_POLL_EVERY`
  (5 min), once right away when a PR is first reported, and on `r` in the
  list. It sends a `PrStatus` event back, which the event loop folds into
  the store. If `gh` is missing or fails, the PR stays as recorded (title
  and state unknown) and the list shows the error once. Merged and closed PRs
  are never polled again.
- **Plugins:** `poll_remote` also sends `Job::ListPrs` to plugins advertising
  `prs`, on the same cadence as listings. The results are held per plugin,
  in memory only, and wrk doesn't poll those PRs' status itself, because the
  plugin's state is the source of truth. Local and plugin PRs are merged
  into one view model: `PrRow { project_key, session (status id or plugin
  session id), source: Local | Plugin(name), pr }`.
- **Sidebar marker:** a session row with PRs gets a compact suffix: `⇡` plus
  the count when there's more than one. It's colored by the most urgent
  state among them: red for failing checks or changes requested, yellow for
  pending, green for open and passing, dim/magenta when all are merged or
  closed. Persisted (dimmed) sessions show it too.
- **List (`Alt+g`, `GlobalAction::PullRequests`):** a modal over every PR,
  newest first, with columns for state, checks, review, `repo#n`, title, and
  project / session. Keys: `Enter` (or `o`) opens the URL (the same way
  `Alt+u` does), `s` focuses the session (`focus_target`; for a closed
  session, opens its project), `y` copies it (OSC 52), `r` refreshes, `m` hides or shows
  merged and closed PRs (hidden by default after 7 days), `/` filters.
- **Configuration:** `[prs] enabled` (default true), `poll` (default 5m) and
  `keep` (default 90d; see Retention).
- **Docs:** README (feature, keys, `prs.json`) and CLAUDE.md (a "Pull
  requests" architecture paragraph).

## hangar

hangar must first move its `wrk-plugin` rev to the wrk commit that adds the
types, and update `outputHashes` in `nix/wrk-vm.nix`.

- **Hook (guest):** `HOOKS_PY` adds `("PostToolUse", "Bash", "pr")`. `cmd_hook
  pr` runs the detector (Python, in `wrk-guest`) and appends
  `{"session":…,"kind":"pr","url":…}` to the events file. This covers VMs and
  host sessions, because host mode uses the same script.
- **Daemon:** the watcher's `kind == "pr"` → `Daemon::record_pr(vm, session,
  url)`. PRs live in `<data>/prs.json`, which is daemon-wide rather than per
  session record, so they survive closing the session and deleting the VM.
  Each entry is `{vm, session, pr: PullRequest}`, keyed by `url`.
- **Status poll:** a step in `Daemon::schedule`, like `watch_prs`. It
  re-polls each open PR every 5 min using the host's GitHub token. Extend
  `github::pr_status` (or add a lighter `pr_summary`) to also return the
  title, draft, review decision and check rollup. Without a token, PRs stay
  as recorded. A parked trigger job's PR is the same PR, so this can later
  feed `watch_prs`, but the two stay separate for now.
- **API:** `Request::Prs` → `Vec<api::SessionPrInfo>`. It goes on
  `web::allowed`, and an `Event::Prs` fires when one is added or changes, so
  the web UI updates without waiting for its poll.
- **Plugin:** advertise `prs`, and answer `ListPrs` from `Request::Prs`,
  mapping `vm` → the `RemoteProject` id and `session` → its id.
  `session_live` is true when the session still exists.
- **Web UI:** each session card shows PR chips (`repo#n` with a state color,
  linking to GitHub). A "Pull requests" view lists all PRs across VMs, with
  the same columns and a hide-merged toggle. Each row links to the session's
  terminal while it's live.
- **Docs:** README and CLAUDE.md.

## Delivery

1. **wrk PR:** proto types and capability (with README and doctests), hook,
   ipc, store, poller, plugin `ListPrs` client, sidebar marker, `Alt+g` list,
   and docs and tests. Tests: the detector table, store round-trip and dedup,
   `handle_pr_report` resolving a tab, merging plugin PRs, and a fake plugin
   answering `ListPrs`.
2. **hangar PR:** this depends on (1) being merged, because the rev pin needs
   a commit on wrk's main. To overlap the work, it can be developed against
   (1)'s branch commit and re-pinned to the merge commit before merging. It
   covers the guest hook (extend the guest-script test), the daemon store and
   poll, API, plugin, web UI and docs.

Each is built by a sub-agent working on a branch off its repo's
`origin/main`, which then opens a PR for review.

## Retention

Merged and closed PRs are pruned from the stores once they've been finished
(merged or closed, by `checked_at`) for longer than a configurable period,
default 90 days: wrk `[prs] keep = "90d"`, hangar `[prs] keep_days = 90` in
`config.toml`. Open PRs are never pruned. Pruning runs with the status poll.
The list's hide-merged toggle is separate (it hides them after 7 days).
