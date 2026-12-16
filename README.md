# wrk

A terminal UI for juggling several concurrent Claude Code sessions, one per
project — and a desktop window, `wrk-gui`, over the same projects and sessions
(see [Desktop window](#desktop-window-wrk-gui), which also runs on macOS). The TUI is
Linux-first, native rendering (via your terminal), built on
[Ratatui](https://ratatui.rs) + [alacritty_terminal](https://crates.io/crates/alacritty_terminal)
+ [portable-pty](https://crates.io/crates/portable-pty).

```
┌── projects ──┐┌── claude ──────────────┐┌── shell ────────────┐
│  ● wrk *     ││ (claude --resume …,    ││ $ cargo build       │
│  · notes-app ││  embedded PTY → grid   ││                     │
│    scratch   ││  → ratatui widget)     ││                     │
│              ││                        ││                     │
└──────────────┘└────────────────────────┘└─────────────────────┘
 wrk · [claude] (3 live · split)  Alt+1/2/3 panes  Alt+t tabs ...
```

## What it gives you

- **One sidebar of projects**, hand-editable plain-text store at
  `~/.config/wrk/projects.toml`. No DB, syncable to a dotfiles repo.
- **Per-project sessions** — claude and a shell, both embedded as PTYs.
  Switching projects keeps every prior session alive in the background;
  switching back resumes the existing grid + scrollback, no respawn.
- **Multiple Claude sessions per project**: each project can hold any number of
  named Claude tabs, listed in the sidebar nested (indented) under their
  project — `Enter` on one opens it. Switch with `Alt+<` / `Alt+>`, open a new one with
  `Alt+n` (session picker shows sessions discovered on disk), close the active
  tab with `Alt+w`. Resumption is **deterministic**: every tab is tied to a
  specific Claude session ID, persisted to `projects.toml`, and restored via
  `claude --resume <id>`. A tab with no recorded ID yet (brand-new project, or
  a hand-written entry) gets a fresh UUID generated up front and is launched
  with `claude --session-id <uuid> --name <project>` — the new session is bound
  to that ID from its very first launch (and named after its project), then
  written straight back to `projects.toml`. wrk does **not** use `claude
  --continue`, nor does it guess the ID from the filesystem after the fact —
  both would non-deterministically attach to whatever session was newest in the
  directory, which is wrong when multiple projects share a path. If Claude no
  longer has a tab's session (it deletes transcripts unused for longer than
  its `cleanupPeriodDays` setting, 30 days by default), the tab starts a new
  session in its place and the status bar says so. A tab whose agent exits for
  any other reason keeps its last screen up, with the exit status on its
  border, until you reopen the project.
- **Multiple projects per directory**: project names are unique; paths need
  not be, so you can have `wrk-feature` and `wrk-bugfix` both pointing at the
  same directory with separate Claude sessions each. Each project resumes its
  own sessions independently.
- **Two layouts per project, persisted**: split (claude | shell side-by-side,
  resizable) or tabbed (one content area, claude/shell as tabs). Stored in
  `projects.toml` as `layout = "split" | "tabbed"`.
- **Status indicators** on each session in the sidebar — green ● when claude
  has stopped (finished its turn), yellow · while busy, red ● when it is waiting
  on you (a permission prompt or other Notification); markdown tabs show ▤.
  Driven by Claude Code hooks when installed (precise — the hooks push state
  over a socket, no polling), with a time-since-output heuristic as fallback.
  A trailing `*` marks a project with a live session — bright on the active
  project, dim on ones loaded in the background; a project that isn't loaded
  lists its saved sessions dimmed, with no indicator. Press `u` on the projects
  pane to unload one.

  ```text
  ┌ projects ────────────┐
  │wrk *                 │
  │  ● main              │
  │  · handle issues     │
  │  ● implement my cool…│
  │notes                 │
  │    ideas             │
  └──────────────────────┘
  ```
- **In-TUI code review** — a GitHub-style side-by-side diff review, driven from
  Claude. `/start-local-review` opens a full-screen review (file list + side-by-side
  diff, unchanged sections collapsed); comment on any before/after line, then
  `/end-local-review` hands your comments back to Claude to act on. See below.
- **Widgets & notifications** — summon any terminal program (an `fzf` script,
  a TUI) into a floating overlay with `Alt+e`. It drives wrk through `wrk api`:
  list sessions, type into one, switch to one. Anything running in wrk can post
  a notification banner that opens its session when clicked, shown as a
  desktop notification too while wrk isn't focused. See
  [docs/widgets.md](docs/widgets.md) and the GitHub pull-request widget in
  [examples/widgets](examples/widgets/github-prs.sh).
- **Files to and from remote sessions** — an agent in a plugin's session (a VM,
  a remote box) can send you files: wrk lists them with their sizes, and once
  you accept saves them under `~/Downloads/wrk/<project>/` and opens the ones
  it asked to show (`wrk view` on the remote end) in the markdown viewer. Drop
  local files on a remote tab (or press **`Alt+p`** and type their paths) to
  send them the other way: wrk copies them into the session and types their
  paths there into the pane, as a terminal types a dropped file's path. Needs
  a plugin that supports it; see Session plugins below. **`Alt+j`** lists the
  files you've received, newest first: `Enter` opens one with its app
  (`xdg-open`, or `open` on macOS), `r` reveals it in the file manager, `v`
  views a text file in wrk, `y` copies its path and `d` forgets it.
- **Pull requests sessions open** — when a Claude session opens a pull
  request with `gh pr create`, wrk records it against that session (a
  `PostToolUse` hook; see Status hooks) and keeps it after the session ends.
  Its sidebar row gets a `⇡` (with a count past one), colored by the most
  urgent of its PRs: red for failing checks or changes requested, yellow for
  checks still running, green for open, magenta once all are merged or closed.
  **`Alt+g`** lists every PR across projects, newest first, with its state,
  checks, review and session. wrk polls open PRs with `gh pr view` every five
  minutes (so `gh` must be installed and signed in); a session plugin can
  report its own sessions' PRs too. See [Pull requests](#pull-requests).
- **An inbox of what sessions need from you** — an agent that stops with
  questions posts each one to wrk's inbox (`wrk inbox add`, taught by the
  `wrk-inbox` skill), and a permission prompt posts one too. **`Alt+i`** lists
  them across projects, grouped by session: jump to the session, reply (typed
  into it as a prompt), or dismiss. The shown session's open questions sit in
  its pane's top border so they don't scroll out of sight, and its sidebar row
  gets a `?`. Kept in `~/.local/state/wrk/inbox.json`, shared by `wrk` and
  `wrk-gui`. See [Inbox](#inbox).
- **Mouse**: click panes / tabs / projects to focus, double-click a project to
  open it, scroll wheel paginates the alacritty scrollback (10k lines) and
  scrolls the project list when the pointer is over it.
  **Ctrl+click** (or **Shift+click**, if your outer terminal swallows Ctrl) on
  a URL in a claude or shell pane opens it in the browser (`xdg-open`). Works
  for OSC 8 hyperlinks and plain `http(s)://` / `ftp://` URLs. For keyboard
  access, **`Alt+u`** opens a picker over every URL in the focused pane's
  scrollback (newest first, filter by typing).
- **Configurable claude command** for quirky setups (e.g. `steam-run claude`
  on NixOS).
- **Per-pane select + copy**: press **`Alt+s`** to enter select mode (status
  bar shows a `[select]` chip), drag with the mouse to highlight cells in the
  focused pane, release to copy via OSC 52 — works through SSH and bypasses
  the host terminal's whole-row selection. Esc cancels without copying.
- **Copies from programs in panes reach your clipboard**: what a program
  copies with OSC 52 (Claude's copy-on-select and its copy prompts, tmux copy
  mode, a remote shell's `osc52` helper) is passed on to your terminal, as a
  terminal does. That's how a session on another machine, over ssh or in a
  remote tmux, reaches your clipboard at all.
- **Configurable claude command** for quirky setups (e.g. `steam-run claude
  --continue` on NixOS).

## Build

```sh
nix develop                # rust toolchain + dev tools
cargo build --release
./target/release/wrk
```

The Nix flake provides the toolchain. Without Nix, any Rust ≥ 1.86 (edition
2024) works.

`wrk` is a Cargo workspace. `cargo build --release` produces two binaries:
`target/release/wrk` (the TUI) and `target/release/wrk-md` (the standalone
markdown viewer, below). The markdown renderer itself lives in the reusable
`wrk-markdown` library crate under `crates/markdown`. Release tarballs bundle
both `wrk` and `wrk-md`.

## Desktop window (`wrk-gui`)

`wrk-gui` is the same wrk in a window, drawn with [GPUI](https://www.gpui.rs):
the same `projects.toml`, `settings.toml`, sessions, plugins, hooks, pull
requests, reviews, widgets and API, and the same keyboard shortcuts, plus the
mouse — click and double-click in the sidebar and tab strip, a split divider
and sidebar edge to drag, text selection (click, double-click for a word, triple for a line), Ctrl+click
(⌘+click on a Mac) links, files dropped onto a pane. Documents are typeset with real fonts,
highlighted code and rendered Mermaid diagrams. The TUI keeps working; run
either.

```sh
nix run .#wrk-gui                      # or: nix build .#wrk-gui
nix develop -c cargo run -p wrk-gui    # from a checkout
packaging/build-packages.sh            # dist/wrk_*.deb (Debian 12+, Ubuntu) and dist/wrk-*.rpm (Fedora)
```

The packages install `wrk`, `wrk-md` and `wrk-gui`, with a desktop entry.
Started from a desktop menu, the window takes the environment your login
shell sets up (the PATH from `~/.zshrc`, `~/.bashrc` and the like), so a
command found in a terminal, such as a `claude` in `~/.local/bin`, is found
in the window too.
Without Nix, building it needs a C toolchain, `cmake`, `clang`, `pkg-config`
and the development files for xkbcommon (+x11), Wayland, Vulkan, fontconfig,
freetype and xcb; `packaging/build-packages.sh` lists the Debian and Fedora
names. It runs on Wayland and X11 with a Vulkan driver.

### On macOS

`wrk-gui` builds from source with just Apple's Command Line Tools and Rust (no
Xcode: gpui compiles its Metal shaders when the window opens):

```sh
xcode-select --install                     # once, if `cc` isn't there yet
curl https://sh.rustup.rs -sSf | sh        # Rust, if you don't have it
cargo install --path crates/gui --locked   # → ~/.cargo/bin/wrk-gui
wrk-gui
```

It behaves like a Mac app: the traffic lights sit in wrk's header (the whole
header drags the window; a double-click does what System Settings says), there
is a menu bar with every command, a Dock icon, ⌘+click opens links and
Ctrl+click is a right-click. Config is read from `~/.config/wrk` as on Linux
(or `$XDG_CONFIG_HOME/wrk`). Two keyboard schemes, chosen under Settings →
Keyboard (`shortcuts` in `gui.toml`):

* **Mac** (the default on macOS): wrk's commands are on ⌘ with Mac
  conventions — ⌘T / ⌘W new and close session, ⇧⌘[ / ⇧⌘] previous and next,
  ⌘1–⌘9 a session, ⌘O open a document, ⌃⌘S the sidebar, ⌥⌘1/2/3 focus, ⌘C /
  ⌘V, ⌘= / ⌘- / ⌘0, ⌘, settings — and the rest are ⇧⌘ plus the TUI's letter
  (`Alt+g` → ⇧⌘G pull requests, ⇧⌘J received files, ⇧⌘E widgets, ⇧⌘U links,
  ⇧⌘P send files), except ⇧⌘I for the plugin list (`Alt+k`), since ⇧⌘K
  clears a notification, and ⌘I for the inbox (`Alt+i`).
  Option belongs to the terminal: by default the left Option key sends Meta
  (readline's word motion, Claude Code's Option+Enter) and the right one types
  characters (é, ∫); `option_as_alt = "none" | "left" | "right" | "both"`.
* **wrk (Alt)**: the TUI's keys, as on Linux, with Option as Alt (and the
  `[keys.global]` overrides in `settings.toml`). ⌘Q, ⌘H, ⌘M, ⌘C and ⌘V still
  work.

The blur behind see-through panels is drawn by macOS, at the strength of the
**Blur** setting (`blur`, 0–1). Packaging as an `.app` and a DMG is still to
come. Design notes: `docs/gui-macos.md`.

### Window keys and look

Window-only keys (Linux; on a Mac see above): `Ctrl+Shift+C` / `Ctrl+Shift+V` copy and paste, `Ctrl+,`
settings, `Ctrl+=` / `Ctrl+-` / `Ctrl+0` terminal text size, `Shift+PgUp` /
`Shift+PgDn` scroll back. Its look is set in the settings panel and saved to
`~/.config/wrk/gui.toml`: light, dark or the system's appearance, and for each
panel (header and status bar, sidebar, agent terminals, shell, documents,
dialogs) how transparent and how frosted it is. On Linux the blur behind a
see-through panel is your compositor's (KDE, Hyprland, SwayFX); frost is drawn
by wrk and keeps text legible where there is none. In the add-project dialog,
**Browse…** picks the directory in the system's folder chooser (the native one
on macOS; on Linux the xdg-desktop-portal's); ⌘O (`Ctrl+O` in the standard
shortcut scheme) opens it from the keyboard. `wrk-gui <subcommand>` is the wrk CLI,
so hooks installed from either work with both. Design notes: `docs/gui.md`.

