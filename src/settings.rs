use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use ratatui::style::Color;
use ratatui::widgets::BorderType;
use serde::{Deserialize, Serialize};
use wrk_markdown::MdTheme;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Full command + args used to launch the Claude pane.
    /// e.g. `["claude"]` or `["steam-run", "claude"]`. wrk appends
    /// `--resume <id>` per tab from this base; do not include `--continue`
    /// (it's stripped by [`Self::claude_base`] for backwards compatibility
    /// with older configs since wrk no longer uses it — resumption is always
    /// driven by a specific session ID).
    #[serde(default = "default_claude")]
    pub claude_command: Vec<String>,

    /// Optional override for the shell pane. If unset, falls back to `$SHELL`,
    /// then `/bin/bash`.
    #[serde(default)]
    pub shell_command: Option<Vec<String>>,

    /// Optional per-key color overrides for the chrome (borders, status bar,
    /// sidebar/tab indicators). All fields are optional — anything not set
    /// keeps wrk's built-in default.
    #[serde(default)]
    pub theme: ThemeConfig,

    /// Optional color overrides for the markdown viewer (headings, code, tables,
    /// links, …). From the `[markdown]` section of `settings.toml`.
    #[serde(default)]
    pub markdown: MarkdownConfig,

    /// Optional shortcut overrides. Today only the `[keys.global]` namespace
    /// is consumed; the wrapper struct exists so we can grow into per-pane
    /// scopes (`[keys.projects]`, `[keys.modal]`, …) without renaming the
    /// existing top-level table.
    #[serde(default)]
    pub keys: KeyConfig,

    /// Ask for confirmation before quitting the app. Default `true`; set to
    /// `false` to quit immediately.
    #[serde(default = "default_true")]
    pub confirm_quit: bool,

    /// On launch, offer to install wrk's agent hooks and skills when they're
    /// missing or older than this build's. Default `true`; set to `false` to
    /// never ask (`wrk install-hooks` still works).
    #[serde(default = "default_true")]
    pub offer_hook_install: bool,

    /// Which harness new tabs use by default. `claude` unless overridden.
    #[serde(default)]
    pub default_harness: HarnessKind,

    /// Per-harness configuration (`[harness.claude]`, `[harness.kimi]`): whether
    /// the harness is offered, and a custom launch command. Anything unset falls
    /// back to built-in defaults (see [`Settings::harness_command`] /
    /// [`Settings::harness_enabled`]).
    #[serde(default)]
    pub harness: HarnessTable,

    /// Session-plugin registry (`[plugin.<name>]`). Each entry describes how wrk
    /// reaches — and, when needed, launches — an external process that provides
    /// sessions for the projects bound to it (`Project.plugin`). Empty by
    /// default, so wrk with no `[plugin.*]` tables behaves exactly as before.
    #[serde(default)]
    pub plugin: BTreeMap<String, PluginConfig>,
    /// Widget registry (`[widget.<name>]`): terminal programs wrk can summon
    /// into a floating overlay, which drive wrk through `wrk api` (list
    /// sessions, send text, post notifications). See `src/widget.rs`.
    #[serde(default)]
    pub widget: BTreeMap<String, WidgetConfig>,
    /// Moving files to and from plugin sessions (`[transfer]`).
    #[serde(default)]
    pub transfer: TransferConfig,
    /// Tracking the pull requests sessions open (`[prs]`).
    #[serde(default)]
    pub prs: PrsConfig,
    /// What sessions need from the user (`[inbox]`).
    #[serde(default)]
    pub inbox: InboxConfig,
    /// Notification banners as desktop notifications (`[notifications]`).
    #[serde(default)]
    pub notifications: NotificationsConfig,
}

/// `[notifications]`: showing notification banners as desktop notifications
/// too, while wrk isn't focused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    /// Show them (default `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desktop: Option<bool>,
    /// The TUI's notification sequence: `"auto"` (the default: picked from
    /// `TERM`/`TERM_PROGRAM`), `"osc9"`, `"osc777"` or `"kitty"` (OSC 99).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
}

impl NotificationsConfig {
    pub fn desktop(&self) -> bool {
        self.desktop.unwrap_or(true)
    }

    /// Settings that don't parse, for a startup warning.
    pub fn warnings(&self) -> Vec<String> {
        match self.terminal.as_deref() {
            Some(t) if crate::desktop::TerminalProtocol::from_setting(t).is_none() => {
                vec![format!(
                    "[notifications] terminal: can't read '{t}' (use \"auto\", \"osc9\", \"osc777\" or \"kitty\")"
                )]
            }
            _ => Vec::new(),
        }
    }
}

/// `[inbox]`: what sessions need from the user (`docs/inbox.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxConfig {
    /// Take and show items (default `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Permission prompts make items (default `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions: Option<bool>,
    /// A new batch of items posts a notification banner (default `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banner: Option<bool>,
    /// How long dismissed items are kept (default `"30d"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
    /// How long an item jumped to waits for the prompt that answers it
    /// (default `"30m"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arm_for: Option<String>,
}

impl InboxConfig {
    pub const DEFAULT_KEEP: std::time::Duration = std::time::Duration::from_secs(30 * 86_400);
    pub const DEFAULT_ARM_FOR: std::time::Duration = std::time::Duration::from_secs(30 * 60);

    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    pub fn permissions(&self) -> bool {
        self.permissions.unwrap_or(true)
    }

