# wrk-gui on macOS: design

Status: **implemented** (source install). Scope: build and run `wrk-gui` on
macOS from a source install, and make it behave like a Mac app. Packaging
(`.app` bundle, `.icns`, signing, DMG) is a later PR. The decisions taken on
the open questions are at the end; where the implementation differs from the
first proposal, this document says what was built.

## Screenshots

The window, with the traffic lights in wrk's header and the desktop blurred
behind it:

![wrk-gui on macOS](images/gui-macos-window.png)

| | |
| --- | --- |
| ![The Session menu](images/gui-macos-menu.png) | ![Ctrl+click on a terminal](images/gui-macos-context-menu.png) |
| The menu bar, with the Mac scheme's chords | Ctrl+click is a right-click |
| ![Settings → Keyboard](images/gui-macos-settings.png) | ![Settings → Glass → Blur](images/gui-macos-blur.png) |
| The scheme and Option settings | The Blur setting |

![About wrk](images/gui-macos-about.png)

## Where things stood

Before this work, on macOS 27.2 (arm64) in the wrk VM:

| | On a Mac before |
| --- | --- |
| Build | Fails twice: gpui's build script needs Xcode's `metal` compiler, and wrk-gui calls the X11/Wayland-only primary selection. **Both fixed on the branch** (below); it now builds with just the Command Line Tools and runs. |
| Window chrome | Already a transparent title bar with the traffic lights drawn inside wrk's header (the original author anticipated this). They sit cramped against the sidebar button, and the header is only draggable in the native 28 pt strip, not its full 44 pt. |
| Placement | Opens centred at the saved size without clamping to the screen, so on a small display it starts partly off-screen. |
| Menu bar | None. wrk becomes frontmost but the previous app's menus stay up. `⌘Q`, `⌘H`, `⌘M`, `⌘C`/`⌘V` do nothing. |
| Dock / ⌘Tab | A generic "exec" icon, named `wrk-gui`. |
| Keys | **Every `Alt+…` binding is broken.** Option composes characters: Option+B arrives as `Alt+∫`, Option+N as the dead key `˜`. `keys.rs` prefers the composed character, so the core's keymap never matches. |
| Links | `Ctrl+click` opens a URL, but on a Mac `Ctrl+click` means right-click. |
| Dialogs | The hook-install dialog stretched to the window's full height (a layout bug on every platform, fixed with `items_start`). |

## Build fixes

* `crates/gui/Cargo.toml` enables gpui's `runtime_shaders` on macOS only
  (`[target.'cfg(target_os = "macos")'.dependencies]`). gpui then compiles its
  Metal shaders from source when the window opens (it takes a few ms), so a
  source build needs `xcode-select --install` and rustup, not Xcode. The
  packaging PR can turn precompiled shaders back on for the `.app`.
* `crates/gui/src/platform.rs` wraps `read_from_primary`/`write_to_primary`.
  They are no-ops where there is no primary selection (macOS, Windows), which
  is also the right Mac behaviour: selecting doesn't copy, and middle-click
  doesn't paste.

## Shortcut schemes

A new GUI setting picks the scheme:

```toml
# ~/.config/wrk/gui.toml
shortcuts = "mac"        # mac | standard. Default: mac on macOS, standard elsewhere.
option_as_alt = "left"   # mac scheme only: none | left | right | both
```

The **standard** scheme is today's GUI: the TUI's `Alt+…` keymap (including
`[keys.global]` overrides) plus `Ctrl+Shift+C/V`, `Ctrl+,`, `Ctrl+=/-/0`.

The **mac** scheme moves wrk's own commands onto ⌘ and gives Option back to
the terminal. The rule: **use the Mac convention where one exists, otherwise
⇧⌘ plus the TUI's letter**, so a TUI user can guess them (`Alt+g` → `⇧⌘G`).
Every command is also in the menu bar, so anything can be found with Help →
Search.

