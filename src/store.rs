use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::settings::HarnessKind;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutMode {
    Split,
    #[default]
    Tabbed,
}

/// A named pointer to a specific Claude session.
///
/// Stored in `projects.toml` so wrk can resume the right conversation when
/// the user opens a project. `session_id` corresponds to the UUID in
/// `~/.claude/projects/<path>/<uuid>.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionRef {
    pub name: String,
    /// Agent session id used to resume the same conversation. For Claude it's a
    /// UUID wrk mints at spawn time (`claude --session-id <uuid>`); for Kimi it's
    /// the id the agent assigns, learned from its `SessionStart`/status hooks and
    /// persisted here. When present, wrk resumes (`claude --resume <id>` /
    /// `kimi --session <id>`); when absent, a fresh session is started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Which coding-agent harness this tab runs. Defaults to Claude and is
    /// omitted from the TOML when Claude, so claude-only configs are unchanged.
    #[serde(default, skip_serializing_if = "HarnessKind::is_claude")]
    pub harness: HarnessKind,
}

/// A document open in a project: its file, and the agent session that opened
/// it (`wrk view` from that session, or a file it sent), which the sidebar
/// lists it under.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentRef {
    pub path: PathBuf,
    /// The opening tab's session id; `None` for one opened from wrk itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Per-project preferred layout mode (split panes vs tabbed). Persisted
    /// in projects.toml as `layout = "split"` / `"tabbed"`. None → default.
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "layout")]
    pub layout_mode: Option<LayoutMode>,
    /// Per-project shell-pane passthrough state. When `Some(true)`, wrk's
    /// global Alt+… / Ctrl+Space shortcuts are not intercepted while the
    /// shell pane is focused — every key (except F12, which toggles this
    /// flag) is forwarded straight to the PTY. Persisted in projects.toml
    /// as `passthrough = true`. None → default (false).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "passthrough"
    )]
    pub shell_passthrough: Option<bool>,
    /// Named Claude sessions associated with this project. When empty wrk
    /// spawns one fresh new Claude session on open and records its ID here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claude_sessions: Vec<SessionRef>,
    /// Every agent session wrk has hosted for this project, session id → tab
    /// name. Unlike `claude_sessions` (the live tab list) entries survive their
    /// tab being closed or the tab switching sessions, so the new-tab picker can
    /// label past sessions. Backfilled from `claude_sessions` on load.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_names: BTreeMap<String, String>,
    /// The documents (markdown tabs) open in this project, in tab order, so
    /// they reopen with it on the next launch. One whose file is gone is
    /// dropped when the project opens. TOML: `[[project.document]]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty", rename = "document")]
    pub documents: Vec<DocumentRef>,
    /// Session provider. `None` (the default, and the only value for configs
    /// written before plugins existed) means wrk's built-in local session
    /// management — a harness PTY per tab. `Some(name)` routes every session
    /// through the external plugin registered as `[plugin.<name>]` in
    /// settings.toml: wrk asks that plugin what command to spawn for each tab
    /// instead of building a harness command. See `src/plugin.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// Opaque per-project configuration handed to the plugin on every call
    /// (e.g. a box id or region). Values are strings so the whole `Project`
    /// stays `Eq` and the table is comfortable to hand-edit. Ignored entirely
    /// for internal projects.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_config: BTreeMap<String, String>,
    /// Set only on a project a plugin *listed* (a sidebar group of its own, see
    /// `src/remote.rs`), never on one from projects.toml. Such a project lives
    /// in memory, is rebuilt from each listing, and is never written to disk.
    #[serde(skip)]
    pub remote: Option<RemoteMeta>,
}

/// Where a plugin-listed project came from, and how the sidebar shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteMeta {
    /// The plugin that listed it (its `[plugin.<name>]`).
    pub plugin: String,
    /// The plugin's id for it (`Project.name` is the unique key built from it).
    pub id: String,
    /// The name the plugin gave it, shown in the sidebar.
    pub label: String,
    /// A dimmed word beside the label ("stopped").
    pub state: Option<String>,
    /// The listing's note for the project, dimmed after the state ("Dec $646").
    pub note: Option<String>,
    /// The sessions as last listed, for the status of tabs without a live pane.
    pub sessions: Vec<wrk_plugin::proto::PluginSession>,
    /// The plugin actions its context menu offers (see `remote::Remote`).
    pub actions: Vec<wrk_plugin::proto::PluginAction>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectStore {
    #[serde(default, rename = "project")]
    pub projects: Vec<Project>,
}

impl Project {
    /// True when this project uses wrk's built-in local session management
    /// (no plugin). The common case; the inverse of "plugin-backed".
    pub fn is_internal(&self) -> bool {
        self.plugin.is_none()
    }

    /// A project a plugin listed, not one from projects.toml.
    pub fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// What the sidebar and status bar call it.
    pub fn display_name(&self) -> &str {
        self.remote
            .as_ref()
            .map_or(&self.name, |r| r.label.as_str())
    }