    pub fn banner(&self) -> bool {
        self.banner.unwrap_or(true)
    }

    /// How long dismissed items are kept; unparsable falls back to the default.
    pub fn keep(&self) -> std::time::Duration {
        self.keep
            .as_deref()
            .and_then(parse_duration)
            .unwrap_or(Self::DEFAULT_KEEP)
    }

    /// How long a jumped-to item stays armed; unparsable falls back to the
    /// default.
    pub fn arm_for(&self) -> std::time::Duration {
        self.arm_for
            .as_deref()
            .and_then(parse_duration)
            .unwrap_or(Self::DEFAULT_ARM_FOR)
    }

    /// Settings that don't parse, for a startup warning.
    pub fn warnings(&self) -> Vec<String> {
        [("keep", &self.keep), ("arm_for", &self.arm_for)]
            .into_iter()
            .filter_map(|(key, value)| {
                let value = value.as_deref()?;
                parse_duration(value).is_none().then(|| {
                    format!(
                        "[inbox] {key}: can't read '{value}' (use e.g. \"30m\", \"2h\", \"30d\")"
                    )
                })
            })
            .collect()
    }
}

/// `[prs]`: tracking the pull requests sessions open.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrsConfig {
    /// Record and show them (default `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// How often open PRs' status is polled with `gh` (default `"5m"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poll: Option<String>,
    /// How long a merged or closed PR is kept (default `"90d"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<String>,
}

impl PrsConfig {
    pub const DEFAULT_POLL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
    pub const DEFAULT_KEEP: std::time::Duration = std::time::Duration::from_secs(90 * 86_400);

    pub fn enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// The poll interval; an unparsable or zero value falls back to the default.
    pub fn poll(&self) -> std::time::Duration {
        self.poll
            .as_deref()
            .and_then(parse_duration)
            .filter(|d| !d.is_zero())
            .unwrap_or(Self::DEFAULT_POLL)
    }

    /// How long finished PRs are kept; unparsable falls back to the default.
    pub fn keep(&self) -> std::time::Duration {
        self.keep
            .as_deref()
            .and_then(parse_duration)
            .unwrap_or(Self::DEFAULT_KEEP)
    }

    /// Settings that don't parse, for a startup warning.
    pub fn warnings(&self) -> Vec<String> {
        [("poll", &self.poll), ("keep", &self.keep)]
            .into_iter()
            .filter_map(|(key, value)| {
                let value = value.as_deref()?;
                parse_duration(value).is_none().then(|| {
                    format!("[prs] {key}: can't read '{value}' (use e.g. \"30s\", \"5m\", \"2h\", \"90d\")")
                })
            })
            .collect()
    }
}

/// Parse a duration like `"30s"`, `"5m"`, `"2h"`, `"90d"` or `"1w"` (a bare
/// number is seconds).
pub fn parse_duration(s: &str) -> Option<std::time::Duration> {
    let s = s.trim();
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (number, unit) = s.split_at(split);
    let n: u64 = number.parse().ok()?;
    let secs = match unit.trim() {
        "" | "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return None,
    };
    Some(std::time::Duration::from_secs(n.checked_mul(secs)?))
}

/// `[transfer]`: where files sent from plugin sessions are saved.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferConfig {
    /// The folder received files go in, one folder per project inside it
    /// (`~` is expanded). Default `~/Downloads/wrk`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
}

fn default_true() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            claude_command: default_claude(),
            shell_command: None,
            theme: ThemeConfig::default(),
            markdown: MarkdownConfig::default(),
            keys: KeyConfig::default(),
            confirm_quit: true,
            offer_hook_install: true,
            default_harness: HarnessKind::default(),
            harness: HarnessTable::default(),
            plugin: BTreeMap::new(),
            widget: BTreeMap::new(),
            transfer: TransferConfig::default(),
            prs: PrsConfig::default(),
            inbox: InboxConfig::default(),
            notifications: NotificationsConfig::default(),
        }
    }
}

// -----------------------------------------------------------------------------
// Harnesses
// -----------------------------------------------------------------------------

/// A coding-agent CLI wrk can drive in a tab. Claude Code is the default;
/// others are opt-in. Flows through settings → store (`SessionRef.harness`) →
/// tab (`ClaudeTab.harness`) → spawn/status so each tab knows which agent it is
/// and how to build its launch, resume, and hook commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    #[default]
    Claude,
    Kimi,
}

impl HarnessKind {
    /// Every harness wrk knows about, in display order.
    pub const ALL: [HarnessKind; 2] = [HarnessKind::Claude, HarnessKind::Kimi];

    /// Stable lowercase id used in config, the `wrk hook --harness` flag, and
    /// user-facing labels.
    pub fn id(self) -> &'static str {
        match self {
            HarnessKind::Claude => "claude",
            HarnessKind::Kimi => "kimi",
        }
    }

    /// Parse the `--harness` flag / a config id. `None` for anything unknown.
    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(HarnessKind::Claude),
            "kimi" => Some(HarnessKind::Kimi),
            _ => None,
        }
    }

    /// True for Claude — lets `serde(skip_serializing_if)` keep the on-disk
    /// schema byte-identical for claude-only configs (the common case).
    pub fn is_claude(&self) -> bool {
        matches!(self, HarnessKind::Claude)
    }
}

