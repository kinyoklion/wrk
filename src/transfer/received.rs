//! The files sessions sent to this machine, newest first, for the received
//! files list (`Alt+j`): open one with the desktop's handler, reveal it in the
//! file manager, or view it in wrk. Kept in
//! `$XDG_STATE_HOME/wrk/received.json`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// How many files the list remembers; older ones are forgotten.
pub const KEEP: usize = 200;

/// One received file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedFile {
    /// Where it was saved.
    pub path: PathBuf,
    /// The project key it came from.
    pub project: String,
    /// The session that sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The sending tab's name when it arrived.
    #[serde(default)]
    pub tab_name: String,
    #[serde(default)]
    pub size: u64,
    /// Unix seconds it arrived.
    #[serde(default)]
    pub received_at: u64,
}

/// `received.json`: the received files, newest first, one per path.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReceivedStore {
    pub files: Vec<ReceivedFile>,
}

/// `$XDG_STATE_HOME/wrk/received.json` (default `~/.local/state/wrk/…`).
pub fn store_path() -> PathBuf {
    crate::store::xdg_dir("XDG_STATE_HOME", ".local/state").join("received.json")
}

impl ReceivedStore {
    /// The store on disk; empty when there's none yet (and always under test,
    /// so no test reads or later overwrites the real file).
    pub fn load() -> Result<ReceivedStore> {
        if cfg!(test) {
            return Ok(ReceivedStore::default());
        }
        ReceivedStore::load_from(&store_path())
    }

    pub fn load_from(path: &Path) -> Result<ReceivedStore> {
        match std::fs::read_to_string(path) {
            Ok(text) if text.trim().is_empty() => Ok(ReceivedStore::default()),
            Ok(text) => {
                serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ReceivedStore::default()),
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
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text + "\n").with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    /// Record `file` as the newest. A file received again at the same path
    /// moves to the top rather than being listed twice.
    pub fn record(&mut self, file: ReceivedFile) {
        self.files.retain(|f| f.path != file.path);
        self.files.insert(0, file);
        self.files.truncate(KEEP);
    }

    /// Forget the file at `path` (the file itself stays).
    pub fn forget(&mut self, path: &Path) {
        self.files.retain(|f| f.path != path);
    }
}

/// `path` as a `file://` URI, percent-encoding all but the unreserved
/// characters and `/`.
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// Show `path` selected in the desktop's file manager, without waiting: on
/// macOS `open -R`; elsewhere the freedesktop `FileManager1.ShowItems` call
/// (Nautilus, Dolphin, Nemo, Thunar, …), falling back to opening the folder
/// that holds it when no file manager answers.
pub fn reveal(path: &Path) {
    let path = path.to_path_buf();
    if cfg!(target_os = "macos") {
        let _ = quiet(Command::new("open").arg("-R").arg(&path)).spawn();
        return;
    }
    std::thread::spawn(move || {
        let shown = quiet(
            Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.FileManager1",
                    "--type=method_call",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                ])
                .arg(format!("array:string:{}", file_uri(&path)))
                .arg("string:"),
        )
        .status()
        .is_ok_and(|s| s.success());
        if !shown && let Some(dir) = path.parent() {
            let _ = quiet(Command::new("xdg-open").arg(dir)).spawn();
        }
    });
}

fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, at: u64) -> ReceivedFile {
        ReceivedFile {
            path: path.into(),
            project: "p".into(),
            session_id: Some("s".into()),
            tab_name: "main".into(),
            size: 3,
            received_at: at,
        }
    }

    #[test]
    fn record_puts_the_newest_first_once_per_path() {
        let mut store = ReceivedStore::default();
        store.record(file("/d/a.md", 1));
        store.record(file("/d/b.md", 2));
        store.record(file("/d/a.md", 3));
        let paths: Vec<_> = store.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(paths, [PathBuf::from("/d/a.md"), PathBuf::from("/d/b.md")]);
        assert_eq!(store.files[0].received_at, 3);

        for i in 0..KEEP + 5 {
            store.record(file(&format!("/d/{i}"), i as u64));
        }
        assert_eq!(store.files.len(), KEEP);

        store.forget(Path::new(&format!("/d/{}", KEEP + 4)));
        assert_eq!(store.files.len(), KEEP - 1);
    }

    #[test]
    fn round_trips_through_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/received.json");
        assert_eq!(
            ReceivedStore::load_from(&path).unwrap(),
            ReceivedStore::default()
        );
        let mut store = ReceivedStore::default();
        store.record(file("/d/a b.md", 7));
        store.save_to(&path).unwrap();
        assert_eq!(ReceivedStore::load_from(&path).unwrap(), store);
    }

    #[test]
    fn file_uris_are_percent_encoded() {
        assert_eq!(
            file_uri(Path::new("/home/me/Downloads/wrk/a b#1.md")),
            "file:///home/me/Downloads/wrk/a%20b%231.md"
        );
    }
}
