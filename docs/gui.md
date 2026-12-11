# wrk-gui: design

`wrk-gui` is a desktop window for wrk. It runs the same projects, agent
sessions, shells, plugins, pull requests, reviews, widgets and IPC socket as the
TUI, and draws them with [GPUI](https://crates.io/crates/gpui). The TUI stays
the primary, fully supported frontend; the GUI is a second one over the same
core.

## Principles

1. **One core, two frontends.** Behaviour lives in the `wrk` library
   (`App`: projects, tabs, PTYs, plugins, listings, PRs, reviews, prompts,
   widgets, notifications, the socket). The GUI never reimplements it. It
   converts window input into the same calls the TUI makes, and reads the same
   state to draw. A feature added to the core shows up in both, and a fix to
   plugin handling fixes both.
2. **Keyboard parity first.** Every TUI shortcut (`Alt+…`, `Ctrl+Space`,
   modal keys, review keys, the sidebar filter) works unchanged in the GUI,
   because keystrokes are translated to the TUI's key events and routed through
   the same handler. The GUI adds mouse and window affordances on top.
3. **Native where a window is better.** Terminals are painted cell by cell
   on a GPU grid. Markdown is typeset with real heading sizes and proportional
   text. Images and Mermaid diagrams are real images. Text is selected with
   the mouse. Panes are resized by dragging, and files are dropped on a pane to
   send them.
4. **The same look as crabcalc.** It uses the same fonts, tokens, glass and
   controls. wrk-gui should read as a sibling of the calculator.

## Architecture

```
wrk (lib)  ── App, store, settings, plugin host, remote listings, PRs,
   │           review diff, transfer, IPC, status hooks, widgets
   │
   ├── wrk (bin)      TUI: ratatui draw + crossterm input  (src/main.rs → run_cli)
   └── wrk-gui (bin)  GUI: GPUI draw + window input        (crates/gui)
                          └── frontend seam: wrk::frontend
```

* The root package is a library plus a thin `wrk` binary (`src/main.rs` calls
  `wrk::run_cli()`). The modules are public so the GUI crate can read the
  state. `wrk::frontend` is the narrow seam that a non-terminal frontend
  drives:
  * `Runtime::start`: socket, stale-artifact sweep, the `projects.toml`
    watcher, widget autostart.
  * `Runtime::tick`: everything the TUI's event loop does between frames.
  * The input entry points: key, paste, open a sidebar row, focus, close a tab,
    and so on.
  * A clipboard sink, so a copy in the core reaches the window's clipboard
    rather than OSC 52 on stdout.
* `wrk-gui` with no arguments opens the window. With a subcommand it is the
  `wrk` CLI (`run_cli_with`). Panes it hosts get `WRK_BIN=<wrk-gui>`, and the
  installed hooks run `"$WRK_BIN" hook …` against whichever frontend launched
  them. Hooks, skills, `wrk view`, `wrk review`, `wrk confirm`, `wrk notify`
  and `wrk api` therefore work in both frontends unchanged.
* **The shell's environment.** Started from a desktop menu or launcher
  (stdout isn't a terminal), the window has the graphical session's
  environment. That often lacks what shell startup files add, such as
  `~/.local/bin`, where Claude Code's native installer puts `claude`, and
  every agent, shell and plugin inherits it. So before anything else,
  `shell_env` runs `$SHELL` as an interactive login shell, which runs
  `wrk-gui` again with `WRK_GUI_PRINT_ENV` set; that copy prints its
  environment between two markers and exits, and the window adopts it, as VS
  Code and Zed do. The shell gets 5 s. On any failure the window keeps the
  environment it was started with and says why on stderr.
* **Geometry.** The core sizes PTYs in cells. The GUI measures each terminal
  element when it paints, converts pixels to rows × columns with the
  terminal font's cell size, and resizes that pane on the next tick. The
  core's `body` rect (used for first spawns) is the window size in cells.
* **Repaint.** A 16 ms timer runs `Runtime::tick`. It repaints when a visible
  terminal produced output (a per-pane output generation counter), when the
  tick handled an event, and four times a second regardless, so status dots
  and timers age.
* **No networking in the window.** As in crabcalc, gpui's HTTP client is
  replaced through `[patch.crates-io]` with a stand-in that has gpui's types
  and no way to make a request.
* **Mermaid** goes through `wrk_markdown::CarcimaidBackend` (carcimaid, as
  the TUI does). Its SVG is rasterized by wrk-markdown's resvg pipeline, which
  uses the bundled font, so diagram text never depends on host fonts.

## Visual language

crabcalc is a slab of frosted glass: smoke in the dark, frost in the light,
with translucency used to show hierarchy. wrk-gui keeps that and maps it onto
wrk's surfaces:

| crabcalc | wrk-gui | Role |
| --- | --- | --- |
| display (clearest pane) | **terminals** (agent, shell, widget) | the work itself; text over glass |
| keypad surface | **chrome** (header, sidebar, status bar) | denser glass that frames the work |
| paper tape | **documents** (markdown, review, PR list) | paper: opaque-ish, ink on it |
| popover | **dialogs** (pickers, forms, prompts, settings) | solid, a soft drop shadow |

* **Type.** UI text is Atkinson Calc, and terminals use Atkinson Calc Mono,
  both from crabcalc (modified Atkinson Hyperlegible, OFL). Documents use
  Atkinson Calc for prose and the mono for code. The terminal font family and
  size are settings.
* **Colour.** The neutrals are crabcalc's: smoke `#15191E` and text `#F2F2EE`
  in the dark, frost `#E6EAEE` and text `#16181B` in the light, with white or
  black hairlines at 7%. crabcalc's only colours are the two inks of an
  adding-machine ribbon, red and amber. wrk-gui adds a third ink, sage, for
  "ready":
  * **red**: needs you (a permission prompt, failing checks, errors)
  * **amber**: working (busy agents, pending checks)
  * **sage**: ready (stopped or idle agents, passing checks, merged)

  Status dots, PR markers and the status bar use only these inks.
* **Controls.** Segmented controls, switches, 32 px icon buttons with 8 px
  radius, round window buttons, and popovers with a 14 px radius and a soft
  shadow. All are crabcalc's, at the same sizes.
* **Terminal palette.** Two 16-colour ANSI palettes are tuned to sit on smoke
  and on frost. The terminal's default background is transparent, so the pane's
  glass shows through. Programs that paint their own background (a TUI in the
  shell, Claude's diff blocks) still get solid cells.

## Glass: per-panel transparency and frost

Each panel has two settings, from 0 to 100%:

* **Transparency**: how much of the desktop shows through the panel.
* **Frost**: how milky the glass is. Frost brightens (light mode) or lifts
  (dark mode) the panel's tint toward a veil colour and adds diffusion: the more
  frost, the less detail comes through at the same transparency.

The panels are **Chrome** (header and status bar), **Sidebar**, **Agent**
(agent terminals), **Shell**, **Documents** (markdown, review) and
**Dialogs**.

On Linux the window asks the compositor to blur behind it
(`WindowBackgroundAppearance::Blurred`) whenever any panel is see-through, and
becomes opaque when none is. On macOS the window is transparent and wrk sets
the blur itself, so its strength is a setting (**Blur**, `blur` in
`gui.toml`; see `docs/gui-macos.md`). **On Linux the blur radius belongs to
the compositor:**
KDE does it through its blur protocol, SwayFX and Hyprland through their own
settings. Per-panel frost is therefore the app's diffusion veil on top of that
one blur. Where the compositor has no blur, see-through panels are plain
translucent glass. Text contrast is protected the same way crabcalc protects
it: the more see-through a panel is, the more its veil keeps text off the
backdrop.

### Scrolling

Scrolling is the same everywhere in the window: terminals, documents, the
sidebar, the review and dialogs (`crates/gui/src/scroll.rs`). A mouse wheel
and a trackpad are told apart and have their own speeds under **Scrolling** in
Settings (`wheel_scroll` and `trackpad_scroll` in `gui.toml`, default `1`;
Slower/Faster step 0.25–10):

* **Wheel**: a notch scrolls three lines at 1×. Linux and Windows already send
  a notch as three lines. A Mac sends a plain wheel as a fraction of a line
  that grows with acceleration, and a smooth-scrolling mouse, or any wheel
  over Screen Sharing or VNC, as precise pixels with no gesture phase, often
  one pixel a notch. So on a Mac a phaseless event that comes after a pause
  (`TURN_GAP`, 20 ms; a smooth wheel reports at 60 Hz or faster) counts as at
  least a notch (one per 10 px), and the rest of a quick stream (a smooth
  wheel) scrolls by its pixels.
* **Trackpad** (and Magic Mouse): pixels 1:1 at 1×, so the content follows
  the fingers and the momentum after them, as in native apps (measured
  against TextEdit). On a Mac it is recognised by its gesture or momentum
  phase, which gpui's event leaves out, so `macos::scroll_source` reads it
  from the current `NSEvent`; on Linux, by its pixel deltas.

`scroll::wheel` applies this to an event. Terminals and the image viewer read
the wheel through it; gpui's own scroll containers scroll by the raw event, so
each of ours is topped up to the evened-out amount
(`EvenScroll::even_scroll_y`, `scroll::even_out`), and a new one should use
them rather than plain `overflow_y_scroll`.

Presets: *Solid* (everything opaque), *Glass* (crabcalc's defaults: chrome
82% solid, terminals clearer, documents almost paper) and *Clear*.

## Appearance

*System* (default), *Light* or *Dark*. System follows the desktop's
colour-scheme preference live (`observe_window_appearance`). Diagrams in
documents follow the resolved appearance, so carcimaid's dark palette is used
on smoke.

## Layout

```
┌──────────────────────────────────────────────────────────────────────────┐
│  wrk   ▸ crabcalc · main          [Split|Tabs]  ⇡3  ⚙   │  –  ▢  ✕      │ header, 44px, drag to move
├────────────────┬─────────────────────────────────────────────────────────┤
│ ⌕ Filter       │  ● main   ● review   ▤ README.md   +                    │ tab chips
│                │ ┌───────────────────────────────┬─────────────────────┐ │
│ ● crabcalc     │ │ agent terminal                 │ shell               │ │
│    ● main   ⇡  │ │                                │                     │ │
│    ● review    │ │                                │                     │ │
│ ● wrk          │ │                                │                     │ │
│ ○ behold       │ │                                │                     │ │
│ EC2 boxes  +   │ │                                │                     │ │
│ ○ build-01     │ └───────────────────────────────┴─────────────────────┘ │
├────────────────┴─────────────────────────────────────────────────────────┤
│ crabcalc · agent · 3 sessions        Alt+n new tab · Alt+g PRs · …      │ status bar, 28px
└──────────────────────────────────────────────────────────────────────────┘
```

* **Header.** The title area shows the project and shown tab. On the right
  are the layout segmented control (Split | Tabs), the PR button (with the
  count of open PRs, inked by the most urgent), settings, and the window
  buttons when the app draws its own frame. The header is the window's drag
  handle, and a double-click maximizes.
* **Sidebar.** This is the TUI's tree: group headings, projects, and their
  sessions beneath with status dots, ▤ for documents, and ⇡ for PRs. A click
  selects, a double-click (or Enter) opens, and a right-click opens the row's
  context menu (see Input). The filter field is the TUI's `/` filter, with
  Ctrl/Cmd+A, copy and paste; clicking off it parks the query (still applied,
  keys back to the list) and × clears it. The `+` beside it, and the one on the
  `local` heading, add a project; a plugin heading's `+` opens its create form.
  A session row of an open project shows × while hovered, which closes that
  tab. The right edge drags to resize, and `Alt+b` hides the sidebar.
* **Tab chips.** The shown project's tabs with their status dots. Click a chip
  to switch, click its × (always on the shown chip, on hover for the rest) or
  middle-click to close, or click `+` for a new tab (the TUI's
  picker). The chips are always visible in the GUI, since there is room.
* **Panes.** In Split, the agent and shell sit side by side with a draggable
  divider. In Tabs, one pane fills the area and `Alt+Tab` / the segmented
  control switches. The focused pane has a brighter hairline edge. Placeholders
  (attaching…, failed, exited with its last screen) are centred captions on
  the glass.
* **Status bar.** Shows errors (red), info, and the TUI's context-aware hint
  tiers.
* **Overlays.** Notification banners slide in under the header (click to open,
  × to clear). Dialogs are crabcalc popovers centred over a scrim. The review
  is a full-window document. Widgets float over the window, centred at 4/5 of
  its size, as in the TUI. The image viewer fills the window, with wheel zoom
  and drag to pan.

## Input

* **Keyboard.** Keystrokes are translated to the TUI's key events and handled
  by the core, so every binding in `[keys.global]`, every modal, the review and
  the filter behave as in the TUI. Keys that reach a pane are encoded by the
  core (`key_to_bytes`, including DECCKM).
* GUI-only keys, which never collide with the TUI's `Alt+` set (on macOS the
  default *Mac* scheme replaces them, and moves wrk's own commands onto ⌘ and
  the menu bar: see `docs/gui-macos.md`):

  | Keys | Action |
  | --- | --- |
  | `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy the selection / paste into the focused pane |
  | `Ctrl+,` | Settings |
  | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Terminal font larger / smaller / reset |
  | `Shift+PageUp/PageDown` | Scroll a terminal's scrollback |

* **Mouse.**
  * Click a pane to focus it.
  * Drag in a terminal to select (double-click selects a word, triple-click a
    line). Releasing copies to the primary selection (X11 and Wayland; macOS
    has none), and `Ctrl+Shift+C` (`⌘C` on a Mac) copies to the clipboard.
  * The wheel scrolls scrollback, or goes to the program when it asked for
    mouse reporting, in which case clicks and drags are forwarded too.
    `Shift` overrides and selects.
  * `Ctrl+click` (`⌘+click` on macOS) opens a URL. Holding the modifier
    over one underlines it and shows the pointing hand.
  * **Right-click** (or `Ctrl+click` on macOS) opens a context menu for
    what's under the pointer, as a popover there (↑/↓ and Enter work too; Esc
    or a click outside closes it).
    The menus are the core's (`wrk::menu`), so the TUI has the same ones on
    its sidebar (right-click, or `m`):
    * a group heading: add a project, or create in a plugin's group; refresh
    * a project: open, new session, open a document, unload, remove
    * a session row or tab chip: show, new session, close, remove
    * a terminal: Copy and Paste, then new session, close tab, open a
      document or a link, send files (plugin panes), layout, passthrough
      (shell), pull requests. A program that asked for mouse reports gets the
      right-click instead; `Shift`+right-click still opens the menu.
    * a document: full width / page width, open a document or link, layout,
      pull requests

    A listing plugin with the `actions` capability adds its own items to its
    group, projects and sessions ("New VM", "Restart", "New session on this
    box"), run with an optional form (see the plugin guide).
  * In a document, the wheel scrolls, a click on an image opens the viewer, and
    a click on a link opens it. A link under the pointer is underlined. `w`
    switches documents between a page-like column and the pane's full width
    (`document_full_width` in `gui.toml`).
  * Tables are laid out from their content (`document.rs`, `column_widths`):
    each column as wide as its longest cell when the table fits; else the
    long columns wrap, never narrower than their longest word; and when even
    that doesn't fit, the table keeps readable columns and scrolls sideways as
    a whole (Shift+wheel or a sideways swipe; the plain wheel scrolls the
    page).
* **Drag and drop.** Dropping files on a plugin pane offers to send them, as a
  dropped-path paste does in the TUI. Dropping a `.md` file anywhere else opens
  it as a document tab.

## Settings

The GUI-only settings live in `~/.config/wrk/gui.toml`, which the window
writes. Everything else stays in `settings.toml` and `projects.toml`, shared
with the TUI and read the same way. The GUI never rewrites `settings.toml`, so
comments there survive.

```toml
appearance = "system"        # system | light | dark
terminal_font = "Atkinson Calc Mono"
terminal_font_size = 14.0

[panel.agent]   # chrome, sidebar, agent, shell, documents, dialogs
transparency = 0.35
frost = 0.2
```

## Feature parity checklist

| TUI feature | GUI |
| --- | --- |
| projects sidebar, groups, filter, statuses, PR markers | native tree |
| open/close/switch tabs, new-tab picker (harnesses, discovered sessions) | chips plus the core's picker as a dialog |
| Split / Tabbed layout, resize, hide sidebar, focus keys | native, resizable by drag |
| agent and shell terminals, scrollback, mouse reporting, OSC 52, URLs | GPU terminal element |
| shell passthrough (F12) | core flag, shown in the status bar |
| markdown tabs, reload, images, Mermaid, diagram background toggle | native typesetting |
| image viewer | native overlay |
| add, remove and unload projects, confirm dialogs, quit confirmation | dialogs; the add dialog's **Browse…** opens the platform folder chooser (macOS open panel, Linux desktop portal), also from the keyboard with ⌘O / `Ctrl+O` |
| session plugins: attach, shells, listed projects, create/remove/close forms | core, plus dialogs for forms |
| context menus (sidebar `m` / right-click), plugin actions | popover at the pointer, on every surface |
| file transfers (receive offers, send by drop or `Alt+p`) | core prompts, plus window drag and drop |
| pull requests: markers, the list, open, copy, show session | dialog |
| code review overlay with comments, `wrk review end` | native document |
| widgets and API, notifications banner | terminal overlay and banner |
| `wrk confirm` prompts, `wrk notify`, `wrk view` | core |
| hook install offer at launch | a dialog in place of the tty prompt |

## Packaging

* **Nix**: `flake.nix` exposes `packages.wrk` (TUI, `wrk-md`,
  `wrk-claude-plugin`), `packages.wrk-gui` (wrapped with the Vulkan, Wayland,
  X11 and font libraries on its library path, plus a desktop entry and icon)
  and a dev shell with everything both need. `nix run .#wrk-gui` works on
  NixOS.
* **Debian/Ubuntu**: `cargo deb -p wrk-gui` (metadata in
  `crates/gui/Cargo.toml`), one package named `wrk` holding `wrk`, `wrk-md`
  and `wrk-gui`. The window links xcb and xkbcommon and loads Vulkan, Wayland
  and fontconfig at run time, so those are listed as dependencies by hand.
* **Fedora**: `cargo generate-rpm -p crates/gui`, with the same dependencies
  under Fedora's package names.
* `packaging/build-packages.sh` builds the `.deb` and `.rpm` inside Debian
  and Fedora containers, so their binaries link against those distributions'
  libraries and not the Nix store. CI builds and uploads them on release.
* **macOS**: a source install for now (`cargo install --path crates/gui`,
  README); an `.app` bundle and DMG are planned (`docs/gui-macos.md`).

## Known limits

* Blur strength is the compositor's on Linux, and one window-wide setting on
  macOS; it is never per panel (see Glass above).
* gpui 0.2.2 binds the keyboard only if the Wayland seat has one when the
  window opens; a keyboard plugged in later isn't seen until a restart.
* Under Xvfb (X11 with no real display) gpui never presents a frame, so the
  window is black there; headless runs need a Wayland compositor (CLAUDE.md
  has the recipe).
* Diagrams and other SVGs shrink to fit the text column only down to 80% of
  their size (smaller, their hairlines and labels stop being legible); a wider
  one scrolls sideways, and clicking it opens the zoom viewer.
* Input methods (IME composition) are not wired to the terminal yet. Typed
  text works, but pre-edit text does not show.