## Standalone markdown viewer (`wrk-md`)

For a single document that exercises every feature below — headings, tables,
lists, code blocks, mermaid diagrams, and an inline image — see
[`demo/showcase.md`](demo/showcase.md): `wrk-md demo/showcase.md` (or
`wrk view demo/showcase.md` inside wrk). Rendered in a graphics-capable terminal
(kitty here):

<table>
  <tr>
    <td align="center">
      <img src="docs/images/showcase-diagrams.png" width="420" alt="Mermaid flowchart and sequence diagrams, auto-themed to the terminal"><br>
      <sub>Mermaid diagrams, auto-themed to the terminal</sub>
    </td>
    <td align="center">
      <img src="docs/images/showcase-code.png" width="420" alt="Syntax-highlighted Rust and Python code blocks under a true-size heading"><br>
      <sub>Syntax-highlighted code + a true-size heading</sub>
    </td>
  </tr>
  <tr>
    <td align="center">
      <img src="docs/images/showcase-table.png" width="420" alt="Column-aligned, zebra-striped table"><br>
      <sub>Column-aligned, zebra-striped table</sub>
    </td>
    <td align="center">
      <img src="docs/images/showcase-image.png" width="420" alt="Inline raster image of Ferris, the Rust crab"><br>
      <sub>Inline raster images (Ferris, CC0)</sub>
    </td>
  </tr>
