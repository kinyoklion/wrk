# Writing a wrk session plugin

This guide is for anyone — human or coding agent — building a **session plugin**
for wrk: an external program that provides a wrk project's terminal sessions in
place of wrk's built-in local agent processes. The motivating case is mapping a
project onto a remote "box" (an EC2 instance your own service provisions) and
its tabs onto sessions on that box, without wrk ever knowing how boxes work.

It covers the contract, how wrk drives a plugin, a complete skeleton, status
reporting, and how to test a plugin *the way wrk will actually run it*. The Rust
examples here are compiled as doctests of this crate, so they track the real
types.

- Wire types: [`src/proto.rs`](src/proto.rs). wrk's client and launcher:
  [`src/client.rs`](src/client.rs).
- Reference plugin: [`crates/claude-plugin`](../claude-plugin) — wrk's own Claude
  support re-implemented as a plugin, with an end-to-end test
  ([`tests/e2e.rs`](../claude-plugin/tests/e2e.rs)) worth copying.
- User-facing docs: the "Session plugins" section of the root
  [`README.md`](../../README.md).

## The model in one paragraph

wrk is the **client**; your plugin is a **daemon** listening on a Unix domain
socket. For each pane wrk needs, it asks the plugin *what command to run*
(`attach`), and the plugin answers with an argv such as
`["ssh", "-t", "box-17", "tmux", "new-session", "-A", "-s", "main"]`. wrk spawns
that command locally in an ordinary terminal pane, so **the command is the
transport**. wrk's grid, scrollback, resize, mouse, and copy all just work, and
your plugin never handles terminal bytes. The plugin is a control plane only:
it decides which box and which session, and it can optionally list sessions,
provide the shell pane, report agent status, and hear about closed tabs.

## Setup: how a plugin is registered

In `~/.config/wrk/settings.toml`:

```toml
[plugin.boxes]
# How wrk starts the daemon when nothing is listening. Optional: omit it if you
# start the daemon yourself. Use absolute paths (see "Pitfalls").
command = ["/home/me/.local/bin/boxes-wrk-plugin", "--region", "us-west-2"]
# The control socket. Optional; the default is
# $XDG_RUNTIME_DIR/wrk/plugin/<name>.sock.
# socket = "/run/user/1000/boxes/control.sock"
startup_timeout = 10   # seconds a launched daemon has to start listening (default 10)
request_timeout = 30   # seconds wrk waits for any one reply (default 30)
```

A project opts in with `plugin = "<name>"`. The **add-project** dialog offers it
as a `provider` (cycled with ←/→ once any plugin is configured), or you can set
it by hand in `~/.config/wrk/projects.toml`. Per-project settings for the plugin go
in `[project.plugin_config]`, an opaque string→string table that wrk passes
through verbatim:

```toml
[[project]]
name = "svc"
path = "/home/me/svc"        # still a local directory: the cwd for the spawned commands
plugin = "boxes"

[project.plugin_config]
box = "i-0abc123"
```

`plugin_config` is hand-edited for now. The add-project dialog doesn't fill it,
so a plugin should give a clear error when a key it needs is missing.

## Transport and framing

- **One request per connection.** wrk connects, writes one request as a single
  line of JSON terminated by `\n`, reads one reply line, and closes. Never
  pretty-print a reply, because a newline inside it breaks the framing.
- **Liveness probes.** Before doing work, wrk checks the socket by connecting
  and hanging up immediately. Your server sees a connection that sends nothing
  (EOF). Ignore it quietly, without an error, a log line, or a crash.
- **Concurrency.** wrk sends requests concurrently: opening a project sends one
  `attach` per tab plus one for the shell, all at once. Several wrk instances can
  also share one daemon, because the socket path is per plugin, not per wrk.
  Handle each connection independently (a thread or task per connection), and
  never let a slow request block the accept loop.
- **Timeouts.** Every reply must arrive within `request_timeout`, otherwise the
  tab shows `no response after 30s waiting for a reply`.

## Replies: the `ok` envelope