/// On-disk `[harness.<kind>]` tables. Each is optional; a missing table means
/// "use the built-in defaults for that harness".
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessTable {
    pub claude: Option<HarnessConfig>,
    pub kimi: Option<HarnessConfig>,
}

/// User overrides for one harness. Both fields optional so partial tables
/// (`[harness.kimi] enabled = true`) work.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HarnessConfig {
    /// Whether the harness is offered in the new-tab picker and gets hooks/
    /// skills installed. Unset → the harness's built-in default (claude on,
    /// kimi off).
    pub enabled: Option<bool>,
    /// Full launch command + wrapper args, e.g. `["steam-run", "kimi"]`. Unset →
    /// the harness's built-in default command.
    pub command: Option<Vec<String>>,
}

/// One `[plugin.<name>]` table: how wrk reaches an external session plugin, and
/// how to launch it if it isn't already running. The plugin itself is an opaque
/// process the user develops separately (see `src/plugin.rs` for the wire
/// protocol); wrk only needs to find its control socket.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PluginConfig {
    /// Explicit control-socket path (a leading `~` is expanded). When unset, wrk
    /// derives `<runtime>/wrk/plugin/<name>.sock` and exports it to the launched
    /// command as `WRK_PLUGIN_SOCK`, so a plugin wrk starts need not hard-code a
    /// path.
    pub socket: Option<String>,
    /// Command (+ args) that starts the plugin daemon. Run only when nothing is
    /// already listening on the socket. Unset ⇒ wrk never launches the plugin
    /// and reports an error when the socket is dead.
    pub command: Option<Vec<String>>,
    /// Seconds to wait for the socket to come up after launching `command`
    /// (default 10). A launch that exits early fails at once regardless.
    pub startup_timeout: Option<u64>,
    /// Seconds to wait for the plugin to answer a request (default 30).
    /// Requests run off the UI thread, so this can be generous enough for a
    /// plugin that does real work — e.g. provisioning a box — before replying.
    pub request_timeout: Option<u64>,
}

/// One `[widget.<name>]` entry: a terminal program wrk runs in a floating
/// overlay. The program draws its own UI and talks back through `wrk api`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WidgetConfig {
    /// Command (+ args) to run. Required; an entry without one is skipped.
    pub command: Vec<String>,
    /// Shown on the overlay's border (default: the widget's name).
    pub title: Option<String>,
    /// Optional key that summons this widget directly (e.g. `"Alt+r"`), in
    /// the same syntax as `[keys.global]`.
    pub key: Option<String>,
    /// `project` (default): one instance per project, run in that project's
    /// directory with `WRK_PROJECT` set. `global`: a single instance.
    pub scope: WidgetScope,
    /// Working directory for a `global` widget (a leading `~` is expanded;
    /// default `$HOME`). A `project` widget always runs in its project's dir.
    pub cwd: Option<String>,
    /// Start a `global` widget hidden when wrk starts, so it can post
    /// notifications before it's first summoned.
    pub autostart: bool,
}

/// Whether a widget runs once per project or once for the whole app.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WidgetScope {
    #[default]
    Project,
    Global,
}

impl PluginConfig {
    pub fn startup_timeout_secs(&self) -> u64 {
        self.startup_timeout.unwrap_or(10)
    }

    pub fn request_timeout_secs(&self) -> u64 {
        self.request_timeout.unwrap_or(30)
    }
}

impl Settings {
    /// The folder files sent from plugin sessions are saved in
    /// (`[transfer] dir`, default `~/Downloads/wrk`).
    pub fn receive_dir(&self) -> std::path::PathBuf {
        match self.transfer.dir.as_deref().map(str::trim) {
            Some(dir) if !dir.is_empty() => crate::expand_tilde(dir),
            _ => crate::remote::home_dir().join("Downloads").join("wrk"),
        }
    }

    /// The Claude binary + wrapper args without any session flag. Strips a
    /// trailing `--continue` if present (older default; no longer used by
    /// wrk) so the caller can append `--resume <id>` as needed.
    pub fn claude_base(&self) -> Vec<String> {
        let mut cmd = self.claude_command.clone();
        if cmd.last().map(|s| s == "--continue").unwrap_or(false) {
            cmd.pop();
        }
        cmd
    }

    pub fn shell(&self) -> Vec<String> {
        if let Some(cmd) = &self.shell_command
            && !cmd.is_empty()
        {
            return cmd.clone();
        }
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
        vec![shell]
    }

    /// The launch command (+ wrapper args) for `harness`, without any session
    /// flag. Resolution order:
    /// - Claude: `[harness.claude].command` → the legacy top-level
    ///   `claude_command` → `["claude"]`, with a trailing `--continue` stripped
    ///   (see [`Self::claude_base`]).
    /// - Kimi: `[harness.kimi].command` → `["kimi"]`.
    ///
    /// Empty command vectors are ignored so a stray `command = []` can't produce
    /// an unspawnable tab.
    pub fn harness_command(&self, harness: HarnessKind) -> Vec<String> {
        let configured = match harness {
            HarnessKind::Claude => self.harness.claude.as_ref(),
            HarnessKind::Kimi => self.harness.kimi.as_ref(),
        }
        .and_then(|c| c.command.as_ref())
        .filter(|c| !c.is_empty());

        match harness {
            HarnessKind::Claude => {
                let mut cmd = configured.cloned().unwrap_or_else(|| self.claude_base());
                if cmd.last().map(|s| s == "--continue").unwrap_or(false) {
                    cmd.pop();
                }
                cmd
            }
            HarnessKind::Kimi => configured.cloned().unwrap_or_else(default_kimi),
        }
    }