| Command (`GlobalAction`) | TUI / standard | mac scheme | Why |
| --- | --- | --- | --- |
| Quit | `Alt+q` | `⌘Q` | convention (still honours `confirm_quit`) |
| Settings | `Ctrl+,` | `⌘,` | convention |
| New session (picker) | `Alt+n` | `⌘T` | new tab |
| Add project | `a` in the sidebar | `⇧⌘N` | new "document" |
| Close session | `Alt+w` | `⌘W` | close tab; never closes the window |
| Previous / next session | `Alt+<` / `Alt+>` | `⇧⌘[` / `⇧⌘]` | Safari, Terminal, iTerm |
| Session 1–9 | — | `⌘1`…`⌘9` | Safari, Terminal, iTerm |
| Open document | `Alt+m` | `⌘O` | convention |
| Browse… (add-project dialog only) | `Ctrl+O` (GUI) | `⌘O` | convention; only while that dialog is up, so `Ctrl+O` reaches the pane elsewhere |
| Toggle sidebar | `Alt+0` | `⌃⌘S` | Apple's Show/Hide Sidebar |
| Focus sidebar / agent / shell | `Alt+1/2/3` | `⌥⌘1/2/3` | `⌘1–9` are taken by sessions; `⇧⌘3/4/5` are screenshots |
| Toggle Split / Tabs | `Alt+t` | `⇧⌘T` | rule |
| Shrink / grow agent pane | `Alt+h` / `Alt+l` | `⌃⌘←` / `⌃⌘→` | arrows say which way |
| Shrink / grow sidebar | `Alt+[` / `Alt+]` | `⌃⌘[` / `⌃⌘]` | rule (with ⌃: `⇧⌘[` is taken) |
| Pull requests | `Alt+g` | `⇧⌘G` | rule |
| Received files | `Alt+j` | `⇧⌘J` | rule |
| Plugins | `Alt+k` | `⇧⌘I` | rule (`⇧⌘K` clears a notification) |
| Widgets | `Alt+e` | `⇧⌘E` | rule |
| Open link (picker) | `Alt+u` | `⇧⌘U` | rule |
| Select mode | `Alt+s` | `⇧⌘S` | rule |
| Filter projects | `/` in the sidebar | `⌘F` | find |
| Send files | `Alt+p` | `⇧⌘P` | rule |
| Open / clear notification | `Alt+o` / `Alt+c` | `⇧⌘O` / `⇧⌘K` | `⇧⌘C` reads as "copy" on a Mac |
| Dump grid (debug) | `Alt+x` | `⇧⌘X` | rule |
| Copy / paste | `Ctrl+Shift+C/V` | `⌘C` / `⌘V` | convention; `Ctrl+C` stays SIGINT in the pane |
| Font bigger / smaller / reset | `Ctrl+=/-/0` | `⌘+` / `⌘-` / `⌘0` | convention |
| Scroll back a page | `Shift+PgUp/PgDn` | the same, plus `⌘↑`/`⌘↓` a line and `⌘Home`/`⌘End` | Terminal |
| Full screen | — | `⌃⌘F` (and Globe+F) | system |
| Minimize / Hide / Hide others | — | `⌘M` / `⌘H` / `⌥⌘H` | system |
| Leader, passthrough | `Ctrl+Space`, `F12` | unchanged | no Mac equivalent needed |

