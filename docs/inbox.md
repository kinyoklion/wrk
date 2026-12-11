# Inbox: what sessions need from you

Status: the wrk side is built (see "As built" at the end for where it
differs from this design); the hangar side is still to do. Spans two repos:
**wrk** (the inbox, its store and UI in both frontends, the `wrk inbox`
command and the wire types) and **hangar** (the same command and hooks
inside VMs and host sessions, relayed to wrk).

## Goal

When an agent stops because it needs something from you (an answer, a
decision, approval, a review), it says so in its session as it always has
**and** posts to wrk's inbox. The inbox is one list across every project and
session, so you can see what's waiting on you without visiting each tab.

- **One item per question.** An agent that stops with four questions posts
  four items. Each one stays open until it's answered, so the three you
  didn't get to don't scroll out of sight and get forgotten.
- You can filter the list by project or by session.
- On an item you can **dismiss** it, **jump** to its session, or **reply**.
  A reply is typed into the session as a prompt, and dismisses the item.
- A session waiting on a permission prompt gets an item too, which clears
  itself once the prompt is answered.
- Dismissed items are hidden by default; a toggle shows them.
- The inbox is persistent: it survives restarts of `wrk` and `wrk-gui`, and
  both see the same inbox, even when both are running.

Out of scope for now: items from non-agent sources (a widget or CI script;
the API below makes that easy to add later), attachments, threads (a reply
is one message, not a conversation), and showing the inbox in hangar's web
UI.

## Words

- **Item**: one question or request from one session. It is *open* until
  it's dismissed.
- **Batch**: the items a session posted during one turn. The list groups
  them, so four questions from one stop read as one block of four.
- **Kind**: `question` (posted by the agent) or `permission` (made by wrk
  from a permission prompt).
- **Dismissed**: closed, by one of:
  - `Dismissed`: you dismissed it in the list;
  - `Replied`: you replied to it from the list;
  - `Answered`: you jumped to the session from it and then sent the session
    a prompt (see Answering in the session);
  - `Resolved`: the agent itself marked it answered;
  - `PermissionAnswered`: the permission prompt it stood for was answered.

  The reason is kept and shown in the dismissed view, where any item can be
  restored.

## How an agent posts

### Posting

```sh
"$WRK_BIN" inbox add "Which migration strategy for users?" --body "A keeps…"
"$WRK_BIN" inbox add "Ready for review" --body-file summary.md
```

- `title` (required): one line, cut to 200 characters.
- `--body TEXT` or `--body-file PATH` (`-` for stdin): markdown, capped at
  64 KiB.