    /// Whether `harness` is offered (new-tab picker) and gets hooks/skills
    /// installed. Defaults: claude on, kimi off (opt-in). A `[harness.<kind>]`
    /// with `enabled = …` overrides the default.
    pub fn harness_enabled(&self, harness: HarnessKind) -> bool {
        let configured = match harness {
            HarnessKind::Claude => self.harness.claude.as_ref(),
            HarnessKind::Kimi => self.harness.kimi.as_ref(),
        }
        .and_then(|c| c.enabled);
        configured.unwrap_or(match harness {
            HarnessKind::Claude => true,
            HarnessKind::Kimi => false,
        })
    }

    /// Enabled harnesses in display order. Always non-empty (claude is on unless
    /// explicitly disabled; if the user disables every harness we still fall
    /// back to claude so tabs remain spawnable).
    pub fn enabled_harnesses(&self) -> Vec<HarnessKind> {
        let list: Vec<HarnessKind> = HarnessKind::ALL
            .into_iter()
            .filter(|&h| self.harness_enabled(h))
            .collect();
        if list.is_empty() {
            vec![HarnessKind::Claude]
        } else {
            list
        }
    }

    /// Which harness a fresh tab uses by default. Honors `default_harness`, but
    /// falls back to the first enabled harness if that one was disabled.
    pub fn default_harness(&self) -> HarnessKind {
        if self.harness_enabled(self.default_harness) {
            self.default_harness
        } else {
            self.enabled_harnesses()[0]
        }
    }

    /// Extra environment variables to export into a harness's PTY, on top of the
    /// shared `WRK_*` set. Kimi gets `KIMI_DISABLE_TELEMETRY=1` so a machine
    /// without a Kimi account (e.g. a local-LLM setup) doesn't stall on the
    /// telemetry/update check at startup.
    pub fn harness_pane_env(&self, harness: HarnessKind) -> Vec<(String, String)> {
        match harness {
            HarnessKind::Claude => Vec::new(),
            HarnessKind::Kimi => vec![("KIMI_DISABLE_TELEMETRY".to_string(), "1".to_string())],
        }
    }

    /// Names of every registered session plugin, in sorted (BTreeMap) order.
    /// Used to populate the provider selector when creating a project.
    pub fn plugin_names(&self) -> Vec<String> {
        self.plugin.keys().cloned().collect()
    }

    /// The `[plugin.<name>]` config, if one is registered under `name`.
    pub fn plugin_config(&self, name: &str) -> Option<&PluginConfig> {
        self.plugin.get(name)
    }
}

fn default_kimi() -> Vec<String> {
    vec!["kimi".into()]
}

fn default_claude() -> Vec<String> {
    vec!["claude".into()]
}

pub fn settings_path() -> Result<PathBuf> {
    Ok(crate::store::config_dir()?.join("settings.toml"))
}

pub fn load() -> Result<Settings> {
    let path = settings_path()?;
    if !path.exists() {
        return Ok(Settings::default());
    }
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let settings: Settings =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(settings)
}

// -----------------------------------------------------------------------------
// Theme
// -----------------------------------------------------------------------------

/// Resolved chrome colors used by the renderer. Each slot has a built-in
/// default; user overrides come from `[theme]` in `settings.toml`.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    /// Color for the border around the focused pane.
    pub border_focused: Color,
    /// Color for the border around an unfocused pane.
    pub border_unfocused: Color,
    /// Highlight/accent color: active project marker, active claude tab
    /// background, sidebar selection background, status bar project chip
    /// background.
    pub accent: Color,
    /// Foreground color used on top of `accent` (selection text, chip text).
    pub accent_fg: Color,
    /// Color for hint text, placeholders, and inactive labels.
    pub hint: Color,
    /// Subtle informational text in modals.
    pub info: Color,
    /// Color for error messages and "danger" modal borders.
    pub error: Color,
    /// Sidebar/tab indicator: claude finished its response (Stop hook).
    pub status_waiting: Color,
    /// Sidebar/tab indicator: claude is processing (UserPromptSubmit hook /
    /// recent PTY output).
    pub status_busy: Color,
    /// Sidebar/tab indicator: claude needs attention (Notification hook,
    /// e.g. permission prompt).
    pub status_attention: Color,
    /// Color for the `[focus]` label in the status bar.
    pub focus_indicator: Color,
    /// Line style of the boxes around panes and dialogs: rounded corners by
    /// default, square with `[theme] rounded = false`.
    pub border_type: BorderType,
}

impl Default for Theme {
    fn default() -> Self {
        // Defaults match the previous hard-coded values so users with no
        // `[theme]` section see no visual change.
        Self {
            border_focused: Color::Cyan,
            border_unfocused: Color::DarkGray,
            accent: Color::Cyan,
            accent_fg: Color::Black,
            hint: Color::DarkGray,
            info: Color::Gray,
            error: Color::Red,
            status_waiting: Color::Green,
            status_busy: Color::Yellow,
            status_attention: Color::Red,
            focus_indicator: Color::Yellow,
            border_type: BorderType::Rounded,
        }
    }
}