    /// Record the name of every live tab's session in `session_names`. A live
    /// tab's current name wins over an older recorded one.
    pub fn remember_live_session_names(&mut self) {
        for sr in &self.claude_sessions {
            if let Some(id) = &sr.session_id {
                self.session_names.insert(id.clone(), sr.name.clone());
            }
        }
    }
}

impl ProjectStore {
    pub fn find(&self, name: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.name == name)
    }

    pub fn add(&mut self, project: Project) -> Result<()> {
        if self.find(&project.name).is_some() {
            return Err(anyhow!("project '{}' already exists", project.name));
        }
        self.projects.push(project);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<Project> {
        let pos = self
            .projects
            .iter()
            .position(|p| p.name == name)
            .ok_or_else(|| anyhow!("project '{name}' not found"))?;
        Ok(self.projects.remove(pos))
    }
}

pub fn config_path() -> Result<PathBuf> {
    Ok(config_dir()?.join("projects.toml"))
}

/// wrk's config directory, which holds `projects.toml`, `settings.toml` and
/// the window's `gui.toml`: `$XDG_CONFIG_HOME/wrk`, else `~/.config/wrk`.
///
/// On macOS that is deliberate: the platform default would be
/// `~/Library/Application Support/wrk`, but wrk is a developer tool whose
/// config is hand-edited and synced with dotfiles, and the docs name
/// `~/.config/wrk` everywhere.
pub fn config_dir() -> Result<PathBuf> {
    if cfg!(target_os = "macos") {
        return Ok(xdg_dir("XDG_CONFIG_HOME", ".config"));
    }
    let dirs = ProjectDirs::from("", "", "wrk")
        .ok_or_else(|| anyhow!("could not determine config directory"))?;
    Ok(dirs.config_dir().to_path_buf())
}

/// `$<var>/wrk` when `var` holds an absolute path (as the XDG spec requires),
/// else `~/<fallback>/wrk`.
pub fn xdg_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| crate::remote::home_dir().join(fallback))
        .join("wrk")
}

pub fn load() -> Result<ProjectStore> {
    let path = config_path()?;
    load_from(&path)
}

pub fn load_from(path: &Path) -> Result<ProjectStore> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("creating config dir {}", parent.display()))?;
        }
        fs::write(path, "").with_context(|| format!("creating {}", path.display()))?;
        return Ok(ProjectStore::default());
    }
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut store: ProjectStore =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    for project in &mut store.projects {
        project.remember_live_session_names();
    }
    Ok(store)
}

pub fn save(store: &ProjectStore) -> Result<()> {
    // Under test, an `App` that persists (a newly minted session id, a layout
    // change) must never overwrite the real config; assert on `App.store`.
    if cfg!(test) {
        return Ok(());
    }
    let path = config_path()?;
    save_to(store, &path)
}