- It reads `WRK_SOCK`/`WRK_TAB` like `wrk hook`, and sends
  `ipc::Request::InboxAdd`, an API-style request: on success it prints the
  item's id (`i-7f3a9c2e`). Outside wrk it prints `not running under wrk;
  nothing posted` and **exits 0**, so an agent following the skill never sees
  a failure it has to handle.

The agent posts *after* writing its questions in the session, so the
session's transcript is complete on its own.

### Keeping its items up to date

Because questions are separate items, the agent can close the ones you've
answered and leave the rest open:

```sh
"$WRK_BIN" inbox list                  # this session's open items: id, title
"$WRK_BIN" inbox resolve i-7f3a9c2e …  # mark these answered
```

Both act only on the caller's own session (`WRK_TAB`), so an agent can't
touch another session's items. `resolve` dismisses with `Resolved`.

### Teaching the agent: the `wrk-inbox` skill

`wrk install-hooks` installs one more skill next to `wrk-view`:
`wrk-inbox` (`~/.claude/skills/wrk-inbox/SKILL.md`, same marker, removed by
`uninstall-hooks`; Kimi gets it through its skills path). It is
model-invoked, and its description covers both moments it matters:

> Use when you are about to stop and need something from the user (an
> answer, a decision, approval, or a review), and whenever the user replies
> while you have questions open in their wrk inbox.

The body tells it to:

1. **When stopping with questions:** write them in the reply as usual, then
   post **one item per question**, each with a title that reads well out of
   context ("Pick a migration strategy for `users`", not "Question 2") and
   the options in its body. Don't post when the work is simply done and
   nothing is needed.
2. **When the user replies:** run `inbox list`, `inbox resolve` every item
   the reply answered, and leave the rest open. If any are still open when
   it next stops, it repeats them briefly at the end of its reply ("Still
   open: …") instead of posting them again.

If the skill proves unreliable, a `SessionStart` hook line can carry the
same instructions later; the commands stay the same.

### Wire types (`src/ipc.rs`)

```rust
/// `wrk inbox add`: a session needs something from the user.
pub struct InboxAdd {
    pub tab: String,                // WRK_TAB
    pub session_id: Option<String>, // Claude's session id, if the caller knows it
    pub title: String,
    #[serde(default)]
    pub body: String,
}
/// `wrk inbox list` → `{"items":[{id,title,created_at}]}`, this session's open items.
pub struct InboxList { pub tab: String }
/// `wrk inbox resolve` → `{"resolved":N}`; ids not open in this session are ignored.
pub struct InboxResolve { pub tab: String, pub ids: Vec<String> }
```

`{"cmd":"inbox_add"|"inbox_list"|"inbox_resolve",…}`, all in
`Request::is_api`, answered by `handle_api`.

### Remote sessions (plugins)

An agent in a VM can't reach `WRK_SOCK`. It goes the way status and file
offers already go: a plugin with `caps.status` (which gets `wrk_sock` and
`wrk_tab` on agent attaches) relays the agent's lines to wrk with the tab id.
`inbox_add` and `inbox_resolve` are one-way for the agent's purposes;
`inbox_list` needs its answer relayed back, so the plugin relays it as a
request and returns the reply line (see hangar below). Replies need nothing
from the plugin: they are typed into the session's pane, which is already
attached through the plugin.

## Permission items

The `Notification` hook already turns a session red when Claude waits on a
permission prompt. With `[inbox] permissions = true` (the default) it also
makes an item:

- `wrk hook waiting` already reads the hook's stdin event. It passes along
  the event's `message` ("Claude needs your permission to use Bash") and
  `notification_type` when the harness sends one. Only permission prompts
  make an item; Claude's "waiting for your input" idle notification doesn't
  (it's matched by `notification_type`, falling back to the message text).
- The item is `kind: permission`, titled from the message. A session has at
  most one: a newer prompt replaces the open one.
- It's dismissed as `PermissionAnswered` on the session's next status event
  that isn't `waiting` (busy, stopped, a sub-agent start or stop). No new
  hook is added for this, so after a long tool run the item can stay up
  until the run ends; you can also dismiss it yourself.
- In the list, permission items are marked `⚠` and sort above questions.
  Reply on one is just jump: a permission prompt is answered in the pane.

Kimi's `PermissionRequest`/`PermissionResult` hooks map the same way when
Kimi runs hooks.

## Store

`$XDG_STATE_HOME/wrk/inbox.json` (default `~/.local/state/wrk/inbox.json`),
beside `prs.json` and `received.json`, and like them not `projects.toml`.

```rust
pub struct InboxItem {
    pub id: String,                 // random; stable across instances
    pub created_at: u64,            // unix seconds
    pub batch: u64,                 // see below
    pub kind: ItemKind,             // Question | Permission
    pub project: String,            // wrk project key (remote::key for plugin projects)
    pub session_id: Option<String>, // Claude / plugin session id: the durable identity
    pub tab_name: String,           // the session's name when posted, for display
    pub title: String,
    pub body: String,
    pub reply: Option<PendingReply>,// a reply waiting for the session to start
    pub dismissed: Option<Dismissal>,
}

pub struct PendingReply { pub text: String, pub at: u64, pub error: Option<String> }