/// On-disk representation. Each field is optional; missing fields fall back
/// to `Theme::default()`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub border_focused: Option<String>,
    pub border_unfocused: Option<String>,
    pub accent: Option<String>,
    pub accent_fg: Option<String>,
    pub hint: Option<String>,
    pub info: Option<String>,
    pub error: Option<String>,
    pub status_waiting: Option<String>,
    pub status_busy: Option<String>,
    pub status_attention: Option<String>,
    pub focus_indicator: Option<String>,
    /// Rounded box corners (default `true`); `false` draws square ones.
    pub rounded: Option<bool>,
}

impl ThemeConfig {
    /// Resolve the user's overrides against the built-in defaults. Invalid
    /// color strings are silently ignored — the slot keeps its default.
    pub fn resolve(&self) -> Theme {
        let mut t = Theme::default();
        let apply = |slot: &mut Color, value: &Option<String>| {
            if let Some(s) = value
                && let Some(c) = parse_color(s)
            {
                *slot = c;
            }
        };
        apply(&mut t.border_focused, &self.border_focused);
        apply(&mut t.border_unfocused, &self.border_unfocused);
        apply(&mut t.accent, &self.accent);
        apply(&mut t.accent_fg, &self.accent_fg);
        apply(&mut t.hint, &self.hint);
        apply(&mut t.info, &self.info);
        apply(&mut t.error, &self.error);
        apply(&mut t.status_waiting, &self.status_waiting);
        apply(&mut t.status_busy, &self.status_busy);
        apply(&mut t.status_attention, &self.status_attention);
        apply(&mut t.focus_indicator, &self.focus_indicator);
        if self.rounded == Some(false) {
            t.border_type = BorderType::Plain;
        }
        t
    }
}

/// Parse a hex color (`#rrggbb` or `#rgb`) or one of the standard ratatui
/// color names (case-insensitive). Returns `None` for unrecognized input so
/// the caller can fall back to a default.
pub fn parse_color(s: &str) -> Option<Color> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('#') {
        match rest.len() {
            6 => {
                let r = u8::from_str_radix(&rest[0..2], 16).ok()?;
                let g = u8::from_str_radix(&rest[2..4], 16).ok()?;
                let b = u8::from_str_radix(&rest[4..6], 16).ok()?;
                return Some(Color::Rgb(r, g, b));
            }
            3 => {
                let parse = |c: char| u8::from_str_radix(&c.to_string(), 16).ok();
                let mut chars = rest.chars();
                let r = parse(chars.next()?)?;
                let g = parse(chars.next()?)?;
                let b = parse(chars.next()?)?;
                // Expand 4-bit nibbles to 8-bit by duplication (e.g. f → ff).
                return Some(Color::Rgb(r * 0x11, g * 0x11, b * 0x11));
            }
            _ => return None,
        }
    }
    match s.to_ascii_lowercase().as_str() {
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "white" => Some(Color::White),
        "gray" | "grey" => Some(Color::Gray),
        "darkgray" | "darkgrey" => Some(Color::DarkGray),
        "lightred" => Some(Color::LightRed),
        "lightgreen" => Some(Color::LightGreen),
        "lightyellow" => Some(Color::LightYellow),
        "lightblue" => Some(Color::LightBlue),
        "lightmagenta" => Some(Color::LightMagenta),
        "lightcyan" => Some(Color::LightCyan),
        "reset" | "default" => Some(Color::Reset),
        _ => None,
    }
}

// -----------------------------------------------------------------------------
// Markdown palette
// -----------------------------------------------------------------------------

/// On-disk color overrides for the markdown viewer (`[markdown]` in
/// `settings.toml`). Each field is optional and falls back to the built-in
/// [`MdTheme`] default; invalid color strings are ignored.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkdownConfig {
    /// Heading text (all levels).
    pub heading: Option<String>,
    /// Inline code and code-block fallback text.
    pub code: Option<String>,
    /// Background behind code (unset = transparent).
    pub code_bg: Option<String>,
    /// Link text.
    pub link: Option<String>,
    /// Block-quote text and gutter.
    pub quote: Option<String>,
    /// Thematic-break rules and table borders.
    pub rule: Option<String>,
    /// List bullets / ordinals and task markers.
    pub marker: Option<String>,
    /// Dimmed accent (image placeholders, diagram hints).
    pub faint: Option<String>,
    /// Background for even table body rows (unset = inherit the surface).
    pub table_row_bg: Option<String>,
    /// Background for odd table body rows — the alternating "zebra" stripe.
    pub table_row_alt_bg: Option<String>,
    /// Render H1–H3 headings as true-size images (default `true`). Set `false`
    /// to keep plain `#`-prefixed styled text.
    pub heading_images: Option<bool>,
}