A successful reply is the method's response object with `"ok": true` added. A
failure is `{"ok": false, "error": "<message>"}`, and wrk shows the message
**verbatim in the tab**, so write it for the user (say what's wrong and what to
change). In Rust, use `proto::ok_reply(&body)` and `proto::error_reply(msg)`.
A failed `list_projects` may also offer `actions` to fix it (see
[Actions on a failed listing](#action_form-and-action--your-own-menu-items-actions-capability)).

Both sides ignore unknown fields, and every optional field has a default. An
older plugin keeps working with a newer wrk, and you may add fields of your own
to replies.

## Methods

Only `attach` is required. The others are optional and controlled by the
capabilities you advertise in `hello`.

### `hello` — handshake and capabilities

```json
{"method":"hello"}
```
```json
{"ok":true,"name":"boxes","version":"0.3.0","capabilities":{"list":true,"shell":true,"status":true,"close":true}}
```

| capability | when `true`, wrk… | when `false` (default) |
|---|---|---|
| `list` | sends `list_sessions` for the new-tab picker | the picker offers only "New session" |
| `shell` | asks you for the shell pane (`attach` with `kind: "shell"`) | runs a local `$SHELL` in the project directory |
| `status` | adds `wrk_sock` / `wrk_tab` to agent `attach`es, so you can push status | status comes from the agent's own hooks or an idle-time heuristic |
| `close` | sends `close` when a tab hosting one of your sessions is closed | sends nothing |
| `projects` | sends `list_projects` and shows your projects as a sidebar group of their own | only projects in `projects.toml` name your plugin |
| `create` | offers a creation form in your group (`create_form`, then `create`) | your group offers no way to create |
| `remove` | lets `d` remove one of your listed projects or sessions, with a form you describe (`remove_form`, then `remove`) | `d` on them says to remove them in your plugin |
| `close_listed` | closing one of your listed tabs (`Alt+w`) sends `close` and drops the tab: you end the session | closing a listed tab only detaches its pane, and the tab stays |
| `close_form` | with `close_listed`: closing one of your listed tabs first asks you for a confirmation (`close_form`), and sends `close` with `values` only if the user confirms | `close` goes straight out, with no `values` |
| `fetch` | adds `wrk_sock` / `wrk_tab` to agent `attach`es (as `status` does) and `wrk_sock` to shell ones, takes the file offers you push there, sends `fetch` for each file the user accepts, and `offer_ended` when each offer is done | your sessions can't send files to wrk |
| `put` | lets the user send local files into one of your panes' sessions (by dropping them on the pane, or `Alt+p`), with a `put` per file | files dropped on your panes are pasted as text |
| `forward` | carries a sign-in link's loopback callback to the session it came from: when the user opens a link whose `redirect_uri` is `http://localhost:<port>/…` from one of your panes, wrk sends `forward` and listens on that port here | the browser's callback finds nothing listening on this machine |
| `prs` | sends `list_prs` alongside `list_projects`, and shows the pull requests your sessions opened in the sidebar and its pull request list (`Alt+g`) | only PRs opened by local sessions are shown |
| `actions` | offers the `actions` your listing attaches to your group, projects and sessions in their context menus, and runs them with `action_form` / `action` | any `actions` in your listing are ignored |

wrk asks **once per daemon**: it caches the answer until the socket stops
answering (a restarted daemon is asked again). **A `hello` reply wrk can't parse
silently counts as "no capabilities"**, so the picker, shell, and status quietly
fall back. Check your `hello` reply in a test (see Testing).

### `attach` — what to run for a pane

```json
{"method":"attach","project":{"name":"svc","path":"/home/me/svc","config":{"box":"i-0abc123"}},"session_id":"s-41","kind":"agent","fresh":false,"name":"main","wrk_sock":"/run/user/1000/wrk/sock/wrk-4242.sock","wrk_tab":"tab0"}
```
```json
{"ok":true,"command":["ssh","-t","box-17","tmux","new-session","-A","-s","s-41"],"session_id":"s-41"}
```

Request fields:

| field | meaning |
|---|---|
| `project` | `{name, path, config}`. `config` is the project's `plugin_config` (omitted when empty). |
| `kind` | `"agent"` for a tab in the main pane, `"shell"` for the shell pane (sent only with the `shell` capability). |
| `session_id` | The session this tab recorded last time, or absent. |
| `fresh` | `true` only when the user picked **New session** in the picker. |
| `name` | The tab's display name, as a hint for naming a new session. |
| `wrk_sock`, `wrk_tab` | For agent tabs, only with the `status` or `fetch` capability. A shell attach gets `wrk_sock` (but no `wrk_tab`) with `fetch`, so its shell can offer files too. See Status and Files. |

What `session_id` and `fresh` together ask for:

| `session_id` | `fresh` | means | sent when |
|---|---|---|---|
| `"s-41"` | `false` | re-attach session `s-41` | reopening a tab, wrk restarted, the user picked `s-41` in the picker |
| absent | `true` | create a new session | the picker's "New session" |
| absent | `false` | the project's default session; attach it or create it, your choice | the first open of a project with no tabs; a tab whose earlier attach returned no `session_id` |

Reply fields:

| field | meaning |
|---|---|
| `command` | The argv wrk spawns. It runs **locally**, under a pseudo-terminal. An empty `command` means "declined": for a shell, wrk falls back to a local shell; for an agent, the tab shows an error. |
| `env` | Extra environment variables, merged **over** wrk's own (see below). Optional. |
| `cwd` | **Local** working directory for the command. Optional; defaults to the project's `path`. |
| `session_id` | The session you attached or created. wrk saves it to `projects.toml` and sends it back on the next `attach` for this tab. That is how a reopened tab, or a restarted wrk, resumes the same session. |

Environment of the spawned command: wrk's own environment, plus

| variable | value |
|---|---|
| `TERM` | `xterm-256color` |
| `WRK_PROJECT` | the project name |
| `WRK_SOCK` | this wrk instance's IPC socket |
| `WRK_BIN` | the path of the running `wrk` binary |
| `WRK_TAB` | the tab's id (agent tabs only) |
| *your `env`* | overrides any of the above |

An agent running **on this machine** can therefore report status, open files
(`wrk view`), and run reviews exactly as in an internal project, without the
plugin doing anything. For a remote command, these variables stay on the local
side unless you forward them (for example `ssh -o SendEnv=…`, or
`env K=V cmd` in the remote command).

**The pane's process belongs to wrk.** It ends when the tab closes or wrk
exits. Anything that must outlive the pane, like the remote session itself, has
to live elsewhere: tmux or screen on the box, or your service. Attaching should
then reconnect to it.

### `list_sessions` — the new-tab picker (`list` capability)

```json
{"method":"list_sessions","project":{"name":"svc","path":"/home/me/svc","config":{"box":"i-0abc123"}}}
```
```json
{"ok":true,"sessions":[{"id":"s-41","name":"main","state":"running"},{"id":"s-40","state":"stopped"}]}
```

wrk opens the picker straight away with "loading sessions…" and fills it in when
your reply arrives, keeping your order (put the most relevant session first).
`name` is optional, and `state` (`running` / `stopped` / `unknown`) is
informational. Picking an entry sends `attach` with that `id` as `session_id`.
If the request fails, the picker shows your error and still offers "New
session".

### `close` — a tab was closed (`close` or `close_listed` capability)

```json
{"method":"close","project":{"name":"svc","path":"/home/me/svc"},"session_id":"s-41"}
```

Reply `{"ok":true}`; the body is ignored (except for a confirmed close, see
`close_form`). This is a best-effort notice: it is
sent only if your daemon is running (wrk never launches a plugin just to
deliver it), and failures are dropped. wrk also sends it when a tab is closed
while its `attach` is still in flight, for the session that `attach` returned,
so a session you created for a tab that no longer exists can be cleaned up.
Whether closing a tab should end the session is your decision. wrk's own
behaviour for local tabs is to stop the process but keep the session
resumable.

For a tab of a project you list yourself (`projects`, below), `close` is sent
only with `close_listed`, and there it does mean "end this session": wrk drops
the tab at once and expects later listings to leave the session out. A
listing that still has it within a minute (one already in flight as the tab
closed, say) doesn't bring the tab back; after that, a session you still list
is shown again. `close_listed` is enough on its own; it doesn't need `close`.

### `close_form` — confirming a close (`close_form` capability, with `close_listed`)

Ending a session can be something that can't be undone (a plugin whose tabs are
git worktrees deletes the worktree and its branch). With `close_form`, `Alt+w`
on one of your listed tabs asks you first:

```json
{"method":"close_form","project":{"name":"boxes/i-0abc","path":"/home/me"},"session_id":"p1/fix"}
```
```json
{"ok":true,"title":"Close fix","submit":"Close",
 "description":"Deletes the worktree, its uncommitted changes and the branch fix."}
```

The reply is a form, as `remove_form`'s; usually it has no fields, so Enter
confirms. On Enter wrk drops the tab, holds the session out of listings, and
sends `close` **with `values`** (the visible fields' values; `{}` for a
confirmation with none):

```json
{"method":"close","project":{"name":"boxes/i-0abc","path":"/home/me"},"session_id":"p1/fix","values":{}}
```

`values` is present only for a confirmed close, so do anything destructive only
when it is there: an older wrk, or a close without the capability, sends a plain
`close`. Unlike a plain `close`, a confirmed one is answered: an `{"ok":false,
"error":…}` reply is shown in the status bar and the session is listed (and its
tab shown) again. Esc leaves the tab as it was and sends nothing. If
`close_form` itself answers with an error (a session that can't be ended), wrk
shows it in the status bar and keeps the tab.

### `list_projects` — projects you list yourself (`projects` capability)

Some plugins know their own projects (remote boxes, say) rather than being
pointed at them from `projects.toml`. With `projects`, wrk shows them as a
sidebar group of their own beneath the local projects, headed with your
`group` (default: your `[plugin.<name>]` name), and keeps it current: it asks
at startup (launching your daemon, which is how it learns you list projects),
every 20 s, after a `create`, and when the person presses `r`.

```json
{"method":"list_projects"}
```
```json
{"ok":true,"group":"boxes","note":"today $8, Dec $140","projects":[{"id":"i-0abc","name":"dev-box","state":"stopped","note":"$923 (Dec $646)","config":{"box":"i-0abc"},"sessions":[{"id":"p1/main","name":"web-main","status":"busy","note":"$12"},{"id":"p1/fix","name":"web-fix"}]}]}
```

| field | meaning |
|---|---|
| `group` | Optional, the group's heading. Default: your `[plugin.<name>]` name. |
| `note` | Optional, a few words shown dimmed after the heading (`today $8, Dec $140`). wrk's own note for the group (`loading…`, `⚠ unavailable`, `none yet: +`) takes its place while there is one. |
| `projects` | The projects, each with the fields below. |

Each project:

| field | meaning |
|---|---|
| `id` | Stable across listings; wrk keys the project (and its live panes) by it. |
| `name` | Shown in the sidebar. |
| `state` | Optional, a word or two shown dimmed beside the name (`stopped`). Leave it out for the ordinary state. |
| `note` | Optional, a few words shown dimmed after the name and the `state` (`Dec $646`, `$923 (Dec $646)`). The name and the state keep priority, so a narrow sidebar cuts the note first. |
| `config` | Sent back as `project.config` on every request about this project, so you can tell what it is. |
| `sessions` | Its tabs, in order. `status` (`busy` / `waiting` / `idle`) is shown on tabs without a live pane. `note` (optional, a few words such as `$12`) is shown dimmed after the tab's name, live pane or not; the name keeps priority, so a narrow sidebar cuts the note first. |

A listed project is **never written to `projects.toml`**: wrk shows what the
latest listing says. Its tabs mirror `sessions`: a new session becomes a tab,
and a session that's no longer listed loses its tab (unless its pane is still
running). Only the tab on screen is attached, the first time it is shown, so a
project with many sessions costs one pane until the person looks at more. The
`attach` for a listed session sends its `id` as `session_id` and its project's
`path` is the home directory (panes run locally). Closing such a tab
(`Alt+w`) only detaches it, so wrk sends no `close`, unless you advertise
`close_listed`: then it ends the session (see `close`). A failed listing keeps
the last good one (notes included) and shows `⚠ unavailable` on the group, with your error in
the status bar.

**The shell follows the tab.** For a listed project, a shell `attach` carries
the `session_id` of the tab on screen, and wrk asks again when the person
shows a different one, so you can return that session's own shell.

**Notes are free-form and optional.** Send them on every listing: each one
replaces the last, and a group, project or session listed without a `note` shows none.
They're one line (whitespace runs collapse to a space), the `/` filter doesn't
match them, and no capability gates them — a wrk too old to know the field
ignores it.

### `create_form` and `create` — making projects (`create` capability)

`+` in your group (or `Enter` on its heading, or `Alt+n` in one of your
projects) asks you for a form, which wrk renders generically:

```json
{"method":"create_form","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}}}
```
```json
{"ok":true,"title":"New session","submit":"Create","fields":[
  {"id":"box","label":"Box","kind":"select","default":"i-0abc","options":[{"value":"i-0abc","label":"dev-box"},{"value":"new","label":"New box…"}]},
  {"id":"box_name","label":"Box name","required":true,"show_if":{"field":"box","equals":["new"]}},
  {"id":"name","label":"Name","required":true,"placeholder":"my-project","help":"letters, digits, - and _"}]}
```

`project` is the listed project the person was in, if any, so you can
preselect it. A field is a `text` line (the default `kind`, and what an
unknown kind falls back to) or a `select` cycled with ←/→. `show_if` shows a
field only while another holds one of the given values. wrk refuses to submit
while a visible `required` field is empty, then sends the visible fields:

```json
{"method":"create","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"values":{"box":"i-0abc","name":"web"}}
```
```json
{"ok":true,"project":"i-0abc","session":"p9/main","message":"creating web on dev-box"}
```

An error reply is shown in the form, which stays open to be fixed. On success
wrk shows `message`, lists your projects again, and opens `project` (on tab
`session`) once a listing includes it — within ten minutes, so a `create` may
return before what it makes exists (a box that is still launching, say). Keep
`create` within `request_timeout`, as any request.

A `create` can also come from a script or widget through `wrk api create`
(see wrk's `docs/widgets.md`), with values it filled in itself rather than
from your form. Check them as you would a form's, and say what's wrong in the
error: it is shown to whoever asked.

### `remove_form` and `remove` — removing projects (`remove` capability)

`d` on one of your listed projects, or on one of its tabs, asks you what
removing it means:

```json
{"method":"remove_form","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/fix"}
```
```json
{"ok":true,"title":"Terminate dev-box","submit":"Terminate",
 "description":"Terminates dev-box and archives its 2 projects (web, api). This can't be undone.",
 "fields":[{"id":"confirm","label":"Type dev-box to confirm","required":true}]}
```

`session_id` is there when a tab was selected, and absent for the project
itself. The reply is a form, as `create_form`'s, and its optional
`description` is shown above the fields: say what submitting will do. A form
with no fields is a plain confirmation (Enter submits it). Ask for something
typed, as above, when the removal can't be undone. wrk sends the visible
fields for the same project and session:

```json
{"method":"remove","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"values":{"confirm":"dev-box"}}
```
```json
{"ok":true,"message":"terminating dev-box"}
```

An error reply is shown in the form, which stays open (check the typed
confirmation here, and say what's wrong). On success wrk shows `message` and
lists your projects again. What you removed leaves the sidebar once a listing
no longer has it, and its tabs go with it.

### `action_form` and `action` — your own menu items (`actions` capability)

Right-clicking a row in wrk's sidebar (or pressing `m` on it), a tab, or a
pane opens a context menu: wrk's own items (open, new session, close, remove,
…) and then yours. List them in `list_projects`, on whatever they act on: the
group (`actions` beside `projects`), a project, or a session:

```json
{"ok":true,"group":"boxes","actions":[{"id":"new-box","label":"New box","form":true}],
 "projects":[{"id":"i-0abc","name":"dev-box","actions":[{"id":"restart","label":"Restart"}],
   "sessions":[{"id":"p1/main","actions":[{"id":"snapshot","label":"Snapshot","form":true}]}]}]}
```

| field | meaning |
|---|---|
| `id` | Sent back as `action`. |
| `label` | The menu item. wrk adds `…` when `form` is set. |
| `form` | Optional (default `false`): ask for a form first, to confirm or to collect values. |

Choosing an item without `form` sends `action` straight away; with `form`, wrk
first asks for the form (as `create_form`'s: fields, `description`, `submit`)
and sends `action` with the visible fields once the person submits it.
`project` is absent for a group action, and `session_id` is present only for a
session's:

```json
{"method":"action_form","action":"snapshot","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/main"}
{"method":"action","action":"snapshot","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/main","values":{"label":"before upgrade"}}
```
```json
{"ok":true,"message":"snapshotting p1/main"}
```

The reply is `create`'s: wrk shows `message` (else "done"), lists your
projects again, and opens `project` (on tab `session`) once a listing includes
it, so an action can make something as well as change it ("New session on
this box"). An error reply is shown in the form, or in the status bar for an
action without one. Send a thing's actions on every listing; an action listed
nowhere is never offered.

**Actions on a failed listing.** When `list_projects` fails for a reason the
person can fix from wrk (signed out, say), put `actions` beside `error` in the
error reply, the same shape as a listing's:

```json
{"ok":false,"error":"not signed in to termag at …: run `termag login`","actions":[{"id":"sign-in","label":"Sign in","form":true}]}
```

While the listing keeps failing, the group heading's menu offers these in
place of the group actions from the last good listing (a group that has never
listed has no others). They run like any group action: `action_form` first
when `form` is set, then `action` with no `project`. wrk lists your projects
again after the action, and that listing clears the error when the fix worked.
An error reply without `actions` keeps the last good listing's group actions;
the projects' and sessions' actions are never touched by a failure, like the
projects themselves. Only with the `actions` capability (otherwise the field is
ignored), and only on `list_projects`: other methods' error replies ignore it.
In Rust, write it with `proto::error_reply_with_actions(msg, &actions)`:

```rust
use wrk_plugin::proto::{PluginAction, error_reply_with_actions};

let reply = error_reply_with_actions(
    "not signed in: run `termag login`",
    &[PluginAction { id: "sign-in".into(), label: "Sign in".into(), form: true }],
);
assert!(reply.contains(r#""actions":[{"id":"sign-in""#));
```

### `fetch` and `put` — moving files (`fetch` and `put` capabilities)

Each names a **local** command that moves one file's bytes, so your own
transport (ssh, your service's client) carries them and wrk decides where they
go. The command runs with no terminal; it must exit 0 once the whole file is
through, and the last line of its stderr is shown if it fails. A transfer that
moves no bytes for 60 s is killed.

`fetch` gets one file of an offer you pushed (see Files), after the user
accepted it. Write the file's bytes to stdout:

```json
{"method":"fetch","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/fix","offer":"o-17","file":"img/chart.png"}
```
```json
{"ok":true,"command":["ssh","box-17","boxctl","offered","o-17","img/chart.png"]}
```

`session_id` is the session of the tab you named in the offer, or for an offer
from a shell the session that shell was attached for (absent when there is
none). wrk writes the output to `<transfer dir>/<project>/<file>`, replacing a
file there only once the command succeeded and exactly the offered `size`
arrived.

Once wrk is done with an offer, however it ended, it sends `offer_ended`, once
per offer (see Files for when). `project`, `session_id` and `offer` are as on
the offer's `fetch`es:

```json
{"method":"offer_ended","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/fix","offer":"o-17","outcome":"received","files":[{"name":"report.md","path":"/home/me/Downloads/wrk/boxes/i-0abc/report.md","opened":true},{"name":"img/chart.png","error":"only 12 KB of the 47 KB it offered arrived"}]}
```
```json
{"ok":true}
```

| field | meaning |
|---|---|
| `outcome` | `received`: the user accepted, and every file's `fetch` has finished, whether it worked or not. `declined`: the user said no. `expired`: nobody answered within the offer's `expires_in`. `refused`: wrk wouldn't ask (a bad name, a tab that isn't open, …). |
| `error` | why wrk refused it (`refused` only) |
| `files` | `received` only: each offered file in the offer's order, with the `path` it was saved to and whether it was `opened` as a document (omitted when not), or the `error` that stopped it |

wrk ignores the reply, and an error reply too, so a plugin that doesn't know
this request changes nothing. It isn't sent to a plugin that isn't running.

`put` stores a local file in a session. wrk writes the file's `size` bytes to
the command's stdin and closes it. Print where the file now is, as the session
sees it, on the last line of stdout:

```json
{"method":"put","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/fix","name":"screenshot.png","size":48213}
```
```json
{"ok":true,"command":["ssh","box-17","boxctl","receive","p1/fix","screenshot.png"]}
```

wrk types the printed paths into the pane the files were dropped on, quoted
where needed and followed by a space, as a terminal types dropped files (that
is how Claude Code recognizes an image to attach). `session_id` is the pane's
session: the agent tab's, or for the shell pane the session its shell was
attached for (absent for a project you don't list). Choose a place the agent
can read, and don't overwrite an earlier file of the same name.

Both replies may carry `env`, merged over wrk's environment. An empty `command`,
or an error reply, fails that one file with your message.

### `forward` — sign-in callbacks (`forward` capability)

A program signing in with OAuth from one of your sessions (Claude Code logging
in to an MCP server, `gh auth login --web`, …) prints or opens a link whose
`redirect_uri` is a loopback address such as
`http://localhost:54545/callback`, and waits on that port in the session for
the browser to come back with the code. The browser is on the user's machine,
so the callback finds nothing. With `forward`, when the user opens such a link
from one of your panes (a click, or the link picker), wrk asks you how to reach
that port in the pane's session:

```json
{"method":"forward","project":{"name":"boxes/i-0abc","path":"/home/me","config":{"box":"i-0abc"}},"session_id":"p1/fix","port":54545}
```
```json
{"ok":true,"command":["ssh","-W","127.0.0.1:54545","box-17"]}
```

Reply with a **local** command whose stdin goes to that port on the session's
loopback interface and whose stdout is what the port answers, exiting once the
port closes the connection: `ssh -W 127.0.0.1:<port> <host>` is exactly that.
wrk then listens on the same port on this machine, opens the link, and runs
your command once per connection the browser makes, piping the connection
through it. It stops listening once the callback's path has been answered, or
after 10 minutes. `session_id` is as on `put`; the reply may carry `env`. An
empty `command` or an error reply is shown to the user, and the link opens
anyway. If the port is already taken on this machine, wrk says so and opens
the link anyway.

A session can also ask wrk to open a link (and forward its callback the same
way) by pushing `{"cmd":"browse","tab":"<wrk_tab>","url":"https://…"}` to
`wrk_sock` (which `status` or `fetch` gives you), as status lines are pushed;
`wrk browse <url>` sends that line from
a local pane, so `BROWSER="$WRK_BIN browse"` makes programs that honor
`BROWSER` open their links through wrk. Only `http` and `https` links are
opened.

### `list_prs` — pull requests your sessions opened (`prs` capability)

wrk records the pull requests its own sessions open (a Claude hook watches
for `gh pr create`) and shows them on the session's sidebar row and in a list
(`Alt+g`). Sessions that run elsewhere can't reach that hook, so with `prs`
you report theirs. wrk asks whenever it lists your projects (startup, every
20 s, after a `create`, and on `r`), and keeps your latest answer in memory:

```json
{"method":"list_prs"}
```
```json
{"ok":true,"prs":[{"project":"i-0abc","session":"p1/fix","session_live":true,"url":"https://github.com/me/web/pull/42","repo":"me/web","number":42,"title":"Fix the login redirect","opened_at":1764633600,"state":"open","checks":"failing","review":"review_required","checked_at":1764634200}]}
```

| field | meaning |
|---|---|
| `project` | The listed project's `id` (from `list_projects`). |
| `session` | The session's `id` that opened the PR. |
| `session_live` | `false` once that session is gone. Keep listing its PRs: the list outlives the session. |
| `url` | `https://github.com/<owner>/<repo>/pull/<n>`, the PR's identity. |
| `repo`, `number` | `owner/name` and the PR number. |
| `title` | Optional, once you know it. |
| `opened_at` | Unix seconds, when the session opened it. |
| `state` | `open` / `draft` / `merged` / `closed` / `unknown` (not polled yet). |
| `checks` | Optional: `pending` / `passing` / `failing`. Leave it out for no checks. |
| `review` | Optional: `approved` / `changes_requested` / `review_required`. |
| `checked_at` | Optional, unix seconds of your last status poll. |

Your state is the source of truth: wrk doesn't poll your PRs' status itself,
so keep it current. Values wrk doesn't know read as `unknown`. A failed
`list_prs` keeps the last good answer.

## How wrk drives a plugin

| the user… | wrk sends |
|---|---|
| opens the project (selects it in the sidebar) | `attach` (`kind: "agent"`) for every tab without a running pane, and `attach` (`kind: "shell"`) if the shell pane isn't running and you advertise `shell` |
| opens an empty project for the first time | one agent `attach` with no `session_id` and `fresh: false` |
| presses `Alt+n` (new tab) | `list_sessions` (with `list`), then the `attach` for the choice |
| closes a tab (`Alt+w`) | `close` (with `close`) |
| closes one of your listed tabs (`Alt+w`) | `close_form` first (with `close_form`), then `close` (with `close_listed`, which ends the session; with `values` if confirmed); otherwise nothing, and the tab only detaches |
| lets a pane's process exit | nothing. The tab shows "not running", and the next project open re-attaches it. |
| restarts wrk | on project open, an `attach` per saved tab with its recorded `session_id`, a **new** `wrk_tab`, and a **new** `wrk_sock` |
| starts wrk, waits 20 s, presses `r` (with `projects`) | `list_projects`, and `list_prs` with `prs` |
| opens one of your listed projects, or shows another of its tabs | an agent `attach` for the tab on screen only, and a shell `attach` with that tab's `session_id` while the shell is visible |
| presses `+` in your group, or `Alt+n` in your project (with `create`) | `create_form`, then `create` with the values |
| presses `d` on one of your projects or its tabs (with `remove`) | `remove_form`, then `remove` with the values |
| chooses one of your actions from a context menu (with `actions`) | `action_form` first when it has `form`, then `action` with the values |
| accepts files one of your sessions offered (with `fetch`) | a `fetch` per file, one at a time, then `offer_ended` with `received` |
| declines an offer, lets it expire, or wrk refuses it (with `fetch`) | `offer_ended` with `declined`, `expired` or `refused` |
| drops files on one of your panes and answers `y`, or picks them with `Alt+p` (with `put`) | a `put` per file, one at a time |
| opens a sign-in link with a loopback `redirect_uri` from one of your panes (with `forward`) | one `forward`, then your command once per connection the browser makes to that port |

Before every request except `close` and `offer_ended`, wrk probes the socket. If nothing is
listening and `command` is set, it **launches** the daemon:

- **What runs:** `command`, with `WRK_PLUGIN_SOCK=<socket>` added to wrk's
  environment.
- **Where:** wrk's working directory, which you shouldn't rely on.
- **Input and output:** stdin is `/dev/null`. stdout and stderr are appended to
  `$XDG_RUNTIME_DIR/wrk/plugin/<name>.log`, after a
  `--- wrk: launching [...] ---` header.
- **Process group:** the daemon gets its own, so a hangup aimed at wrk's
  terminal doesn't reach it.
- **Stale socket:** a socket *file* at that path that nothing listens on is
  removed first.

Then it waits for the socket to start answering:

- If the process **exits first**, the tab shows its exit status and the last
  line it logged, at once.
- If it neither listens nor exits within `startup_timeout`, it is **killed**.
- After a failed launch, requests within 3 s get the same error without another
  launch, so one project open doesn't launch five times.

wrk **relaunches a daemon that has died** on the next request, and it **never
stops the daemon** when wrk exits. The daemon may serve other wrk instances, and
it may exit on its own when idle, since wrk will start it again.

## A complete plugin in Rust

Depend on this crate so your types match wrk's by construction:

```toml
[dependencies]
wrk-plugin = { git = "https://github.com/kinyoklion/wrk", tag = "<a wrk release tag>" }
anyhow = "1"
serde_json = "1"
```

The example below treats each project as an SSH host (`[project.plugin_config]
host = "…"`) and each tab as a tmux session on it. tmux keeps the session alive
on the host when the pane or wrk goes away, so reopening a tab re-attaches it.
Replace the bodies of `attach` and `list` with calls to your own service. The
rest is boilerplate you can keep.

```rust,no_run
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use wrk_plugin::client::SOCKET_ENV;
use wrk_plugin::proto::{
    self, AttachKind, AttachRequest, AttachResponse, Capabilities, HelloResponse, ListResponse,
    PluginSession, ProjectPayload, Request, SessionState, TransferResponse,
};

fn main() -> Result<()> {
    // wrk names the socket to bind. Bind exactly that path.
    let socket = std::env::var_os(SOCKET_ENV).context("WRK_PLUGIN_SOCK is not set")?;
    let _ = std::fs::remove_file(&socket); // a leftover from a previous run
    let listener = UnixListener::bind(&socket).context("binding the control socket")?;
    // stdout and stderr go to wrk's plugin log, not to a terminal.
    eprintln!("ssh-tmux: listening on {}", socket.to_string_lossy());
    for stream in listener.incoming().flatten() {
        // wrk sends requests concurrently; a slow one must not hold up the rest.
        std::thread::spawn(move || serve(&stream));
    }
    Ok(())
}

/// One connection: one request line in, one reply line out.
fn serve(stream: &UnixStream) {
    let mut line = String::new();
    if BufReader::new(stream).read_line(&mut line).unwrap_or(0) == 0 {
        return; // wrk's liveness probe: it connects, then hangs up
    }
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(request) => handle(request).unwrap_or_else(|e| proto::error_reply(format!("{e:#}"))),
        // An unknown method or a malformed line gets an error reply, never a crash.
        Err(e) => proto::error_reply(format!("unsupported request: {e}")),
    };
    let mut stream = stream;
    if let Err(e) = stream.write_all(format!("{reply}\n").as_bytes()) {
        eprintln!("ssh-tmux: writing a reply failed: {e}");
    }
}

fn handle(request: Request) -> Result<String> {
    match request {
        Request::Hello => proto::ok_reply(&HelloResponse {
            name: "ssh-tmux".into(),
            version: "0.1.0".into(),
            // Advertise exactly what you implement.
            capabilities: Capabilities {
                list: true,
                shell: true,
                forward: true,
                ..Default::default()
            },
        }),
        Request::ListSessions { project } => proto::ok_reply(&ListResponse {
            sessions: list(&project)?,
        }),
        Request::Attach(request) => proto::ok_reply(&attach(request)?),
        // A sign-in callback: ssh carries the browser's connection to the port.
        Request::Forward { project, port, .. } => proto::ok_reply(&TransferResponse {
            command: vec![
                "ssh".into(),
                "-W".into(),
                format!("127.0.0.1:{port}"),
                project_host(&project)?.to_string(),
            ],
            ..Default::default()
        }),
        // Not advertised, so wrk never sends these, but answer anyway.
        Request::Close { .. } => proto::ok_reply(&serde_json::json!({})),
        Request::ListProjects
        | Request::CreateForm { .. }
        | Request::Create { .. }
        | Request::RemoveForm { .. }
        | Request::CloseForm { .. }
        | Request::Remove { .. }
        | Request::Fetch { .. }
        | Request::OfferEnded { .. }
        | Request::Put { .. }
        | Request::ListPrs
        | Request::ActionForm { .. }
        | Request::Action { .. } => {
            Ok(proto::error_reply("not supported"))
        }
    }
}

/// The host a project lives on, from its `[project.plugin_config]`.
fn project_host(project: &ProjectPayload) -> Result<&str> {
    project.config.get("host").map(String::as_str).ok_or_else(|| {
        anyhow!(
            "set `host` under [project.plugin_config] for '{}' in projects.toml",
            project.name
        )
    })
}

fn attach(request: AttachRequest) -> Result<AttachResponse> {
    let host = project_host(&request.project)?.to_string();
    if request.kind == AttachKind::Shell {
        return Ok(AttachResponse {
            command: vec!["ssh".into(), "-t".into(), host],
            ..Default::default()
        });
    }
    let session = match (request.session_id, request.fresh) {
        (Some(id), _) => id,                       // reopen this tab's session
        (None, false) => "main".to_string(),       // the project's default session
        (None, true) => format!("wrk-{}", now_ms()), // the picker's "New session"
    };
    // ssh joins its arguments into one command line for the *remote* shell,
    // so quote anything you didn't generate yourself (listed names can be
    // arbitrary). `-A` attaches if the session exists, else creates it, which
    // makes a repeated attach harmless.
    let remote = format!("tmux new-session -A -s {}", shell_quote(&session));
    Ok(AttachResponse {
        command: vec!["ssh".into(), "-t".into(), host, remote],
        session_id: Some(session), // wrk records it and sends it back next time
        ..Default::default()        // no extra env; cwd = the project's local path
    })
}

/// The host's tmux sessions, for the new-tab picker.
fn list(project: &ProjectPayload) -> Result<Vec<PluginSession>> {
    let output = Command::new("ssh")
        // The daemon has no terminal: ssh must never prompt, and must give up
        // well within wrk's request_timeout.
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
        .arg(project_host(project)?)
        .arg("tmux list-sessions -F '#{session_name}'")
        .output()
        .context("running ssh")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("no server running") {
            return Ok(Vec::new()); // nothing started on this host yet
        }
        return Err(anyhow!("listing tmux sessions failed: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|name| !name.is_empty())
        .map(|name| PluginSession {
            id: name.to_string(),
            name: None,
            state: SessionState::Running,
            status: None,
            note: None,
            actions: Vec::new(),
        })
        .collect())
}

/// `'…'`-quote `s` for a POSIX shell.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}
```

Register it with `command = ["/abs/path/to/ssh-tmux"]` under
`[plugin.ssh-tmux]`.

**Other languages.** Nothing requires Rust. Any program that can listen on a
Unix socket and speak the JSON above is a plugin. Build the replies from the
examples in this guide, and **make the launch command something that runs on
the host as wrk sees it** (see Pitfalls). That is where interpreter-based
plugins usually go wrong.

## Status: keeping the sidebar dot accurate

wrk's sidebar shows a dot per tab: busy, stopped (idle), or waiting on the user.
It learns these from status lines sent to its socket. A plugin tab has three
possible sources:

1. **The agent's own hooks.** If the agent runs on this machine with wrk's hooks
   installed (`wrk install-hooks`), it reports through the `WRK_SOCK` / `WRK_TAB`
   wrk put in its environment. The plugin does nothing.
2. **The plugin pushes status.** For agents that can't reach wrk, such as one on
   a remote box. Advertise the `status` capability. Every agent `attach` then
   carries `wrk_sock` (wrk's socket) and `wrk_tab` (the tab's id). To report a
   state change, connect to `wrk_sock` and write one line, the same one
   `wrk hook` sends. wrk sends no reply.
3. **Neither.** wrk falls back to a heuristic: no terminal output for a moment
   reads as "waiting".

```rust,no_run
use std::io::Write;
use std::os::unix::net::UnixStream;

/// Tell wrk that tab `wrk_tab` is now `kind`: the line `wrk hook <kind>` sends.
/// Fire-and-forget; wrk sends no reply.
fn push_status(wrk_sock: &str, wrk_tab: &str, kind: &str) -> std::io::Result<()> {
    let line = serde_json::json!({ "cmd": "status", "tab": wrk_tab, "kind": kind });
    UnixStream::connect(wrk_sock)?.write_all(format!("{line}\n").as_bytes())
}
```

| `kind` | meaning |
|---|---|
| `busy` | the agent is working (the user submitted a prompt) |
| `stopped` | the agent finished its turn and is idle |
| `waiting` | the agent is blocked on the user (a permission prompt, a question) |
| `subagent-start`, `subagent-stop` | a sub-agent started or finished (a counter) |
| `session` | the agent switched sessions; send the new `"session_id"` with it |

Rules:

- **Key your routing on what the latest `attach` sent.** `wrk_tab` and
  `wrk_sock` change every time wrk restarts, and one session can be attached by
  more than one tab or wrk instance. Update the mapping on every `attach`.
- **Leave out `session_id` unless the session really changed.** wrk adopts a new
  id (and may rename the tab), so send it only with `session`, when the agent
  moved to a different session that a later `attach` should resume.
- **A refused connection means that wrk is gone.** Drop the route; don't retry.
- **Your daemon may restart while wrk runs.** wrk relaunches it but does not
  re-`attach` running tabs, so keep routes somewhere that survives a restart.
  The reference plugin's `--relay-status` mode encodes the route in the agent's
  own environment for this reason (`WRK_TAB=<tab>@<wrk socket>`). A status
  change that happens while your daemon is down is lost.

How the plugin learns its agents' states is up to you: your service's API, or
hooks on the box that call back to the plugin.

## Files: letting a session send files to wrk

An agent on a remote box can't hand wrk a file, so with the `fetch` capability
the plugin does it. When a session has files for the user (for example, the
agent ran your box's equivalent of `wrk view report.md`), connect to the
`wrk_sock` of a tab showing that session and write one line, like a status line.
wrk sends no reply on that connection:

```json
{"cmd":"offer","tab":"tab0","offer":"o-17","expires_in":600,"files":[{"name":"report.md","size":4121,"open":true},{"name":"img/chart.png","size":48213}]}
```

| field | meaning |
|---|---|
| `tab` | the `wrk_tab` of a tab showing the session |
| `project` | in place of `tab`, for an offer from a project's **shell pane**: the project's key, as the shell attach's `project.name` (and the pane's `WRK_PROJECT`) has it. Name exactly one of `tab` and `project`. |
| `offer` | your id for this offer, sent back on each `fetch` and on `offer_ended` |
| `expires_in` | seconds, from when wrk reads the line, that the user has to answer. Then wrk takes the prompt down, says so in the status bar, and sends `offer_ended` with `expired`. Optional: without it the prompt waits for an answer. |
| `files[].name` | where the file goes, relative to the project's folder: plain path components only (`report.md`, `img/chart.png`). Keep the files' layout relative to each other, so a document's relative links and images still work. |
| `files[].size` | its size in bytes, shown to the user. A `fetch` that delivers a different number of bytes fails. |
| `files[].open` | open it in a markdown tab once it arrives, as `wrk view` does. Optional, default `false`. |

`proto::Offer::line()` builds this line in Rust. wrk shows the user the files,
their sizes, which ones replace an earlier copy, and the folder they go into
(`~/Downloads/wrk/<project>/` by default, configurable as `[transfer] dir`).
On acceptance each file gets a `fetch`, one after another. Then, and whenever
an offer ends without one (declined, expired, refused), wrk sends one
`offer_ended` saying how it went (see `fetch` and `put`), so whatever on the
box is waiting on the send can report it: `declined` is not the same as nobody
answering, and a file that failed on wrk's side is not one still to come.

An offer from a shell pane is asked about like a tab's, naming the project's
shell as the sender. Its files go into the project's folder and the received
files list, tied to the session the shell was attached for when wrk knows one
(as `put` is): a document listed with `open` goes under that session's tab
when it's open, and under the project otherwise. The shell must be the one you
attached (not wrk's local fallback), and open.

Rules:

- **Snapshot what you offer.** The user approves the sizes they saw, and a
  `fetch` can come minutes later. Serve the bytes the offer described (a copy
  taken when it was made), not whatever the file holds by then.
- **wrk refuses the whole offer** if a name is absolute, has `..`, has control
  characters, repeats, or would put one file inside another (`a` and `a/b`),
  or if it names both a `tab` and a `project`, or neither. The user sees why
  in the status bar, and you get `offer_ended` with `refused` and the reason
  (when wrk can tell the offer is yours: an offer for a tab you attached that
  has since closed counts, one naming nothing wrk knows doesn't).
- **No pane, no offer.** An offer must name a tab, or a project whose shell
  you attached, that is open in that wrk. If none shows the session, hold the
  offer and send it when one is attached (an `attach` brings a fresh
  `wrk_tab` and `wrk_sock`).
- **Give a waiting command a deadline.** If something on the box blocks until
  the send is done, put its timeout in `expires_in`, so the prompt doesn't
  outlive it: an accepted offer whose sender has given up only fails each
  `fetch`.
- Route offers the way you route status lines (see the Status rules): by what
  the latest `attach` sent, and drop a route whose socket refuses connections.

## Pitfalls

These are the ways plugins actually fail. Most of them hit the first version
of the reference plugin.

- **The launch command must run where wrk runs it, not just in your dev shell.**
  wrk executes `command` with its own environment and `PATH`. An interpreter on
  your shell's `PATH` (a `python3` inside a nix shell, a venv, a container, or a
  sandbox) may not exist for wrk. Then the daemon exits with status 127 before
  it ever listens. Use absolute paths, prefer a compiled binary, and test the
  launch with wrk's launcher (see Testing).
- **Unix socket paths are limited to about 108 bytes.** A deep
  `XDG_RUNTIME_DIR` or a test tempdir can exceed it, and the bind fails. Keep
  socket paths short.
- **Bind exactly `WRK_PLUGIN_SOCK`.** wrk waits for that path. If you also start
  the daemon by hand, remove a stale socket file before binding, as the
  skeleton does.
- **Ignore empty connections.** These are liveness probes. Logging each one
  floods the log, and crashing on one makes the plugin look dead.
- **Never block the accept loop.** Use one thread or task per connection. A
  plugin that handles requests one at a time makes every tab wait on the
  slowest request.
- **Keep `attach` fast.** If getting a box ready takes minutes, don't make
  `attach` wait (wrk gives up after `request_timeout`). Return a command that
  does the waiting itself, for example `["boxctl", "connect", "--wait",
  "i-0abc123"]`. The user then watches progress in the pane, can read errors
  there, and can close the tab to cancel. Raise `request_timeout` only for
  work that must finish before you know what to run.
- **Make `attach` idempotent.** wrk re-attaches on every project open where a
  pane isn't running, after every wrk restart, and when two tabs or two wrk
  instances pick the same session. Attaching the same `session_id` twice must
  reconnect, not create a second box or session.
- **Quote what you put into remote command lines.** ssh joins its arguments
  into one string for the remote shell. A session name containing spaces or
  `;` breaks the command, or worse. Prefer argv everywhere else, which is what
  `command` already is.
- **The daemon has no terminal.** Its stdin is `/dev/null`, so anything it runs
  must not prompt (`ssh -o BatchMode=yes`). The *pane's* command does have a
  terminal, so an interactive prompt there (a password, an MFA code) is fine.
- **Logs are appended and not rotated.** Write to stderr in moderation, and
  never log secrets.
- **Don't assume a single wrk.** Several instances can share one daemon. Don't
  exit when one of them goes quiet, unless an idle exit is what you want.

## Testing

Test at three levels. Each one catches a different class of bug.

1. **Handlers, as plain functions.** Build an `AttachRequest`, call your
   `attach`, and assert the command. Check that the `hello` reply parses:
   `proto::parse_reply::<HelloResponse>(&reply)`.
2. **The wire format, in memory.** `UnixStream::pair()` gives you two connected
   ends. Write a request line into one, call `serve` on the other, and read the
   reply. Also check that an empty connection is ignored. See the reference
   plugin's `serve_answers_requests_and_relays_hook_lines_without_replying`.
3. **The launch, exactly as wrk does it.** This is the level that catches the
   "works in my shell" failures. In a Cargo integration test,
   `env!("CARGO_BIN_EXE_<your-bin>")` is the path of your built binary:

```rust,no_run
use std::path::Path;
use std::time::Duration;

use wrk_plugin::client::{call, launch};
use wrk_plugin::proto::{HelloResponse, Request};

/// Start the plugin with wrk's own launcher and the same `command` you put in
/// settings.toml, then talk to it over its socket.
fn launched_like_wrk(command: &[String], dir: &Path) -> anyhow::Result<()> {
    let socket = dir.join("p.sock"); // keep it short: ~108-byte limit
    let mut daemon = launch(command, &socket, &dir.join("p.log"), Duration::from_secs(10))?;
    let hello: HelloResponse = call(&socket, &Request::Hello, Duration::from_secs(5))?;
    assert_eq!(hello.name, "ssh-tmux");
    // … then an `attach` for each case in the attach table above …
    daemon.kill()?;
    daemon.wait()?;
    Ok(())
}
```

`launch` fails the same way wrk would: it reports the exit status and the last
log line if the daemon dies, and kills it if it never listens.

**Poking a running daemon by hand.** `socat` is a quick way to send a single
request:

```sh
sock=$XDG_RUNTIME_DIR/wrk/plugin/ssh-tmux.sock
printf '%s\n' '{"method":"hello"}' | socat -t 30 - UNIX-CONNECT:"$sock"
tail -n 20 "$XDG_RUNTIME_DIR/wrk/plugin/ssh-tmux.log"
```

**In a real wrk, without touching your own.** wrk reads its config from
`$XDG_CONFIG_HOME/wrk/` and keeps sockets and logs under `$XDG_RUNTIME_DIR/wrk/`,
so a scratch pair of directories gives you a separate instance. Keep the runtime
path short:

```sh
mkdir -p /tmp/wt/config/wrk /tmp/wt/run && chmod 700 /tmp/wt/run
# write /tmp/wt/config/wrk/settings.toml ([plugin.…]) and projects.toml (plugin = "…")
XDG_CONFIG_HOME=/tmp/wt/config XDG_RUNTIME_DIR=/tmp/wt/run wrk
```

A coding agent can drive that headlessly with tmux:

```sh
tmux new-session -d -s wt -x 160 -y 45 'XDG_CONFIG_HOME=/tmp/wt/config XDG_RUNTIME_DIR=/tmp/wt/run wrk'
tmux send-keys -t wt Enter
tmux capture-pane -p -t wt
```

The first key sent right after wrk starts can be swallowed, so allow a moment
and re-check. Then go through the user's actions:

- open the project;
- add a tab with `Alt+n`, both "New session" and a listed session;
- close a tab;
- end a pane's process, then reopen the project (it should re-attach);
- quit and restart wrk (each tab should resume its recorded session);
- kill the daemon, then reopen (wrk should relaunch it);
- break the launch command (the tab should explain why at once).

## Errors wrk shows, and what they mean

| message in the tab | cause |
|---|---|
| `there is no [plugin.<name>] table in settings.toml` | The project names a plugin that isn't registered. |
| ``nothing is listening on <socket> and no `command` is configured to start it`` | The daemon isn't running and wrk wasn't told how to start it. |
| ``starting the plugin failed: could not run `<program>`: …`` | `command[0]` doesn't exist or isn't executable *for wrk*. |
| `starting the plugin failed: the process exited (exit status: N) before listening: <last log line> (log: …)` | The daemon died during startup. The log has the rest. |
| `starting the plugin failed: the process did not listen on <socket> within Ns and was stopped` | It never bound the socket: wrong path, or startup is too slow for `startup_timeout`. |
| `no response after Ns waiting for a reply` | A request took longer than `request_timeout`. |
| `the plugin closed the connection without replying` | The handler crashed or returned without writing a line. |
| `malformed reply (…)` / `unexpected reply (…)` | The reply isn't one line of JSON, or doesn't match the method's response. |
| `the plugin returned no command to run` | An agent `attach` returned an empty `command`. |
| anything else | Your own `{"ok": false, "error": …}` message. |

These appear in an agent tab's pane. A failed **shell** `attach` doesn't leave
the shell pane empty: wrk starts a local shell instead and shows
`plugin '<name>': using a local shell (<error>)` in the status bar. The same
errors appear in the new-tab picker as `couldn't list sessions: <error>`.

## Before you call it done

- [ ] `hello` parses with `parse_reply::<HelloResponse>` and advertises exactly
      the capabilities you implement.
- [ ] The `command` in `settings.toml` uses absolute paths, and an integration
      test starts it with `wrk_plugin::client::launch`.
- [ ] Every request gets exactly one single-line reply within `request_timeout`,
      and errors are messages a user can act on.
- [ ] Empty connections (probes) are ignored quietly, and requests are handled
      concurrently.
- [ ] `attach` is idempotent for a given `session_id`, follows the
      `session_id` / `fresh` table, and returns `session_id` for anything it
      creates.
- [ ] Anything that must survive a closed pane or a wrk restart lives outside
      the pane's process.
- [ ] Values put into remote shell command lines are quoted.
- [ ] With `fetch`: anything waiting on an offer listens for its `offer_ended`,
      and gives the offer an `expires_in` no longer than it waits.
- [ ] With `status`: routes are updated on every `attach`, pushes to a gone wrk
      are dropped, and you've decided what happens if the daemon restarts.
- [ ] You've walked through the "In a real wrk" checklist in a scratch instance.