pub struct Dismissal {
    pub at: u64,
    pub how: DismissedBy,           // Dismissed | Replied | Answered | Resolved | PermissionAnswered
    pub reply: Option<String>,      // the text, for Replied
}
```

- **Session identity.** Items are keyed by Claude's session id, not
  `WRK_TAB`: a tab's `status_id` lives for one run, while the session id is
  in `projects.toml` and comes back when the tab is reopened.
  `handle_inbox_add` resolves `tab` to project and session the way
  `handle_status_update` does (the caller's session id wins).
- **Batches.** `batch` is the `created_at` of the session's last `busy`
  (the prompt that started the turn), so every item from one turn shares it.
  An agent without hooks has no reported turns; its items join the batch of
  its banner if that was posted in the last five minutes.
  wrk already sees that event; it keeps it per tab in memory.

### Two instances at once

The existing stores are load-once, save-whole. That's fine for PRs, but the
inbox must stay right when `wrk` and `wrk-gui` both run: an item posted to
one must show in the other, and dismissing in either must stick. So every
change is applied as an operation, not a snapshot:

1. take an exclusive `flock` on `inbox.json.lock`,
2. re-read `inbox.json`,
3. apply the change (add an item, dismiss, restore, set a pending reply),
4. write it atomically (tmp + rename) and unlock.

Each instance `stat`s the file once a second from its tick and reloads when
the mtime or size changes, so the other instance's changes show up within a
second. Load and save are no-ops under `cfg(test)`, as for the other stores;
tests use `load_from`/`apply_to` with a temp path.

### Retention

Dismissed items are pruned once dismissed for longer than `[inbox] keep`
(default `30d`). Open items are never pruned.

## Answering in the session

Sending a session a prompt does **not** dismiss its items in general: a
reply about one question mustn't close the other three. Two things close
items answered in the pane instead:

1. **The item you came from.** Jumping to a session from an item (`Enter`
   in the list, a click on its banner or desktop notification) arms that one
   item. The next prompt you send that session (its `busy` from
   `UserPromptSubmit`) dismisses it as `Answered`. Only one item is armed
   per session; jumping again from another item of the same session moves
   the arm. Leaving the session doesn't disarm it, so answering a little
   later still counts, but the arm expires after `[inbox] arm_for` (default
   `30m`), so an unrelated prompt much later doesn't close it. The arm is
   in memory only.
2. **The agent.** Through the skill, it `resolve`s whatever else your
   prompt answered.

## UI

Both frontends draw the same `App` state, so this is one `ModalState::Inbox`
list (like `Alt+g`'s PR list) that the TUI renders in `src/ui/inbox.rs` and
the GUI in `crates/gui/src/dialogs.rs`, plus markers and a strip on the
session itself.

### The list (`Alt+i`, `GlobalAction::Inbox`)

```
┌ Inbox · 6 open · all projects ───────────────────────────────────────┐
│ ⚠ 1m   wrk / ci fixes          Allow Bash: cargo test --workspace     │
│ wrk / inbox design · 4 open · 2m                                     │
│ ▸        Pick a store for the inbox                                  │
│          Lock the file or one file per instance?                     │
│          Keep dismissed items how long?                              │
│          Name of the key binding                                     │
│ notes / main · 14m                                                   │
│          Ready for review                                            │
├──────────────────────────────────────────────────────────────────────┤
│ Pick a store for the inbox                                           │
│ Two options: a JSON file under XDG_STATE_HOME, or one per project…   │
├──────────────────────────────────────────────────────────────────────┤
│ ⏎ jump  r reply  d dismiss  p project  s session  a dismissed  / filter│
└──────────────────────────────────────────────────────────────────────┘
```

Permission items first, then sessions with open items, newest first. Each
session is a heading (project / session, open count, age of its newest
item), its items under it in the order they were asked, batch after batch.
Under the list, the selected item's body (wrapped text in the TUI, rendered
markdown in the GUI, scrollable). Keys:

| Key | Does |
|---|---|
| `Enter` / `o` | Jump: arm the item (see above), focus the session's tab (live, else reopen the persisted or listed session, else open the project), and close the list. The item stays open. On a session heading, jumps without arming. |
| `r` | Reply (below). |
| `d` | Dismiss. In the dismissed view, `d` restores instead. On a heading, dismisses the session's open items after a confirm. |
| `p` | Show only the selected item's project; again to show all. |
| `s` | Show only the selected item's session; again to show all. |
| `a` | Show dismissed items too, dimmed, with how and when. |
| `/` | Filter by text (title, body, project, session). |
| `Esc` | Close (or leave the reply / filter field). |

The title shows the scope ("all projects", "project wrk", "session wrk /
inbox design") and the open count in that scope. The GUI does the same with
the mouse: click a row to select, double-click to jump, buttons on the
selected row for Reply / Dismiss / Jump, and chips for the scope.

**Opening it already scoped:** the sidebar's context menu on a project or
session row gets "Inbox", which opens the list scoped to it.

### Replying

`r` opens a text field under the selected item's body (prefilled with the
draft if an earlier reply is still pending). `Enter` sends, `Esc` cancels.

**The session is running:** the text is typed into the agent pane and
submitted, the same way `wrk api send --submit` does (`paste_bytes` + a
delayed Enter), so a busy Claude queues it as if you'd typed it. The item is
dismissed as `Replied`, keeping the text, and the list moves to the next
item, so you can work down a session's questions in one go. Each reply is
its own prompt; the agent resolves anything else it answered.

**The session isn't running** (tab closed, project unloaded, agent exited,
or a plugin tab still attaching): wrk opens it in the background, without
taking focus, and holds the reply on the item as `reply: PendingReply`
(saved in the store, so it survives a quit). The row shows `reply pending`.
The reply is sent once the agent is ready:

- the tab's pane is up **and** its agent has reported `session` or
  `stopped` since it started (the hook is the readiness signal), **and** the
  pane has been quiet for 500 ms, so the input box is drawn;
- for a harness without hooks, the pane has been quiet for 2 s after its
  first output.

Then it's typed and submitted as above and the item is dismissed as
`Replied`. If the agent isn't ready within 90 s, or opening the session
fails, the reply stays on the item with its `error`, the item stays open,
and the status bar says why; `r` again retries with the text prefilled.
A pending reply left by a quit is retried when wrk starts again, when its
session's project is opened.

### Keeping open items in sight

The list alone doesn't solve "four questions, we talk about one, the rest
are forgotten", because you're looking at the session, not the list. So the
session shows them too:

- **Session strip.** While the shown agent tab has open items, a one-line
  strip at the top of its pane reads `? 3 open: Lock the file or one file per
  instance? · Keep dismissed items how long? · …`. In the TUI it sits in the
  pane's top border (no resize); in the GUI it's a slim bar above the
  terminal. Clicking it, or `Alt+i` while it shows, opens the list scoped to
  this session. It goes away when the last item is closed.
- **Sidebar:** a session row with open items gets `?` (with a count past
  one) in the waiting color, `⚠` for a permission item. Persisted, dimmed
  session rows show it too. A collapsed or unloaded project shows the total
  on its row.
- **Status bar** (TUI) / **title bar** (GUI): `inbox N` while anything is
  open; clicking it opens the list.
- **Banner:** a new batch posts one notification banner ("<session>: 3
  questions" or the single title; permission items: "<session> needs
  permission"), whose target is the first item. Opening it opens the list
  on that item. So it becomes a desktop notification when wrk isn't focused,
  like any banner. `[inbox] banner = true` by default.
- **The agent repeats them.** Through the skill, any still-open questions
  are listed at the end of its next reply.

## API

For widgets and scripts, on the existing `wrk api`:

| Command | Answer |
|---|---|
| `wrk api inbox [--all] [--project P] [--session S] [--json]` | items, TSV or JSON |
| `wrk api inbox-dismiss <id>` | `{}` |
| `wrk api inbox-reply <id> <text>` | `{"pending":bool}`: false if sent, true if held for the session to start |

`docs/widgets.md` documents them with the other API commands.

## Configuration

```toml
[inbox]
enabled = true      # false: wrk inbox add answers "inbox is off", no markers, strip or list
permissions = true  # permission prompts make items
banner = true       # a new batch also posts a notification banner
keep = "30d"        # how long dismissed items are kept
arm_for = "30m"     # how long a jumped-from item waits for your prompt
```

`Alt+i` is rebindable as `inbox` under `[keys]` like every global action.

## hangar

hangar moves its `wrk-plugin` rev to the wrk commit with the change (and
updates `outputHashes` in `nix/wrk-vm.nix`).

- **Guest:** `wrk-guest` (which is `wrk` in a VM) gets `inbox add`, `inbox
  list` and `inbox resolve`, with the same limits and exit-0 rule. `add` and
  `resolve` append `{"session":…,"kind":"inbox_add"|"inbox_resolve",…}` to
  the events file, as `wrk send` does for offers. `list` needs an answer, so
  it asks the orchestrator over the same channel `wrk update` uses for its
  reply. Setup installs the same `wrk-inbox` skill, and the guest's
  `Notification` hook passes the message along.
- **Daemon / plugin:** relays each event to the wrk attached to that
  session, using the `wrk_sock` and `wrk_tab` it already keeps for status,
  and relays `list` answers back. If no wrk is attached, adds and resolves
  are held (in memory, in order, a few dozen per session) and delivered on
  the next attach, so items from a VM session nobody is watching aren't
  lost; `list` then answers from what it holds.

## Delivery

1. **wrk PR:** the `inbox_*` requests and API; `wrk inbox add|list|resolve`;
   the skill; the `Notification` message pass-through; `src/inbox/` (store with lock + reload, batches, arming,
   pending replies, prune); the list, session strip, markers, banner and
   context-menu entry in the TUI and GUI; settings; README, CLAUDE.md and
   widgets.md. Tests: store round trip; two `InboxStore`s on one file seeing
   each other's changes; prune; `handle_inbox_add` resolving a tab (live and
   plugin) and batching; `resolve` only touching the caller's session;
   arming (prompt after jump dismisses only the armed item, re-arming moves
   it, an expired arm dismisses nothing); permission items (only permission
   notifications, one per session, cleared by the next non-waiting status); reply to a live `cat`
   pane (as `api::tests` do); a pending reply delivered once the pane reports
   ready, and kept with an error on timeout; list grouping, scoping, text
   filter and dismissed view.
2. **hangar PR**, after (1) merges: guest commands, hooks and skill, the
   event relay, `list` round trip, hold-until-attached, docs.

## Open questions

None for now.

## As built

Where the wrk implementation differs from the design above:

- **Replying to a session that isn't running** opens the session and shows
  it (`focus_session`), rather than opening it in the background, and closes
  the list. The reply is still held on the item and sent once the agent is
  ready.
- **The GUI shows an item's text as plain text** (line by line), not
  rendered markdown.
- **The count is in the GUI's status bar**, as a clickable chip, not the
  title bar. The TUI's `[inbox N]` status chip isn't clickable; `Alt+i`
  opens the list.
- **Project rows carry no totals.** An unloaded project lists its persisted
  sessions under it, and those rows carry the `?` markers.
- **Banners come down** once none of their batch's items is open (answered,
  resolved or dismissed), in addition to the usual open / dismiss.
- **The sidebar's context menu** shows "Inbox (N)" on a project or session
  row only while it has open items.
- In the list, `PgUp` / `PgDn` scroll the item's text (TUI).