impl MarkdownConfig {
    /// Resolve overrides against the built-in [`MdTheme`] defaults.
    pub fn resolve(&self) -> MdTheme {
        let mut t = MdTheme::default();
        let apply = |slot: &mut Color, value: &Option<String>| {
            if let Some(s) = value
                && let Some(c) = parse_color(s)
            {
                *slot = c;
            }
        };
        apply(&mut t.heading, &self.heading);
        apply(&mut t.code, &self.code);
        apply(&mut t.link, &self.link);
        apply(&mut t.quote, &self.quote);
        apply(&mut t.rule, &self.rule);
        apply(&mut t.marker, &self.marker);
        apply(&mut t.faint, &self.faint);
        // code_bg is Option<Color>: only set when the user provides a valid one.
        if let Some(s) = &self.code_bg
            && let Some(c) = parse_color(s)
        {
            t.code_bg = Some(c);
        }
        // Table row backgrounds are Option<Color> too; only override on a valid
        // color so the zebra-stripe default survives an unrelated `[markdown]`.
        if let Some(s) = &self.table_row_bg
            && let Some(c) = parse_color(s)
        {
            t.table_row_bg = Some(c);
        }
        if let Some(s) = &self.table_row_alt_bg
            && let Some(c) = parse_color(s)
        {
            t.table_row_alt_bg = Some(c);
        }
        t
    }
}

// -----------------------------------------------------------------------------
// Keys
// -----------------------------------------------------------------------------

use crate::keymap::GlobalAction;

/// Top-level wrapper for `[keys.<scope>]` tables. Only `global` is consumed
/// today; the wrapper exists so `[keys.projects]` / `[keys.modal]` / … can
/// be added later without renaming user configs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyConfig {
    pub global: GlobalKeysConfig,
}

/// User-facing override schema for the global keymap. Each field is optional;
/// missing fields keep the built-in default from
/// [`GlobalAction::default_binding`]. Each value is a key string parsed by
/// [`crate::keymap::parse_key`] (e.g. `"Alt+q"`, `"Ctrl+Space"`, `"F12"`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalKeysConfig {
    pub quit: Option<String>,
    pub focus_projects: Option<String>,
    pub focus_claude: Option<String>,
    pub focus_shell: Option<String>,
    pub toggle_sidebar: Option<String>,
    pub shrink_claude: Option<String>,
    pub grow_claude: Option<String>,
    pub shrink_sidebar: Option<String>,
    pub grow_sidebar: Option<String>,
    pub toggle_layout: Option<String>,
    pub new_claude_tab: Option<String>,
    pub close_claude_tab: Option<String>,
    pub prev_claude_tab: Option<String>,
    pub next_claude_tab: Option<String>,
    pub open_markdown: Option<String>,
    pub leader_focus_projects: Option<String>,
    pub toggle_shell_passthrough: Option<String>,
    pub open_link_picker: Option<String>,
    pub enter_select_mode: Option<String>,
    pub dump_grid: Option<String>,
    pub widgets: Option<String>,
    pub open_notification: Option<String>,
    pub clear_notification: Option<String>,
    pub send_files: Option<String>,
    pub pull_requests: Option<String>,
    pub received_files: Option<String>,
    pub plugins: Option<String>,
    pub inbox: Option<String>,
}

impl crate::keymap::GlobalKeysSource for GlobalKeysConfig {
    fn get(&self, action: GlobalAction) -> Option<&str> {
        let s = match action {
            GlobalAction::Quit => &self.quit,
            GlobalAction::FocusProjects => &self.focus_projects,
            GlobalAction::FocusClaude => &self.focus_claude,
            GlobalAction::FocusShell => &self.focus_shell,
            GlobalAction::ToggleSidebar => &self.toggle_sidebar,
            GlobalAction::ShrinkClaude => &self.shrink_claude,
            GlobalAction::GrowClaude => &self.grow_claude,
            GlobalAction::ShrinkSidebar => &self.shrink_sidebar,
            GlobalAction::GrowSidebar => &self.grow_sidebar,
            GlobalAction::ToggleLayout => &self.toggle_layout,
            GlobalAction::NewClaudeTab => &self.new_claude_tab,
            GlobalAction::CloseClaudeTab => &self.close_claude_tab,
            GlobalAction::PrevClaudeTab => &self.prev_claude_tab,
            GlobalAction::NextClaudeTab => &self.next_claude_tab,
            GlobalAction::OpenMarkdown => &self.open_markdown,
            GlobalAction::LeaderFocusProjects => &self.leader_focus_projects,
            GlobalAction::ToggleShellPassthrough => &self.toggle_shell_passthrough,
            GlobalAction::OpenLinkPicker => &self.open_link_picker,
            GlobalAction::EnterSelectMode => &self.enter_select_mode,
            GlobalAction::DumpGrid => &self.dump_grid,
            GlobalAction::Widgets => &self.widgets,
            GlobalAction::OpenNotification => &self.open_notification,
            GlobalAction::ClearNotification => &self.clear_notification,
            GlobalAction::SendFiles => &self.send_files,
            GlobalAction::PullRequests => &self.pull_requests,
            GlobalAction::ReceivedFiles => &self.received_files,
            GlobalAction::Inbox => &self.inbox,
            GlobalAction::Plugins => &self.plugins,
        };
        s.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_six_digit_hex() {
        assert_eq!(parse_color("#1d1f21"), Some(Color::Rgb(0x1d, 0x1f, 0x21)));
    }

    #[test]
    fn markdown_config_overrides_and_keeps_defaults() {
        let cfg = MarkdownConfig {
            heading: Some("#ff8800".to_string()),
            code_bg: Some("black".to_string()),
            marker: Some("not-a-color".to_string()), // invalid → keeps default
            ..Default::default()
        };
        let theme = cfg.resolve();
        let default = MdTheme::default();
        assert_eq!(theme.heading, Color::Rgb(0xff, 0x88, 0x00));
        assert_eq!(theme.code_bg, Some(Color::Black));
        // Invalid + unset fields keep the built-in defaults.
        assert_eq!(theme.marker, default.marker);
        assert_eq!(theme.link, default.link);
    }

    #[test]
    fn markdown_config_default_matches_md_theme_default() {
        let theme = MarkdownConfig::default().resolve();
        let d = MdTheme::default();
        assert_eq!(theme.heading, d.heading);
        assert_eq!(theme.code_bg, d.code_bg);
        assert_eq!(theme.rule, d.rule);
    }

    #[test]
    fn parses_three_digit_hex() {
        assert_eq!(parse_color("#f0a"), Some(Color::Rgb(0xff, 0x00, 0xaa)));
    }

    #[test]
    fn parses_named_colors_case_insensitively() {
        assert_eq!(parse_color("Cyan"), Some(Color::Cyan));
        assert_eq!(parse_color("DARKGRAY"), Some(Color::DarkGray));
        assert_eq!(parse_color("darkgrey"), Some(Color::DarkGray));
        assert_eq!(parse_color("reset"), Some(Color::Reset));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_color("not-a-color"), None);
        assert_eq!(parse_color("#zzzzzz"), None);
        assert_eq!(parse_color("#12345"), None);
    }