pub fn save_to(store: &ProjectStore, path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating config dir {}", parent.display()))?;
    }
    // A plugin-listed project is never saved, even if one strayed into the store.
    let saved;
    let store = if store.projects.iter().any(Project::is_remote) {
        saved = ProjectStore {
            projects: store
                .projects
                .iter()
                .filter(|p| !p.is_remote())
                .cloned()
                .collect(),
        };
        &saved
    } else {
        store
    };
    let text = toml::to_string_pretty(store).context("serializing project store")?;
    fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn round_trip_empty() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        let store = load_from(&path).unwrap();
        assert!(store.projects.is_empty());
        save_to(&store, &path).unwrap();
        let again = load_from(&path).unwrap();
        assert_eq!(store, again);
    }

    #[test]
    fn round_trip_with_projects() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        let mut store = ProjectStore::default();
        store
            .add(Project {
                name: "alpha".into(),
                path: PathBuf::from("/tmp/alpha"),
                tags: vec![],
                layout_mode: None,
                shell_passthrough: None,
                claude_sessions: vec![],
                session_names: BTreeMap::new(),
                documents: Vec::new(),
                plugin: None,
                plugin_config: BTreeMap::new(),
                remote: None,
            })
            .unwrap();
        store
            .add(Project {
                name: "beta".into(),
                path: PathBuf::from("/tmp/beta"),
                tags: vec!["work".into()],
                layout_mode: Some(LayoutMode::Tabbed),
                shell_passthrough: Some(true),
                claude_sessions: vec![],
                session_names: BTreeMap::new(),
                documents: Vec::new(),
                plugin: None,
                plugin_config: BTreeMap::new(),
                remote: None,
            })
            .unwrap();
        save_to(&store, &path).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, store);
    }

    #[test]
    fn duplicate_add_rejected() {
        let mut store = ProjectStore::default();
        let p = Project {
            name: "x".into(),
            path: PathBuf::from("/x"),
            tags: vec![],
            layout_mode: None,
            shell_passthrough: None,
            claude_sessions: vec![],
            session_names: BTreeMap::new(),
            documents: Vec::new(),
            plugin: None,
            plugin_config: BTreeMap::new(),
            remote: None,
        };
        store.add(p.clone()).unwrap();
        assert!(store.add(p).is_err());
    }

    #[test]
    fn remove_missing_errors() {
        let mut store = ProjectStore::default();
        assert!(store.remove("nope").is_err());
    }

    /// Regression: a single tab named "claude" with no session_id used to be
    /// erased by a "default-tab" special case in `App::persist_claude_sessions`,
    /// which made closing the only tab respawn a fresh `--continue` tab on
    /// next open. The special case is gone; the entry must round-trip.
    #[test]
    fn round_trip_single_unnamed_session() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        let mut store = ProjectStore::default();
        store
            .add(Project {
                name: "p".into(),
                path: PathBuf::from("/tmp/p"),
                tags: vec![],
                layout_mode: None,
                shell_passthrough: None,
                claude_sessions: vec![SessionRef {
                    name: "claude".into(),
                    session_id: None,
                    harness: HarnessKind::Claude,
                }],
                session_names: BTreeMap::new(),
                documents: Vec::new(),
                plugin: None,
                plugin_config: BTreeMap::new(),
                remote: None,
            })
            .unwrap();
        save_to(&store, &path).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, store);
        assert_eq!(loaded.projects[0].claude_sessions.len(), 1);
    }

    /// A `harness` field round-trips, defaults to Claude when absent, and is
    /// omitted from the serialized TOML for Claude tabs (schema unchanged for
    /// claude-only configs) but written for non-Claude ones.
    #[test]
    fn round_trip_with_harness() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        let mut store = ProjectStore::default();
        store
            .add(Project {
                name: "p".into(),
                path: PathBuf::from("/tmp/p"),
                tags: vec![],
                layout_mode: None,
                shell_passthrough: None,
                claude_sessions: vec![
                    SessionRef {
                        name: "c".into(),
                        session_id: Some("uuid-1".into()),
                        harness: HarnessKind::Claude,
                    },
                    SessionRef {
                        name: "k".into(),
                        session_id: Some("session_abc".into()),
                        harness: HarnessKind::Kimi,
                    },
                ],
                session_names: BTreeMap::from([
                    ("uuid-1".into(), "c".into()),
                    ("session_abc".into(), "k".into()),
                ]),
                documents: vec![
                    DocumentRef {
                        path: "/tmp/p/notes.md".into(),
                        session_id: Some("uuid-1".into()),
                    },
                    DocumentRef {
                        path: "/tmp/p/plan.md".into(),
                        session_id: None,
                    },
                ],
                plugin: None,
                plugin_config: BTreeMap::new(),
                remote: None,
            })
            .unwrap();
        save_to(&store, &path).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        // Claude tab omits the key; kimi tab records it.
        assert!(text.contains(r#"harness = "kimi""#));
        assert_eq!(text.matches("harness").count(), 1);
        assert!(text.contains("[[project.document]]"));

        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, store);
        // A hand-written entry with no `harness` key defaults to Claude.
        let back: SessionRef = toml::from_str("name = \"x\"\n").unwrap();
        assert_eq!(back.harness, HarnessKind::Claude);
    }

    /// Names of closed tabs' sessions survive a save/load, and a config written
    /// before `session_names` existed is backfilled from its live tabs.
    #[test]
    fn session_names_round_trip_and_backfill() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        fs::write(
            &path,
            "[[project]]\nname = \"p\"\npath = \"/tmp/p\"\n\n\
             [[project.claude_sessions]]\nname = \"live\"\nsession_id = \"id-live\"\n",
        )
        .unwrap();
        let mut store = load_from(&path).unwrap();
        assert_eq!(
            store.projects[0]
                .session_names
                .get("id-live")
                .map(String::as_str),
            Some("live")
        );

        store.projects[0]
            .session_names
            .insert("id-closed".into(), "closed".into());
        save_to(&store, &path).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, store);
        assert_eq!(loaded.projects[0].session_names.len(), 2);
    }

    /// A plugin-backed project round-trips its `plugin` name and `plugin_config`
    /// table; an entry with neither key loads as internal (the default), so
    /// configs written before plugins existed are unchanged.
    #[test]
    fn plugin_fields_round_trip_and_default_internal() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("projects.toml");
        fs::write(
            &path,
            "[[project]]\nname = \"boxed\"\npath = \"/tmp/boxed\"\nplugin = \"boxes\"\n\n\
             [project.plugin_config]\nbox = \"i-0abc123\"\nregion = \"us-east-1\"\n\n\
             [[project]]\nname = \"local\"\npath = \"/tmp/local\"\n",
        )
        .unwrap();
        let store = load_from(&path).unwrap();

        let boxed = &store.projects[0];
        assert!(!boxed.is_internal());
        assert_eq!(boxed.plugin.as_deref(), Some("boxes"));
        assert_eq!(
            boxed.plugin_config.get("box").map(String::as_str),
            Some("i-0abc123")
        );
        assert_eq!(
            boxed.plugin_config.get("region").map(String::as_str),
            Some("us-east-1")
        );
        // A project with no plugin key is internal, with an empty config table.
        assert!(store.projects[1].is_internal());
        assert!(store.projects[1].plugin_config.is_empty());

        // Round-trips byte-for-byte through a save/load.
        save_to(&store, &path).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, store);
        // The internal project never grows a `plugin` key on save.
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("plugin").count(), 2); // `plugin =` + `[project.plugin_config]`
    }
}