**Option.** In the mac scheme Option never triggers wrk commands, so it
belongs to the pane. `option_as_alt` says which Option keys send Meta (`ESC`
prefix: readline word motion, Claude Code's Option+Enter newline) and which
type characters (é, ∫, ˜). The default `left` makes left Option send Meta and
keeps right Option for accents, as iTerm2 and Ghostty let you choose.

gpui's `Modifiers` doesn't say which side is held, so `macos::option_keys`
reads the device-dependent bits (`0x20` left, `0x40` right) of
`[NSApp currentEvent].modifierFlags` while the key is handled. With Meta, the
key sent is gpui's unmodified `key` (`Alt+b`, `Alt+>`); otherwise Option is
dropped and the composed `key_char` is typed (`∫`, or a dead key's accent).
Named keys (arrows, Enter, Backspace) keep Alt either way.

**Standard scheme on a Mac** keeps the TUI's keys working by reading the
*unmodified* key when Option is held (`Alt+b`, not `Alt+∫`), which is how the
TUI sees Option in a terminal set to "Option as Meta". The ⌘ system basics
(⌘Q, ⌘H, ⌥⌘H, ⌘M, ⌃⌘F, ⌘C/⌘V, ⌘,) still work in that scheme, since nothing in
it uses ⌘. The menus show that scheme's chords: the core's keys can't be
menu key equivalents (they go through `handle_key`), so those items have
none.

**Hints.** The status bar's hint tiers come from the core and say `Alt+n`.
Rather than a new hook, `KeyMap` gained labels: `KeyMap::hand_over(action,
label)` unbinds an action from the core's keymap and gives it the label to
show (`⌘T`), and `relabel` changes only the label (the leader shows as
`⌃Space`). `shortcuts::apply_to_keymap` does this for every command the mac
scheme takes over, so the core never sees those `Alt+` chords and its hints
read `⌘T new-claude`. The TUI is unchanged. The settings panel's keyboard list
is built from the same table (`shortcuts::KEY_LIST`), so it can't drift.

**User overrides.** `[keys.global]` in `settings.toml` keeps applying to the
TUI and the standard scheme. The mac scheme's bindings are fixed in this PR,
and a `[keys.mac]` table in `gui.toml` can follow if wanted.

### How it plugs in

* `crates/gui/src/shortcuts.rs` declares every command once (the
  `commands!` macro: a gpui action, a `Command` variant, its menu label and
  its core `GlobalAction` if any), with `mac_keys()` the mac chords.
  `bindings(scheme)` binds them with `cx.bind_keys`; `apply_shortcuts`
  rebinds and rebuilds the menus live when the scheme changes in settings.
* `crates/gui/src/commands.rs` (`Workspace::run_command`) runs a command:
  core ones through a new `frontend::run_global(app, GlobalAction, body)`,
  a public wrapper over the core's existing `dispatch_global_action`; window
  ones (font size, copy/paste, hide, zoom, About) directly. There are no fake
  keystrokes, so modals, review and passthrough rules are the core's. While a
  modal or widget has the keyboard, commands other than the always-safe ones
  (quit, hide, copy/paste, font size…) are ignored, as their `Alt+` keys
  would be. ⌘Q with the quit dialog up confirms it, and Return presses the
  dialog's Quit.
* The same actions back the menu bar, so a menu item and its shortcut are
  one thing, and gpui shows the bound chord in the menu.
* Keys not bound to an action fall through to `on_key_down` → `keys.rs` →
  the core, as today. `keys.rs` takes `KeyOptions{mac, option_is_meta}`: in
  the mac scheme a ⌘ chord never reaches the core or a pane, and Option is
  Meta or a typed character as above.
* `crates/gui/src/macos.rs` holds the few AppKit calls (objc/cocoa, the
  versions gpui uses); `platform.rs` the cross-platform shims (primary
  selection, the link modifier, what counts as a context click).

## Menu bar

```
wrk        About wrk · Settings… ⌘, · Install Agent Hooks… · Services ▸ ·
           Hide wrk ⌘H · Hide Others ⌥⌘H · Show All · Quit wrk ⌘Q
File       New Session ⌘T · Add Project… ⇧⌘N · Open Document… ⌘O ·
           Send Files… ⇧⌘P · Close Session ⌘W
Edit       Copy ⌘C · Paste ⌘V · Select Mode ⇧⌘S · Filter Projects ⌘F
           (macOS appends Dictation and Emoji & Symbols)
View       Show/Hide Sidebar ⌃⌘S · Split / Tabs ⇧⌘T · Focus Sidebar/Agent/Shell ⌥⌘1–3 ·
           resize panes · Bigger ⌘+ · Smaller ⌘- · Actual Size ⌘0 ·
           scrolling · Shell Passthrough F12 · (macOS adds Enter Full Screen ⌃⌘F)
Session    Previous ⇧⌘[ · Next ⇧⌘] · (the project's sessions, ⌘1–9) ·
           Pull Requests ⇧⌘G · Received Files… ⇧⌘J · Plugins… ⇧⌘I · Widgets ⇧⌘E ·
           Open Link… ⇧⌘U · Open Notification ⇧⌘O · Clear Notification ⇧⌘K
Window     Minimize ⌘M · Zoom · (macOS's window items; no second full-screen item)
Help       wrk on GitHub · Keyboard Shortcuts (opens a document tab)
```

The menu is rebuilt when the shortcut scheme changes or the project's
sessions do (the Session menu lists them). Items aren't greyed out yet: one
that doesn't apply does nothing, or says why in the status bar.

## Window and title bar

* Keep the transparent native title bar with the traffic lights inside wrk's
  44 pt header; never draw wrk's own min/max/close on a Mac (the header
  already hides them under server decorations).
* Centre the traffic lights vertically in the header, and leave Apple's
  spacing (about 12 pt) between them and the sidebar button.
* Make the **whole** header a drag handle, not only its top 28 pt, while
  buttons and the segmented control keep their clicks.
* Double-clicking the header calls `window.titlebar_double_click()`, which
  follows System Settings' "Double-click a window's title bar to"
  (zoom / minimize / nothing), instead of always zooming.
* In full screen the traffic lights hide, so the header's left inset
  collapses to the normal 14 pt (`window.is_fullscreen()`).
* Open on-screen: clamp the saved size to the display's visible frame and
  remember the window's position as well as its size.
* Turn off AppKit's automatic window tabbing (View → Show Tab Bar). wrk has
  one window and its own tabs.
* Pointer conventions in the mac scheme: `⌘+click` opens a link (hold ⌘ to
  underline it), `Ctrl+click` is a right-click and opens the context menu.
* The red close button asks before quitting, as ⌘Q does
  (`on_window_should_close` → `request_quit`), since closing the only window
  stops every agent.
* Glass: gpui's `Blurred` on macOS is an `NSVisualEffectView` of fixed
  strength. Instead the window is `Transparent` and wrk sets the blur radius
  itself with `CGSSetWindowBackgroundBlurRadius` (the private call Terminal,
  iTerm2 and Ghostty use), from a **Blur** setting (`blur`, 0–1 →
  0–`MAX_BLUR_RADIUS` 60 pt, default 0.35) in the Glass section. Per-panel
  transparency and frost work as on Linux on top of it.

## Icon

* `crates/gui/assets/wrk-macos.svg`: the existing glass-terminal icon redrawn
  on Apple's 1024 grid (an 824 pt body with continuous "squircle" corners, a
  soft drop shadow, and the three ink dots plus the prompt glyph), so it sits
  right beside other Dock icons. The Linux `wrk.svg` is unchanged.