    #[test]
    fn theme_defaults_match_builtin() {
        let t = ThemeConfig::default().resolve();
        assert_eq!(t.border_focused, Color::Cyan);
        assert_eq!(t.error, Color::Red);
    }

    #[test]
    fn theme_overrides_apply() {
        let cfg = ThemeConfig {
            border_focused: Some("#5fafff".into()),
            error: Some("lightmagenta".into()),
            ..Default::default()
        };
        let t = cfg.resolve();
        assert_eq!(t.border_focused, Color::Rgb(0x5f, 0xaf, 0xff));
        assert_eq!(t.error, Color::LightMagenta);
        // Unset slots keep defaults.
        assert_eq!(t.accent, Color::Cyan);
    }

    #[test]
    fn boxes_are_rounded_unless_turned_off() {
        assert_eq!(
            ThemeConfig::default().resolve().border_type,
            BorderType::Rounded
        );
        let parse = |toml: &str| -> ThemeConfig { toml::from_str(toml).unwrap() };
        assert_eq!(
            parse("rounded = true").resolve().border_type,
            BorderType::Rounded
        );
        assert_eq!(
            parse("rounded = false").resolve().border_type,
            BorderType::Plain
        );
    }

    #[test]
    fn invalid_overrides_keep_defaults() {
        let cfg = ThemeConfig {
            border_focused: Some("notacolor".into()),
            ..Default::default()
        };
        assert_eq!(cfg.resolve().border_focused, Color::Cyan);
    }

    // --- Harnesses ---

    #[test]
    fn harness_defaults_claude_on_kimi_off() {
        let s = Settings::default();
        assert!(s.harness_enabled(HarnessKind::Claude));
        assert!(!s.harness_enabled(HarnessKind::Kimi));
        assert_eq!(s.enabled_harnesses(), vec![HarnessKind::Claude]);
        assert_eq!(s.default_harness(), HarnessKind::Claude);
        assert_eq!(s.harness_command(HarnessKind::Claude), vec!["claude"]);
        assert_eq!(s.harness_command(HarnessKind::Kimi), vec!["kimi"]);
    }

    #[test]
    fn claude_command_is_back_compat_for_claude_harness() {
        // The legacy top-level `claude_command` (with a trailing --continue that
        // is stripped) still drives the Claude harness when no `[harness.claude]`
        // command is set.
        let s = Settings {
            claude_command: vec!["steam-run".into(), "claude".into(), "--continue".into()],
            ..Settings::default()
        };
        assert_eq!(
            s.harness_command(HarnessKind::Claude),
            vec!["steam-run", "claude"]
        );
    }

    #[test]
    fn harness_table_overrides_command_and_enabled() {
        let s: Settings = toml::from_str(
            "default_harness = \"kimi\"\n\
             [harness.kimi]\nenabled = true\ncommand = [\"steam-run\", \"kimi\"]\n",
        )
        .unwrap();
        assert!(s.harness_enabled(HarnessKind::Kimi));
        assert_eq!(
            s.harness_command(HarnessKind::Kimi),
            vec!["steam-run", "kimi"]
        );
        assert_eq!(
            s.enabled_harnesses(),
            vec![HarnessKind::Claude, HarnessKind::Kimi]
        );
        assert_eq!(s.default_harness(), HarnessKind::Kimi);
    }

    #[test]
    fn default_harness_falls_back_when_disabled() {
        // default_harness names a harness that isn't enabled → fall back to the
        // first enabled one instead of returning something unspawnable.
        let s: Settings =
            toml::from_str("default_harness = \"kimi\"\n[harness.kimi]\nenabled = false\n")
                .unwrap();
        assert_eq!(s.default_harness(), HarnessKind::Claude);
    }