</table>

`wrk-md` renders a markdown file in the terminal — headings, emphasis, lists,
block quotes, and syntax-highlighted code blocks — using the same engine that
backs wrk's in-TUI markdown. Tables are laid out to the display width, wrapping
long cells within their columns (the widest column shrinks first, so short
columns keep their natural width). ```mermaid``` fences render as real diagrams:
[carcimaid] (pure-Rust) turns the mermaid source into SVG, which is drawn like
any other image (see below). This is the `mermaid` feature (on by default,
implies `images`); a diagram carcimaid can't parse falls back to its source with
a note, and building `--no-default-features` shows all diagram fences that way.

Diagrams are drawn on a transparent background and auto-themed to your terminal:
on a dark terminal they use a dark palette (light lines and text) so they stay
legible, on a light terminal the classic light palette. The terminal's
background is detected once at startup (OSC 11); a diagram's own frontmatter
`theme:` still wins. If a diagram is still hard to read — auto-detection guessed
wrong, or its colors don't suit your terminal — press `b` in the viewer to
toggle an opaque white "card" behind it.

Image links (`![](photo.png)`, `![](diagram.svg)`) render as real images in
terminals with a graphics protocol (kitty, sixel, iterm2), falling back to
unicode half-blocks elsewhere; where no image can be drawn they show as a `🖼`
placeholder. SVG is rasterized with [resvg] against a bundled Liberation Sans,
so `<text>` in diagrams renders the same regardless of the fonts installed on
the host. This is the `images` feature (on by default; drop it with
`--no-default-features` to shed the graphics/SVG stack, which also lowers the
build's MSRV back below 1.86). Remote (`http(s)://`) and `data:` links stay
placeholders.

Any inline image (or diagram) can be opened in a fullscreen zoom/pan viewer:
**click it**, or press `Enter` with an image at the top of the view. Inside,
`+`/`-` or the mouse wheel zoom, `h`/`j`/`k`/`l` or the arrows pan, `0` resets to
fit, and `q`/`Esc` returns to the document.

On a graphics terminal, `H1`–`H3` headings render at a true, larger font size
(the same SVG pipeline, in the bundled sans font and the heading color, with the
`#` stripped); a heading wider than the pane scales down to fit. `H4`–`H6` stay
as `#`-prefixed styled text. Turn it off with `heading_images = false` in the
`[markdown]` settings; without a graphics protocol every heading falls back to
text automatically.

[resvg]: https://github.com/linebender/resvg
[carcimaid]: https://github.com/kinyoklion/carcimaid

```sh
wrk-md README.md            # pager (j/k, PgUp/PgDn, g/G, r reload, b diagram bg, Enter/click zoom image, q quit)
wrk-md --no-highlight FILE  # disable code syntax highlighting
wrk-md --print FILE         # plain-text render to stdout (for piping)
wrk-md --print --width 80 F # force a wrap width for --print (else terminal width)
```

## CLI

| | |
|---|---|
| `wrk` | launch the TUI |
| `wrk ls` | list configured projects |
| `wrk add <path> [--name N]` | append to `projects.toml` |
| `wrk rm <name>` | remove from `projects.toml` |
| `wrk view <file>` | open a markdown file — as a tab in the running wrk (from inside a pane), else in the `wrk-md` pager |
| `wrk confirm <question> [line…] [--accept L] [--decline L]` | ask the user a yes/no question in the running wrk (from inside a pane); exits 0 yes, 1 no, 2 no wrk to ask |
| `wrk notify <message> [--error]` | show a message in the running wrk's status bar (from inside a pane) |
| `wrk browse <url>` | open a link in the browser of the machine wrk runs on (from inside a pane; usable as `BROWSER`), forwarding a sign-in callback as below |
| `wrk install-hooks` | install wrk's status hooks + skills for each enabled harness (Claude → `~/.claude`; Kimi → `~/.kimi-code`) |
| `wrk uninstall-hooks` | remove them from every harness |
| `wrk api …` | drive the running wrk from a widget or script: `sessions`, `send`, `focus`, `banner`, `dismiss`, `show`, `hide`, `create` (a plugin's creation form, filled in by the caller), `inbox`, `inbox-dismiss`, `inbox-reply` (see [docs/widgets.md](docs/widgets.md)) |
| `wrk inbox add <title> [--body T \| --body-file F]` / `list` / `resolve <id>…` | from an agent session: post a question to the user's inbox, list this session's open ones, mark some answered (see [Inbox](#inbox)); does nothing outside wrk |

### Letting Claude open files

`wrk install-hooks` also writes a `wrk-view` skill to `~/.claude/skills/` that
teaches Claude to run `wrk view <file>`. When Claude runs it from within a wrk
pane, wrk opens the file as a markdown tab in that project (over a per-instance
Unix socket exported to the pane as `WRK_SOCK`, with `WRK_PROJECT` naming the
project). Ask Claude to "preview the README" and it renders in a tab beside the
conversation. Run the same command in a plain shell and it opens the `wrk-md`
pager instead. Viewing a file that is already open in that project reloads its
tab and shows it, rather than opening a second one. The sidebar lists the
document under the session that opened it.

### Asking before acting

A process in one of wrk's panes can ask the user before doing something on
their behalf: `wrk confirm "Download 3 files?" "report.md  12 KB" --accept
download` shows a prompt, waits, and exits 0 if they press `y` (1 for `n` or
Esc). The prompt names the project it came from. Prompts queue one at a time,
and keys pressed in a prompt's first moments are ignored, so a keystroke meant
for a pane isn't taken as the answer. A requester that gives up (exits, or
closes its connection) withdraws its prompt. `wrk notify <message>` reports
back in the status bar. Plugins speak the same socket protocol directly: a
`{"cmd":"confirm","title":…,"lines":[…]}` line on `WRK_SOCK`, answered with
`{"accepted":true|false}` on the same connection.

### Signing in from a remote session

Signing in with OAuth from a session (Claude Code logging in to an MCP server,
`gh auth login --web`, …) opens a link whose callback is a port on the
session's own `localhost`, where the program waits for the browser to come
back. For a local session that just works. For a session a plugin runs on
another machine, open the link from its pane (a click, or the link picker):
if the plugin supports `forward`, wrk listens on that port on this machine,
carries the browser's callback to the session through the plugin's transport
(`ssh -W`, say), and only then opens the link. The status bar says when the
callback has gone through. A link a session opens itself with
`wrk browse <url>` (or the `browse` line a plugin pushes for one) is handled
the same way. See the plugin author's guide, `crates/plugin/README.md`.

## Keybindings (in the TUI)

**Global (work from any pane, including inside claude/shell):**

| Key | Action |
|---|---|
| `Alt+1` / `Alt+2` / `Alt+3` | focus projects / claude / shell |
| `Alt+0` | toggle sidebar |
| `Alt+t` | toggle split / tabbed layout (persisted per project) |
| `Alt+h` / `Alt+l` | shrink / grow claude pane (split mode) |
| `Alt+[` / `Alt+]` | shrink / grow the projects sidebar (or drag its right edge) |
| `Alt+q` | quit |
| `Alt+u` | open URL picker (scans the focused pane's scrollback) |
| `Alt+s` | enter select mode — drag to highlight, release to copy via OSC 52 |
| `Ctrl+Space` | jump back to projects from any pane |
| `F12` | toggle shell-pane passthrough (persisted per project) |
| `Alt+e` | summon a widget (a picker when you have several), or hide the one on screen |
| `Alt+o` / `Alt+c` | open / clear the notification on the top row (fall through to the pane when there's none) |
| `Alt+p` | send local files into the focused remote tab's or shell's session (a plugin's, with `put`) |
| `Alt+g` | list the pull requests sessions opened (see [Pull requests](#pull-requests)) |
| `Alt+j` | list the files sessions sent you: open, reveal in the file manager, or view one |
| `Alt+i` | the inbox: what sessions need from you (see [Inbox](#inbox)); scoped to the shown session while its strip shows |
| `Alt+k` | list the plugin daemons (running? which pid? started by wrk?) and restart or stop one (see [Session plugins](#session-plugins)) |

**Shell-pane passthrough.** When toggled on, wrk forwards every key (including
`Alt+…` and `Ctrl+Space`) directly to the shell pane's PTY — useful for nested
apps like tmux, zellij, or vim that have their own conflicting shortcuts. Only
the focused shell pane is affected; the claude and projects panes still see
wrk's normal shortcuts. `F12` itself is always intercepted so you can toggle
it back off. The current state is shown as a `[passthru]` chip in the status
bar and persisted per project as `passthrough = true` in `projects.toml`.

**Select mode.** `Alt+s` enters a transient text-selection mode (status bar
shows a `[select]` chip): plain mouse-drag highlights cells in whichever pane
(a claude/shell PTY or a markdown tab) the drag started on — bypassing both PTY
mouse capture and the host terminal's whole-row selection — and releasing the
button copies the selection to your clipboard via OSC 52. In a markdown tab the
selection covers the visible area (scroll first, then drag). The mode auto-exits after the copy;
press `Esc` to cancel without copying. Programs in panes can copy too: what
one writes as OSC 52 (`ESC ]52;c;<base64>`) is passed on the same way, from a
background tab as well as the shown one. OSC 52 must be allowed by your outer
terminal for the clipboard write to land (xterm/Ghostty/kitty/foot allow it
by default; tmux needs `set -g set-clipboard on`).

**On the projects pane:**

| Key | Action |
|---|---|
| `↑` / `↓` (or `j` / `k`) | move selection |
| `Enter` (or double-click) | open the selected project, or the selected session (opening its project if needed) |
| `+` | add a project (modal; a directory that doesn't exist yet is created after you confirm with a second `Enter`) |
| `d` | delete the selected (or selected session's) project (modal). On a project a plugin lists, or one of its tabs, the plugin's own form says what removing it means |
| `u` | unload the selected (or selected session's) project — kill its claude + shell, free the session (modal) |
| `/` | fuzzy filter over projects **and** sessions — a query matches `"<project> <session>"`, so `wrk issues` narrows to one session; `↑`/`↓` move, `Enter` opens, `Esc` clears |
| `m` (or right-click) | the selected row's context menu: open, new session, open a document, unload, remove, and any actions the row's plugin offers |
| `r` | reload `projects.toml` from disk |
| `q` | quit |

**Claude session tabs:**

| Key | Action |
|---|---|
| `Alt+n` | new Claude tab (session picker) — only fires while the claude pane is focused |
| `Alt+m` | open a markdown file as a tab in the primary pane |
| `Alt+w` | close active tab (Claude or markdown; keeps ≥1 Claude tab) |
| `Alt+<` | previous tab |
| `Alt+>` | next tab |

The sidebar lists every tab under its project, so the primary pane shows no tab
strip while the sidebar is visible; hide the sidebar (`Alt+0`) and the strip
returns along the top of the pane.

A markdown tab renders the file with the bundled `wrk-markdown` engine
(headings, lists, tables, syntax-highlighted code, inline images incl. SVG, and
mermaid diagrams auto-themed to the terminal). When focused, scroll with `j`/`k`,
`PgUp`/`PgDn`, `Space`, `g`/`G`, reload from disk with `r`, toggle a diagram's
opaque background with `b`, and open an image in the fullscreen zoom/pan viewer
by clicking it or pressing `Enter`. Open markdown tabs are remembered in
`projects.toml` (`[[project.document]]`), so they reopen with their project on
the next launch; one stays until you close it (`Alt+w`) or its file is gone.
A document a session opened (`wrk view`, or a file it sent) is listed in the
sidebar under that session.

Anywhere else the pane has focus, all keys (including `Tab`) pass through to
the embedded PTY child.

## Configuration

### `~/.config/wrk/projects.toml`

```toml
[[project]]
name = "wrk"
path = "/home/rlamb/projects/wrk"
layout = "split"    # optional, defaults to tabbed
claude_sessions = [
  { name = "main",      session_id = "5d1f9f10-56bc-43f2-9dd5-ca711af4f3f9" },
  { name = "refactor" },   # no session_id → wrk mints a UUID on first run
                           # (claude --session-id …) and persists it
]

[[project]]
name = "notes-app"
path = "/home/rlamb/projects/notes-app"
tags = ["personal"]

[[project]]
name = "my-box"
path = "/home/rlamb/work/my-box"   # local project dir (shell pane, wrk view, review)
plugin = "boxes"                   # sessions come from the "boxes" plugin, not local
[project.plugin_config]            # opaque strings handed to the plugin on every call
box = "i-0abc123"
```

Multiple projects can share the same `path` — they are differentiated by name
and each carries its own `claude_sessions` list. Resumption is keyed on the
recorded `session_id`, so two projects pointing at the same directory each
reopen their own Claude session, never each other's.

Closing every Claude tab leaves `claude_sessions = []`; the next time you open
the project, a fresh new session is spawned (not the one you just closed). Use
`Alt+n` to bring back a previously-used session from the on-disk session list.

The TUI watches this file (notify-rs) and reloads on external edits.

### `~/.config/wrk/settings.toml`

Optional. Lets you override the commands wrk launches per pane.

```toml
# Defaults: claude_command = ["claude"]
# wrk appends --resume <id> per tab; do not add --continue here (it's
# stripped for backwards compat and otherwise unused — resumption is
# always driven by a specific recorded session ID).
claude_command = ["steam-run", "claude"]

# Optional. Defaults to $SHELL, then /bin/bash.
# shell_command = ["zsh"]

# --- Harnesses -------------------------------------------------------------
# A tab runs a coding-agent "harness". Claude is the default and always
# enabled; others are opt-in. `default_harness` picks what new tabs use.
# When more than one harness is enabled, the new-tab picker (Alt+t/…)
# shows a harness selector you cycle with the ← / → keys.
#
# default_harness = "claude"    # "claude" | "kimi"
#
# [harness.kimi]
# enabled = true                # off by default; opt in here
# command = ["steam-run", "kimi"]   # custom launch command (like claude_command)
#
# Kimi note: `install-hooks` installs Kimi's status hooks + skills too, but
# Kimi 2.0.0 does not currently run config.toml hooks, so a Kimi tab resumes
# via `kimi --continue` (its directory's latest session) and the sidebar
# status uses the idle-time heuristic. Point Kimi at your model in
# ~/.kimi-code/config.toml; wrk exports KIMI_DISABLE_TELEMETRY=1 to Kimi panes.

# --- Session plugins -------------------------------------------------------
# Back a project with an external session provider instead of local PTYs (see
# "Session plugins" below). Register one per [plugin.<name>]; projects opt in
# via `plugin = "<name>"`, selectable in the add-project dialog.
# [plugin.boxes]
# command = ["boxctl", "wrk-plugin", "--serve"]   # launched if nothing listens
# # socket = "/run/user/1000/boxes/control.sock"  # default: <runtime>/wrk/plugin/<name>.sock
# startup_timeout = 10   # seconds for a launched daemon to start listening
# request_timeout = 30   # seconds to wait for any reply

# Ask for confirmation before quitting the app. Defaults to true; set
# false to quit immediately.
# confirm_quit = true

# On launch, offer to install wrk's agent hooks and skills when they're missing
# or out of date (e.g. after upgrading wrk). Defaults to true; set false to
# never be asked. `wrk install-hooks` still installs them on demand.
# offer_hook_install = true

# Optional theme overrides. Each value accepts a hex color (#rrggbb or
# #rgb) or one of the standard ratatui color names (case-insensitive:
# black, red, green, yellow, blue, magenta, cyan, white, gray, darkgray,
# lightred, lightgreen, lightyellow, lightblue, lightmagenta, lightcyan,
# reset). Anything you don't set keeps wrk's built-in default.
[theme]
border_focused    = "#5fafff"   # focused pane border
border_unfocused  = "darkgray"  # unfocused pane border
accent            = "#5fafff"   # active markers, tab + selection bg, status chip bg
accent_fg         = "black"     # text drawn on top of `accent`
hint              = "darkgray"  # hint/placeholder text
info              = "gray"      # subtle info text inside modals
error             = "#ff5f5f"   # error messages, danger borders
status_waiting    = "#5faf87"   # sidebar/tab dot: claude has finished (Stop)
status_busy       = "#d7af00"   # sidebar/tab dot: claude is processing
status_attention  = "#ff5f5f"   # sidebar/tab dot: claude needs attention
focus_indicator   = "yellow"    # `[focus]` label in the status bar
rounded           = true        # rounded box corners; false for square ones

# Optional colors for the markdown viewer (Alt+m tabs and `wrk-md`).
# Same color syntax as [theme]; anything unset keeps the built-in default.
[markdown]
heading  = "cyan"       # heading text (all levels)
code     = "#d7d7af"    # inline code + code-block fallback text
code_bg  = "#262626"    # background behind code (unset = transparent)
link     = "blue"       # link text
quote    = "green"      # block-quote text + gutter
rule     = "darkgray"   # thematic-break rules + table borders
marker   = "yellow"     # list bullets/ordinals + task markers
faint    = "darkgray"   # image placeholders, diagram hints
table_row_bg     = "reset"     # even table body rows (unset = inherit surface)
table_row_alt_bg = "#262626"   # odd table body rows — the alternating stripe
heading_images = true          # render H1–H3 at true font size (false = # text)

# Optional shortcut overrides. Anything you don't set keeps the
# default. Modifiers: Ctrl, Alt, Shift, Super (case-insensitive).
# Keys: a single char, F1–F24, or a named key (Space, Enter, Tab,
# Esc, Backspace, Delete, Insert, Up/Down/Left/Right, Home, End,
# PageUp, PageDown). Use `Shift+a` for `A`; for symbols, use the
# shifted character directly (e.g. `Alt+<`, not `Alt+Shift+,`).
# Status-bar hints update automatically to reflect overrides.
[keys.global]
quit                     = "Alt+q"
focus_projects           = "Alt+1"
focus_claude             = "Alt+2"
focus_shell              = "Alt+3"
toggle_sidebar           = "Alt+0"
shrink_claude            = "Alt+h"
grow_claude              = "Alt+l"
shrink_sidebar           = "Alt+["
grow_sidebar             = "Alt+]"
toggle_layout            = "Alt+t"
new_claude_tab           = "Alt+n"   # only fires while the claude pane is focused
close_claude_tab         = "Alt+w"
prev_claude_tab          = "Alt+<"
next_claude_tab          = "Alt+>"
open_markdown            = "Alt+m"
leader_focus_projects    = "Ctrl+Space"
toggle_shell_passthrough = "F12"
open_link_picker         = "Alt+u"
enter_select_mode        = "Alt+s"
dump_grid                = "Alt+x"   # diagnostic: dump the focused PTY grid
widgets                  = "Alt+e"   # summon / hide a widget
open_notification        = "Alt+o"
clear_notification       = "Alt+c"
send_files               = "Alt+p"   # send local files to a remote session
pull_requests            = "Alt+g"   # the pull requests sessions opened
received_files           = "Alt+j"   # the files sessions sent you
inbox                    = "Alt+i"   # what sessions need from you
plugins                  = "Alt+k"   # the plugin daemons: restart or stop one

# Pull requests sessions open (see "Pull requests").
[prs]
enabled = true   # record and show them
poll    = "5m"   # how often open PRs' status is asked of `gh`
keep    = "90d"  # how long a merged or closed PR is kept (s, m, h, d, w)

# The inbox (see "Inbox").
[inbox]
enabled     = true   # take and show items
permissions = true   # a permission prompt makes an item
banner      = true   # a new batch of items posts a notification banner
keep        = "30d"  # how long dismissed items are kept
arm_for     = "30m"  # how long an item you jumped from waits for your answer

# Notification banners as desktop notifications too, while wrk isn't focused
# (see docs/widgets.md). The TUI needs a terminal that reports focus.
[notifications]
desktop  = true
terminal = "auto"  # the TUI's sequence: "auto", "osc9", "osc777" or "kitty"

# Files sent from plugin sessions are saved in <dir>/<project>/ (a listed
# project's is <dir>/<plugin>/<id>/). One sent again replaces the earlier copy.
[transfer]
dir = "~/Downloads/wrk"

# Widgets: terminal programs summoned into a floating overlay (docs/widgets.md).
[widget.prs]
command = ["/path/to/examples/widgets/github-prs.sh"]
title   = "Pull requests"
key     = "Alt+y"        # optional direct key (not one of the global keys above)
# scope = "global"       # default "project": one per project, run in its dir
# autostart = true       # global widgets: start hidden at launch
```

### Status hooks (`wrk install-hooks`)

Adds hook entries to `~/.claude/settings.json` — `UserPromptSubmit` (busy),
`Stop` (stopped), `Notification` (waiting on you), plus `PreToolUse`/`Task` and
`SubagentStop` to track sub-agents, and `PostToolUse`/`Bash` to record the pull
requests a session opens — that run `wrk hook <kind>`. That command
pushes the state to the running wrk over its Unix socket (`WRK_SOCK`), tagged
with the tab id (`WRK_TAB`); there are no status files and no polling. The hook
commands are gated on `[ -n "$WRK_SOCK" ]` and only fire for sessions launched by
wrk — other sessions are unaffected. Re-run `install-hooks` to pick up updates
(it also upgrades older file-based installs in place); `uninstall-hooks` removes
only the wrk-installed entries.

When the Kimi harness is enabled, `install-hooks` also writes the equivalent
`[[hooks]]` into `~/.kimi-code/config.toml` (merged in place, preserving your
provider config) and Kimi skills into `~/.kimi-code/skills/`. Note that Kimi
2.0.0 does not yet run those config hooks, so Kimi tabs currently fall back to
the idle-time status heuristic; the entries are installed and ready for when a
future Kimi build honors them.

`install-hooks` also installs four **skills** into `~/.claude/skills/`:
`wrk-view` (open a file), `wrk-inbox` (post questions to the inbox), and
`start-local-review` / `end-local-review` (the code review below).

### Pull requests

`wrk hook pr` (the `PostToolUse`/`Bash` hook) records a pull request when the
command ran `gh pr create` and printed a `https://github.com/<owner>/<repo>/pull/<n>`
URL; anything else, `gh pr view` included, is ignored, and the hook never prints
or fails. wrk records it against the tab's project and session in
`$XDG_STATE_HOME/wrk/prs.json` (default `~/.local/state/wrk/prs.json`, written
atomically; it isn't meant to be edited) and asks `gh pr view` for its title,
state, checks and review: at once, then every `[prs] poll` (5 minutes). Merged
and closed PRs aren't asked about again, and are removed once they've been
finished for `[prs] keep` (90 days). If `gh` is missing or fails, the PRs stay
as recorded and the list shows why. Only github.com is recognized.

**`Alt+g`** opens the list:

| Key | Action |
|---|---|
| `↑` / `↓` (or `j` / `k`) | move |
| `Enter` (or `o`) | open the PR in the browser (`xdg-open`) |
| `s` | show the session that opened it (its project, if the session has closed) |
| `y` | copy its URL (OSC 52) |
| `r` | poll every open PR now |
| `m` | show merged and closed PRs that finished more than a week ago (hidden by default) |
| `/` | filter by repo, number, title, project or session; `Enter` keeps it, `Esc` clears it |
| `Esc` / `q` | close |

A session plugin that advertises `prs` reports its own sessions' PRs (asked
alongside its project listing, held in memory, and not polled by wrk), and
they're listed and marked exactly like local ones. Set `[prs] enabled = false`
to turn all of this off.

### Inbox

When an agent stops needing something from you, the `wrk-inbox` skill has it
write its questions in the session as usual and then post **one item per
question** with `wrk inbox add "<title>" --body "<detail>"`. When you reply,
it runs `wrk inbox list` and `wrk inbox resolve <id>…` for the ones you
answered, and repeats any still open at the end of its next reply. A
permission prompt (the `Notification` hook) makes an item too, which clears
itself on the session's next status report. A new batch posts one
notification banner ("main: 3 questions"), taken down once its items are
closed.

**`Alt+i`** opens the list: permission prompts first, then each session with
open items under its own heading, and the selected item's text below. While
the shown agent tab has open items, they're listed in its pane's top border
(a bar above it in `wrk-gui`); `Alt+i` there, or a click on them, opens the
list scoped to that session.

| Key | Action |
|---|---|
| `↑` / `↓` (or `j` / `k`) | move |
| `Enter` (or `o`) | jump to the item's session. Your next prompt to it (within `[inbox] arm_for`, 30 minutes) closes that item as answered; the others stay open |
| `r` | reply: typed into the session and sent, closing the item. A session that isn't running is opened, and the reply is sent once its agent is ready |
| `d` | dismiss (restore, in the dismissed view); on a session heading, press twice to dismiss its open items |
| `p` / `s` | show only this item's project / session; again to show all |
| `a` | show dismissed items too, with how they were closed |
| `/` | filter by text; `Enter` keeps it, `Esc` clears it |
| `PgUp` / `PgDn` | scroll the item's text |
| `Esc` / `q` | close |

The inbox lives in `$XDG_STATE_HOME/wrk/inbox.json` (default
`~/.local/state/wrk/inbox.json`). `wrk` and `wrk-gui` can run at once: each
change is applied under a lock to a fresh read of the file, and each instance
picks up the other's changes within a second. Dismissed items are removed
after `[inbox] keep` (30 days). Agents in a plugin's sessions post the same
`inbox_add` line through the plugin; see `docs/inbox.md`.

### Session plugins

By default a project's tabs are local processes wrk spawns itself (the harness
PTYs above). A project can instead be backed by a **session plugin**: an external
process you write that tells wrk what command to run for each session. The
command is the transport — `ssh -t <box> …`, your own client, a container exec —
so wrk reuses its whole terminal stack (grid, resize, scrollback, status) over
whatever the plugin returns. This is how you map a wrk project onto, say, an
EC2 "box" that your own service provisions; wrk never needs to know how the box
is made.

Register a plugin in `settings.toml` and pick it in the **add-project** dialog
(a `provider` row appears with ←/→ once at least one plugin is configured), or
set `plugin = "<name>"` on a project in `projects.toml` by hand:

```toml
[plugin.boxes]
# Command that starts the plugin daemon, run only if nothing is already
# listening. wrk exports WRK_PLUGIN_SOCK=<socket> into it. Optional — omit it
# if you start the daemon yourself.
command = ["boxctl", "wrk-plugin", "--serve"]
# Explicit control socket. Optional; defaults to
# $XDG_RUNTIME_DIR/wrk/plugin/<name>.sock (the path exported as WRK_PLUGIN_SOCK).
# socket = "/run/user/1000/boxes/control.sock"
startup_timeout = 10   # seconds for a launched daemon to start listening
request_timeout = 30   # seconds to wait for any reply
```

**wrk never waits on a plugin.** Every plugin request runs off the UI thread: a
plugin tab shows *connecting…* and its pane appears when the plugin answers. If
the plugin can't be reached, the pane says why — e.g. *the process exited (exit
status: 127) before listening: env: 'python3': No such file or directory*. A
launch that dies is reported at once (not after `startup_timeout`), and the
daemon's stdout/stderr are kept in `$XDG_RUNTIME_DIR/wrk/plugin/<name>.log`. wrk
launches a plugin it finds down, **relaunches one that dies** on the next action
that needs it, and never stops a daemon on exit (it may be a shared service).

**Restarting a plugin.** **`Alt+k`** (⇧⌘I in the desktop window's Mac scheme) lists every configured plugin's daemon:
whether something listens on its socket, as which process, whether this wrk
started it, and where its log is. `Enter` (or `r`) restarts the selected one —
to pick up a newer build, say — and `s` stops it; `l` opens its log. Stopping
sends `SIGTERM` to the process listening on the socket (and to its process
group when it leads one, as a daemon wrk launched does), then `SIGKILL` after 5
seconds; a restart then launches `command` again, so a plugin without one can
be stopped but not restarted. Panes already running keep their processes. A
stopped plugin is started again by the next thing that needs it. "Restart
plugin" is also in the context menu of a plugin's sidebar heading and of a
plugin-backed project.

**Plugins that list their own projects.** A plugin with the `projects`
capability gets a group of its own in the sidebar, beneath a `local` heading
for the projects in `projects.toml`. Its projects (remote boxes, say) and their
sessions come from its listing (`list_projects`, asked at startup, every 20 s,
and on `r`), not from `projects.toml`, and are never written there. Opening one
attaches only the tab on screen (others attach when you show them), and its
shell follows the shown tab. `Alt+w` on such a tab only detaches it: the session
keeps running wherever the plugin keeps it. A plugin advertising `close_listed`
ends the session instead: the tab closes and the plugin is sent `close`. With
`create`, `+` in the group (or `Enter` on its heading, or `Alt+n` in one of its
projects) opens a form the plugin describes (text and select fields, some shown
only for certain choices), and what it creates opens once a listing includes it.

**Protocol.** wrk is the client; the plugin listens on the socket. Each request
is one line of JSON in, one line out, then the connection closes. Methods:

| method          | request fields                                                                  | reply |
|-----------------|---------------------------------------------------------------------------------|-------|
| `hello`         | —                                                                               | `{name, version, capabilities:{list,shell,status,close,projects,create,remove,close_listed,close_form,fetch,put}}` |
| `list_sessions` | `project`                                                                       | `{sessions:[{id, name?, state?}]}` (needs `list` cap) |
| `attach`        | `project, session_id?, kind:"agent"\|"shell", fresh, name, wrk_sock?, wrk_tab?` | `{command:[…], env?:{…}, cwd?, session_id?}` |
| `close`         | `project, session_id`                                                           | ignored (needs `close`, or `close_listed` for a listed tab; best-effort), except a confirmed one (`values` present), whose error is shown |
| `close_form`    | `project, session_id`                                                           | a form, as `remove_form`'s; Enter then sends `close` with `values` (needs `close_form` and `close_listed`) |
| `list_projects` | —                                                                               | `{group?, projects:[{id, name, state?, config?, sessions:[{id, name?, status?}]}]}` (needs `projects` cap) |
| `create_form`   | `project?`                                                                      | `{title, description?, fields:[{id, label, kind:"text"\|"select", options?, default?, required?, show_if?}], submit?}` (needs `create` cap) |
| `create`        | `project?, values:{field id: value}`                                            | `{project?, session?, message?}` (needs `create` cap) |
| `remove_form`   | `project, session_id?`                                                          | a form, as `create_form`'s, with `description?` (needs `remove` cap) |
| `remove`        | `project, session_id?, values:{field id: value}`                                | `{message?}` (needs `remove` cap) |
| `fetch`         | `project, session_id?, offer, file`                                             | `{command:[…], env?}`: writes the file to stdout (needs `fetch` cap) |
| `put`           | `project, session_id?, name, size`                                              | `{command:[…], env?}`: reads the file on stdin, prints where it went (needs `put` cap) |

`project` is `{name, path, config}` (config = the project's `plugin_config`).
Replies carry `"ok": true`; reply `{"ok": false, "error": "…"}` to report a
failure, which wrk shows in the tab. Only `attach` is required: a plugin that
implements nothing else still works, offering just "New session", an agent
command, and a local shell. `attach` with `session_id: null` + `fresh: true` means
"create"; return the id you assigned as `session_id` and wrk records it and sends
it back next time, so reopening the project resumes it. A `shell` attach may
return an empty `command` to let wrk fall back to the local shell.

The wire types (and wrk's client/launcher) are the `wrk-plugin` crate
(`crates/plugin`), so a plugin written in Rust can depend on it and agree with
wrk on the schema by construction.

**Writing a plugin?** Read the author's guide,
[`crates/plugin/README.md`](crates/plugin/README.md). It is written so a coding
agent can follow it too, and covers the full request and reply reference, what
wrk sends for each user action, a complete compiled skeleton, status pushing,
pitfalls, and how to test a plugin the way wrk launches it.

**Status.** wrk exports `WRK_SOCK`, `WRK_TAB` and `WRK_BIN` into every command a
plugin returns, so an agent that can reach wrk (one running on this machine)
reports status through its own wrk hooks exactly as in an internal project —
the plugin needn't do anything. For agents that *can't* reach wrk (a remote box),
the plugin pushes status itself: declare the `status` capability and each agent
`attach` carries `wrk_sock` (wrk's socket) and `wrk_tab` (the tab's id); connect
to `wrk_sock` and send the same line `wrk hook` sends —
`{"cmd":"status","tab":"<wrk_tab>","kind":"busy"|"stopped"|"waiting"}`. Omit
`session_id` from these unless the session really changed. If your daemon can
restart while wrk runs, keep each session's `wrk_sock`/`wrk_tab` somewhere that
survives it. Without either path a tab falls back to the idle-time heuristic.

**Files.** Moving files is the plugin's transport too: `fetch` and `put` name a
local command that carries one file's bytes (on stdout for `fetch`, on stdin for
`put`), and wrk decides where they land. For a session to *send* files, declare
`fetch`: agent `attach`es carry `wrk_sock`/`wrk_tab` (as with `status`), and the
plugin pushes an offer line —
`{"cmd":"offer","tab":"<wrk_tab>","offer":"<id>","files":[{"name":"report.md","size":1234,"open":true}]}`.
wrk refuses names that aren't plain relative paths, shows the files and their
sizes, and when the user accepts sends a `fetch` per file and writes its output
to `<transfer dir>/<project>/<name>`, failing a file whose size differs from the
offer. Files marked `open` that are text open as markdown tabs. With `put`, files
dropped on (or pasted as paths into) one of the plugin's panes ask "send?"
(`n` pastes the text as before), and `Alt+p` picks files by path; each goes
through a `put` command, and the paths its last output lines name are typed
into the pane. A transfer that moves nothing for 60 s is stopped.

**Reference plugin.** `wrk-claude-plugin` (`crates/claude-plugin`, built with the
workspace) externalizes wrk's own Claude support: it lists the project's on-disk
Claude sessions, starts `claude --session-id <uuid> --name <tab>` or reopens with
`claude --resume <id>`, and serves your `$SHELL`. Its arguments are the Claude
command:

```toml
[plugin.claude-ext]
command = ["/path/to/wrk/target/release/wrk-claude-plugin", "claude"]
```

With `--relay-status` first it instead simulates a remote box: it advertises
`status`, routes the agent's hooks through itself, and pushes them to wrk — an
end-to-end exercise of plugin-pushed status. (As on a real remote box, `wrk
review end` isn't available to agents in that mode.)

### Code review

A GitHub-style diff review, right in wrk. Ask Claude to review your changes (or
type `/start-local-review`): it inspects the repo, picks what to compare
(uncommitted vs `HEAD`, or your branch's commits vs its base, or a target you
name), and opens a **full-screen review**:

- a **file list** of everything changed (add / modify / delete / rename), and
- a **side-by-side diff** of the selected file, with unchanged regions collapsed
  to `⋯ N unchanged lines ⋯` (press `Enter` to reveal one, `e` / `o` to
  expand / collapse all).

Navigate with `Tab` / arrows / `j`/`k`; press `c` on any line to **comment** on
the before or after side (`h`/`l` picks the side), `D` to delete a comment, `q`
to close. The mouse works too: click a file to select it, click a diff line to
move there (the half you click picks the before/after side), click a
`⋯ N unchanged lines ⋯` separator to reveal it, and the wheel scrolls whichever
pane is under the pointer (Shift+wheel pans long lines). When you're done, run
`/end-local-review` — your comments are handed
back to the Claude session that opened the review (file, line, side, and the
quoted line) for it to act on.

Manually, the same is available as `wrk review start [<rev>|<a>..<b>]` and
`wrk review end` (run from inside a wrk pane). The review targets the git
repository enclosing the directory you run it from — so a worktree nested inside
a non-git project directory works. Diffing shells out to `git`.

## License

MIT — see [LICENSE](LICENSE).

`wrk-markdown` bundles the Liberation Sans fonts (used to rasterize SVG text
with the `images` feature), which are licensed under the SIL Open Font License
1.1 — see [crates/markdown/assets/fonts/LICENSE](crates/markdown/assets/fonts/LICENSE).
The OFL covers only those font files; it does not affect wrk's MIT license.