* For a source install there's no bundle, so at launch wrk-gui rasterizes the
  SVG (resvg, already a dependency via wrk-markdown) and sets it with
  `NSApp.setApplicationIconImage`. This covers the Dock, ⌘Tab and About. It's
  a few lines of `objc` behind `cfg(target_os = "macos")`.
* App name: an unbundled binary shows as `wrk-gui` in the bold app menu, and
  `NSProcessInfo.processName` alone doesn't change that. Setting
  `CFBundleName` in the main bundle's info dictionary before `NSApp` starts
  does (`macos::set_app_name`), so the menu says **wrk**.
* About wrk is the standard panel with the icon, version and repository.
* The packaging PR turns the same SVG into an `.icns`.

## Source install

README gets a macOS section:

```sh
xcode-select --install          # Command Line Tools (no Xcode needed)
curl https://sh.rustup.rs -sSf | sh
cargo install --path crates/gui # → ~/.cargo/bin/wrk-gui
wrk-gui
```

The "Linux-only" wording in the README and CLAUDE.md is updated to say the
window also runs on macOS. The TUI also compiles on macOS; whether it's
supported there is out of scope for this PR. Links open with `open` on macOS
(the core called `xdg-open`).

## Testing

* Unit tests in `keys.rs` for both schemes: Option composing (`∫` → `Alt+b`
  in standard), ⌘ chords never reaching the pane in mac, and `option_as_alt`
  sides.
* A test that every `GlobalAction` has a mac-scheme binding and menu item, so
  a new core action can't be forgotten.
* On a Mac (the VM): screenshots of the header, normal and full screen, light
  and dark; System Events to list the menu bar and to drive shortcuts and
  check the result.
* `cargo build/test/clippy -p wrk-gui` stays green on Linux (the CI that
  exists today). A `gui-macos` CI job (clippy and tests on `macos-latest`)
  is proposed in the PR, to be added by a maintainer.

## Decisions

1. **Config location on macOS:** `$XDG_CONFIG_HOME/wrk`, else
   `~/.config/wrk` (`store::config_dir`), matching the docs, for the TUI too.
   The PR store follows the same rule (`$XDG_STATE_HOME/wrk`, else
   `~/.local/state/wrk`). Existing configs under `~/Library/Application
   Support/wrk` are not migrated.
2. **`option_as_alt` default:** `left`.
3. **The ⇧⌘-letter rule:** kept as proposed; can be revisited.
4. **Blur:** a window-wide setting on macOS (per-panel frost stays wrk's).