    #[test]
    fn empty_command_is_ignored() {
        let s: Settings = toml::from_str("[harness.kimi]\ncommand = []\n").unwrap();
        // A stray empty command falls back to the built-in default.
        assert_eq!(s.harness_command(HarnessKind::Kimi), vec!["kimi"]);
    }

    #[test]
    fn kimi_pane_env_disables_telemetry() {
        let s = Settings::default();
        assert!(s.harness_pane_env(HarnessKind::Claude).is_empty());
        assert_eq!(
            s.harness_pane_env(HarnessKind::Kimi),
            vec![("KIMI_DISABLE_TELEMETRY".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn harness_kind_id_round_trips() {
        for h in HarnessKind::ALL {
            assert_eq!(HarnessKind::from_id(h.id()), Some(h));
        }
        assert_eq!(HarnessKind::from_id("nope"), None);
    }

    // --- Pull requests ---

    #[test]
    fn notifications_settings_default_and_parse() {
        let s = Settings::default();
        assert!(s.notifications.desktop());
        assert!(s.notifications.warnings().is_empty());
        let s: Settings =
            toml::from_str("[notifications]\ndesktop = false\nterminal = \"kitty\"\n").unwrap();
        assert!(!s.notifications.desktop());
        assert!(s.notifications.warnings().is_empty());
        let s: Settings = toml::from_str("[notifications]\nterminal = \"bell\"\n").unwrap();
        assert_eq!(s.notifications.warnings().len(), 1);
    }

    #[test]
    fn inbox_settings_default_and_parse() {
        let s = Settings::default();
        assert!(s.inbox.enabled() && s.inbox.permissions() && s.inbox.banner());
        assert_eq!(s.inbox.keep(), InboxConfig::DEFAULT_KEEP);
        assert_eq!(s.inbox.arm_for(), InboxConfig::DEFAULT_ARM_FOR);
        let s: Settings = toml::from_str(
            "[inbox]\nenabled = false\npermissions = false\nkeep = \"7d\"\narm_for = \"soon\"\n",
        )
        .unwrap();
        assert!(!s.inbox.enabled() && !s.inbox.permissions());
        assert_eq!(s.inbox.keep(), std::time::Duration::from_secs(7 * 86_400));
        assert_eq!(s.inbox.arm_for(), InboxConfig::DEFAULT_ARM_FOR);
        assert_eq!(s.inbox.warnings().len(), 1);
    }

    #[test]
    fn prs_settings_default_and_parse() {
        let s = Settings::default();
        assert!(s.prs.enabled());
        assert_eq!(s.prs.poll(), PrsConfig::DEFAULT_POLL);
        assert_eq!(s.prs.keep(), PrsConfig::DEFAULT_KEEP);
        let s: Settings =
            toml::from_str("[prs]\nenabled = false\npoll = \"90s\"\nkeep = \"2w\"\n").unwrap();
        assert!(!s.prs.enabled());
        assert_eq!(s.prs.poll(), std::time::Duration::from_secs(90));
        assert_eq!(s.prs.keep(), std::time::Duration::from_secs(14 * 86_400));
        assert!(s.prs.warnings().is_empty());
        let s: Settings = toml::from_str("[prs]\npoll = \"soon\"\n").unwrap();
        assert_eq!(s.prs.poll(), PrsConfig::DEFAULT_POLL);
        assert_eq!(s.prs.warnings().len(), 1);
        for (text, secs) in [("30", 30), ("5m", 300), ("2h", 7200), ("90d", 7_776_000)] {
            assert_eq!(
                parse_duration(text),
                Some(std::time::Duration::from_secs(secs))
            );
        }
        assert_eq!(parse_duration("m"), None);
        assert_eq!(parse_duration("5y"), None);
    }

    // --- Session plugins ---

    #[test]
    fn plugin_registry_defaults_empty() {
        let s = Settings::default();
        assert!(s.plugin_names().is_empty());
        assert!(s.plugin_config("boxes").is_none());
    }

    #[test]
    fn plugin_registry_parses_table() {
        let s: Settings = toml::from_str(
            "[plugin.boxes]\n\
             command = [\"boxctl\", \"wrk-plugin\", \"--serve\"]\n\
             startup_timeout = 20\n\
             [plugin.local]\n\
             socket = \"~/.run/local.sock\"\n",
        )
        .unwrap();
        assert_eq!(
            s.plugin_names(),
            vec!["boxes".to_string(), "local".to_string()]
        );
        let boxes = s.plugin_config("boxes").unwrap();
        assert_eq!(
            boxes.command.as_deref(),
            Some(
                [
                    "boxctl".to_string(),
                    "wrk-plugin".to_string(),
                    "--serve".to_string()
                ]
                .as_slice()
            )
        );
        assert_eq!(boxes.startup_timeout_secs(), 20);
        assert_eq!(boxes.request_timeout_secs(), 30);
        // A plugin with no command/timeout keeps the socket and the default wait.
        let local = s.plugin_config("local").unwrap();
        assert_eq!(local.socket.as_deref(), Some("~/.run/local.sock"));
        assert!(local.command.is_none());
        assert_eq!(local.startup_timeout_secs(), 10);
    }
}
