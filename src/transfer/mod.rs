//! Moving files between this machine and a session plugin's sessions.
//!
//! The plugin only says what to run. A `fetch` or `put` reply
//! ([`TransferResponse`]) names a local command whose stdout (fetch) or stdin
//! (put) carries one file's bytes, so the plugin's own transport (ssh, …)
//! moves them, and wrk decides where they go and checks what arrives.
//!
//! - **Receiving.** A plugin pushes an [`Offer`] for one of its tabs (an agent
//!   on the remote end ran `wrk view` or `wrk send`). wrk checks every name
//!   ([`check_offer`]), asks the person (the files, their sizes, and where they
//!   go), and writes each accepted file to `<dir>/<project>/<name>`
//!   ([`receive`]). A file of the same name is replaced, so a document sent
//!   again reloads the tab it's open in.
//! - **Sending.** Local files dropped or pasted into a plugin's pane
//!   ([`dropped_paths`]), or picked with the send-files key, are written into
//!   the session ([`send`]), and the paths they have there are typed into the
//!   pane ([`typed_paths`]), the way a terminal types a dropped file's path.
//!
//! A transfer that moves nothing for [`STALL`] is stopped.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use wrk_plugin::proto::{Offer, OfferedFile, ProjectPayload, TransferResponse};

mod app;
pub mod received;

/// A transfer that moves no bytes for this long is stopped.
pub const STALL: Duration = Duration::from_secs(60);

/// The most files one offer may carry.
pub const MAX_FILES: usize = 1000;

/// The most paths a paste may hold and still read as dropped files.
const MAX_DROPPED: usize = 100;

/// How long, once a transfer's command has exited, to wait for the last of its
/// output (a process it left behind can hold the pipe open).
const DRAIN: Duration = Duration::from_secs(5);

/// A pane files can be sent to: one of a project's agent tabs (by its
/// `WRK_TAB` id), or its shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneRef {
    Agent(String),
    Shell,
}

/// Something wrk itself asks the person, held by the prompt until answered.
#[derive(Debug)]
pub enum Pending {
    /// Receive the files a session offers.
    Offer(PendingOffer),
    /// Send files dropped into a pane, or paste the text as it was.
    Drop(PendingDrop),
}

/// Where an offer came from, as `fetch` and `offer_ended` name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferFrom {
    pub plugin: String,
    pub project: ProjectPayload,
    /// The session of the tab the offer named, or the one the shell it came
    /// from was attached for.
    pub session_id: Option<String>,
}

/// An offer waiting for the person's answer.
#[derive(Debug)]
pub struct PendingOffer {
    pub source: OfferFrom,
    pub offer: Offer,
    /// The project's folder the files go into.
    pub dir: PathBuf,
    /// Who offered them, for messages.
    pub from: String,
}

/// Files dropped into a plugin pane, waiting for the person's answer.
#[derive(Debug)]
pub struct PendingDrop {
    pub send: Outgoing,
    /// The paste, typed as it was if the person declines.
    pub text: String,
}

/// Local files to send into the session behind one pane.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub plugin: String,
    pub project: ProjectPayload,
    pub session_id: Option<String>,
    pub target: PaneRef,
    pub files: Vec<PathBuf>,
    /// The pane's name, for messages.
    pub to: String,
}

/// Check an offered file's name: a relative path of plain components, so the
/// file lands inside the folder it's received into. Returns it as a path.
pub fn check_name(name: &str) -> Result<PathBuf> {
    if name.is_empty() {
        bail!("a file has no name");
    }
    if name.len() > 4096 || name.chars().any(char::is_control) {
        bail!("{name:?} isn't a usable file name");
    }
    let mut path = PathBuf::new();
    for part in Path::new(name).components() {
        match part {
            Component::Normal(part) if part.len() <= 255 => path.push(part),
            Component::Normal(_) => bail!("{name:?} has a name longer than 255 bytes"),
            Component::CurDir => {}
            _ => bail!("{name:?} would land outside the folder it's received into"),
        }
    }
    if path.as_os_str().is_empty() {
        bail!("{name:?} isn't a usable file name");
    }
    Ok(path)
}

/// Check an offer's files: some, not too many, each name usable
/// ([`check_name`]), and no two landing on the same path or one inside
/// another. Returns each file's path relative to the folder.
pub fn check_offer(files: &[OfferedFile]) -> Result<Vec<PathBuf>> {
    if files.is_empty() {
        bail!("it offered no files");
    }
    if files.len() > MAX_FILES {
        bail!(
            "it offered {} files; at most {MAX_FILES} can come at once",
            files.len()
        );
    }
    let paths = files
        .iter()
        .map(|f| check_name(&f.name))
        .collect::<Result<Vec<_>>>()?;
    let mut seen = BTreeSet::new();
    for path in &paths {
        if !seen.insert(path) {
            bail!("it offered {} twice", path.display());
        }
    }
    // Sorted, a path's descendants come right after it.
    let sorted: Vec<&PathBuf> = seen.into_iter().collect();
    for pair in sorted.windows(2) {
        if pair[1].starts_with(pair[0]) {
            bail!(
                "it offered both {} and {}, which is inside it",
                pair[0].display(),
                pair[1].display()
            );
        }
    }
    Ok(paths)
}

/// Where a project's received files go: `base/<project>`, the project's key
/// with anything unusable in a file name replaced (a listed project's key,
/// `<plugin>/<id>`, becomes two folders).
pub fn project_dir(base: &Path, project: &str) -> PathBuf {
    let mut dir = base.to_path_buf();
    for part in project.split('/') {
        let clean: String = part
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ' | '@' | '+') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        dir.push(match clean.as_str() {
            "" | "." | ".." => "_".to_string(),
            _ => clean,
        });
    }
    dir
}

/// `1234` → `1.2 KB`.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// `path` with the home directory written as `~`.
pub fn tilde(path: &Path) -> String {
    let home = crate::remote::home_dir();
    match path.strip_prefix(&home) {
        Ok(rest) if home != Path::new("/") => {
            if rest.as_os_str().is_empty() {
                "~".into()
            } else {
                format!("~/{}", rest.display())
            }
        }
        _ => path.display().to_string(),
    }
}

/// Run a `fetch` reply's command and write its output to `dest` (creating
/// its folder), replacing what's there only once exactly `size` bytes have
/// arrived and the command succeeded.
pub fn receive(resp: &TransferResponse, dest: &Path, size: u64) -> Result<()> {
    receive_with(resp, dest, size, STALL)
}

fn receive_with(resp: &TransferResponse, dest: &Path, size: u64, stall: Duration) -> Result<()> {
    let dir = dest
        .parent()
        .ok_or_else(|| anyhow!("{} has no folder", dest.display()))?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let part = dir.join(format!(".{name}.wrk-part"));
    let result = fetch_into(resp, &part, size, stall).and_then(|()| {
        std::fs::rename(&part, dest).with_context(|| format!("replacing {}", dest.display()))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn fetch_into(resp: &TransferResponse, part: &Path, size: u64, stall: Duration) -> Result<()> {
    let mut file = File::create(part).with_context(|| format!("creating {}", part.display()))?;
    let mut child = spawn(resp, Stdio::null(), Stdio::piped())?;
    let stderr = last_stderr_line(&mut child);
    let mut stdout = child.stdout.take().expect("piped");
    let moved = Arc::new(AtomicU64::new(0));
    let (done_tx, done) = mpsc::channel();
    {
        let moved = moved.clone();
        std::thread::spawn(move || {
            // Read one byte past `size`, to tell "more than offered" apart.
            let mut buf = vec![0u8; 64 * 1024];
            let result = loop {
                match stdout.read(&mut buf) {
                    Ok(0) => break Ok(()),
                    Ok(n) => {
                        if let Err(e) = file.write_all(&buf[..n]) {
                            break Err(e);
                        }
                        if moved.fetch_add(n as u64, Ordering::Relaxed) + n as u64 > size {
                            break Ok(()); // dropping stdout ends the command
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => break Err(e),
                }
            };
            let _ = done_tx.send(result.and_then(|()| file.flush()));
        });
    }
    let status = supervise(&mut child, &moved, stall)?;
    let written = done.recv_timeout(DRAIN);
    let got = moved.load(Ordering::Relaxed);
    if got > size {
        bail!("it sent more than the {} it offered", human_size(size));
    }
    if !status.success() {
        bail!(failure(status, &stderr));
    }
    match written {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(anyhow!(e).context(format!("writing {}", part.display()))),
        Err(_) if got == size => {}
        Err(_) => bail!("its output didn't end after it exited"),
    }
    if got != size {
        bail!(
            "only {} of the {} it offered arrived",
            human_size(got),
            human_size(size)
        );
    }
    Ok(())
}

/// Run a `put` reply's command with `src`'s bytes on its stdin. Returns its
/// last line of output (where the file now is in the session), which may be
/// empty.
pub fn send(resp: &TransferResponse, src: &Path) -> Result<String> {
    send_with(resp, src, STALL)
}

fn send_with(resp: &TransferResponse, src: &Path, stall: Duration) -> Result<String> {
    let mut file = File::open(src).with_context(|| format!("opening {}", src.display()))?;
    let mut child = spawn(resp, Stdio::piped(), Stdio::piped())?;
    let stderr = last_stderr_line(&mut child);
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped");
    let moved = Arc::new(AtomicU64::new(0));
    let (written_tx, written) = mpsc::channel();
    {
        let moved = moved.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            let result = loop {
                match file.read(&mut buf) {
                    Ok(0) => break Ok(()),
                    Ok(n) => {
                        if let Err(e) = stdin.write_all(&buf[..n]) {
                            break Err(e);
                        }
                        moved.fetch_add(n as u64, Ordering::Relaxed);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => break Err(e),
                }
            };
            drop(stdin); // end of file for the command
            let _ = written_tx.send(result);
        });
    }
    let (output_tx, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = (&mut stdout).take(64 * 1024).read_to_end(&mut out);
        let _ = output_tx.send(out);
    });
    let status = supervise(&mut child, &moved, stall)?;
    if !status.success() {
        bail!(failure(status, &stderr));
    }
    match written.recv_timeout(DRAIN) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => bail!("it stopped reading the file: {e}"),
        Err(_) => bail!("it exited before taking the whole file"),
    }
    let out = output.recv_timeout(DRAIN).unwrap_or_default();
    let out = String::from_utf8_lossy(&out);
    Ok(out
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or_default()
        .to_string())
}

pub(crate) fn spawn(resp: &TransferResponse, stdin: Stdio, stdout: Stdio) -> Result<Child> {
    let (program, args) = resp
        .command
        .split_first()
        .filter(|(program, _)| !program.is_empty())
        .ok_or_else(|| anyhow!("the plugin returned no command to run"))?;
    Command::new(program)
        .args(args)
        .envs(&resp.env)
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("running {program}"))
}

/// Wait for `child`, stopping it if `moved` doesn't change for `stall`.
fn supervise(child: &mut Child, moved: &AtomicU64, stall: Duration) -> Result<ExitStatus> {
    let mut seen = moved.load(Ordering::Relaxed);
    let mut since = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let now = moved.load(Ordering::Relaxed);
        if now != seen {
            seen = now;
            since = Instant::now();
        } else if since.elapsed() >= stall {
            let _ = child.kill();
            let _ = child.wait();
            bail!("nothing moved for {} s, so it was stopped", stall.as_secs());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Follow `child`'s stderr, keeping its last non-empty line.
pub(crate) fn last_stderr_line(child: &mut Child) -> Arc<Mutex<String>> {
    let last = Arc::new(Mutex::new(String::new()));
    if let Some(stderr) = child.stderr.take() {
        let last = last.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                let line = line.trim();
                if !line.is_empty() {
                    *last.lock().unwrap_or_else(|e| e.into_inner()) = line.to_string();
                }
            }
        });
    }
    last
}

pub(crate) fn failure(status: ExitStatus, stderr: &Mutex<String>) -> String {
    // Give the stderr reader a moment to take the last line.
    std::thread::sleep(Duration::from_millis(50));
    let line = stderr.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let how = match status.code() {
        Some(code) => format!("it exited with status {code}"),
        None => "it was killed".to_string(),
    };
    if line.is_empty() {
        how
    } else {
        format!("{how}: {line}")
    }
}

/// The local files a paste names, when it is nothing but paths to existing
/// files: what a terminal types when files are dropped on it (absolute or `~/`
/// paths, quoted or backslash-escaped, or `file://` URIs, separated by
/// spaces or newlines). `None` for anything else, which is pasted as text.
pub fn dropped_paths(paste: &str) -> Option<Vec<PathBuf>> {
    let words = split_words(paste)?;
    if words.is_empty() || words.len() > MAX_DROPPED {
        return None;
    }
    words
        .iter()
        .map(|word| {
            let path = match word.strip_prefix("file://") {
                Some(uri) => {
                    let path = uri.strip_prefix("localhost").unwrap_or(uri);
                    PathBuf::from(OsString::from_vec(percent_decode(path)?))
                }
                None => crate::expand_tilde(word),
            };
            (path.is_absolute() && path.is_file()).then_some(path)
        })
        .collect()
}

/// Split shell-style words: whitespace separates, `'…'` and `"…"` quote, and
/// `\` escapes. `None` when a quote is left open.
fn split_words(s: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => {
                            let next = chars.next()?;
                            if !matches!(next, '"' | '\\' | '$' | '`') {
                                word.push('\\');
                            }
                            word.push(next);
                        }
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                in_word = true;
                word.push(chars.next().unwrap_or('\\'));
            }
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(out)
}

/// What to type into a pane for files now at `paths`: each one quoted if it
/// needs it, space-separated, with a trailing space (as a terminal types
/// dropped files, which is how Claude Code recognizes an image to attach).
pub fn typed_paths(paths: &[String]) -> String {
    let mut out = String::new();
    for path in paths {
        let plain = path.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '/' | '.' | '_' | '-' | '+' | ':' | '@' | '%' | ',' | '=' | '~'
                )
        });
        if plain {
            out.push_str(path);
        } else {
            out.push('\'');
            out.push_str(&path.replace('\'', r"'\''"));
            out.push('\'');
        }
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> TransferResponse {
        TransferResponse {
            command: vec!["sh".into(), "-c".into(), script.into()],
            env: Default::default(),
        }
    }

    fn file(name: &str) -> OfferedFile {
        OfferedFile {
            name: name.into(),
            size: 1,
            open: false,
        }
    }

    #[test]
    fn names_must_stay_inside_the_folder() {
        assert_eq!(check_name("report.md").unwrap(), PathBuf::from("report.md"));
        assert_eq!(
            check_name("./img/a.png").unwrap(),
            PathBuf::from("img/a.png")
        );
        assert_eq!(
            check_name("img//a.png/").unwrap(),
            PathBuf::from("img/a.png")
        );
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../../x",
            ".",
            "a\nb",
            "a\x1b[2Jb",
        ] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(check_name(&"x".repeat(256)).is_err());
    }

    #[test]
    fn an_offer_needs_distinct_files_none_inside_another() {
        assert!(check_offer(&[]).is_err());
        assert!(check_offer(&[file("a.md"), file("img/a.png")]).is_ok());
        assert!(check_offer(&[file("a.md"), file("./a.md")]).is_err());
        assert!(check_offer(&[file("img"), file("img/a.png")]).is_err());
        assert!(check_offer(&[file("img/a.png"), file("img")]).is_err());
        assert!(check_offer(&[file("im"), file("img/a.png")]).is_ok());
        assert!(check_offer(&vec![file("x"); MAX_FILES + 1]).is_err());
    }

    #[test]
    fn project_folders_are_usable_names() {
        let base = Path::new("/d");
        assert_eq!(project_dir(base, "vm/dev"), PathBuf::from("/d/vm/dev"));
        assert_eq!(project_dir(base, "web app"), PathBuf::from("/d/web app"));
        assert_eq!(project_dir(base, "../x"), PathBuf::from("/d/_/x"));
        assert_eq!(project_dir(base, "a:b*c"), PathBuf::from("/d/a_b_c"));
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(12 * 1024 + 300), "12 KB");
        assert_eq!(human_size(1_300_000), "1.2 MB");
        assert_eq!(human_size(5 << 40), "5.0 TB");
    }

    #[test]
    fn receiving_writes_exactly_what_was_offered() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("sub/report.md");
        receive(&sh("printf hello"), &dest, 5).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "hello");

        // Sent again, it replaces the file.
        receive(&sh("printf HELLO"), &dest, 5).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "HELLO");

        // Too much, too little, or a failure leave the old file alone and no
        // partial file behind.
        let err = receive(&sh("yes"), &dest, 5).unwrap_err();
        assert!(err.to_string().contains("more than the 5 B"), "{err:#}");
        let err = receive(&sh("printf hi"), &dest, 5).unwrap_err();
        assert!(err.to_string().contains("only 2 B of the 5 B"), "{err:#}");
        let err = receive(&sh("echo no such offer >&2; exit 3"), &dest, 5).unwrap_err();
        assert_eq!(err.to_string(), "it exited with status 3: no such offer");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "HELLO");
        let left: Vec<_> = std::fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![OsString::from("report.md")]);

        let err = receive(&TransferResponse::default(), &dest, 5).unwrap_err();
        assert!(err.to_string().contains("no command"), "{err:#}");
    }

    #[test]
    fn a_transfer_that_stalls_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x");
        let started = Instant::now();
        let err = receive_with(
            &sh("printf ab; exec sleep 30"),
            &dest,
            5,
            Duration::from_millis(300),
        )
        .unwrap_err();
        assert!(err.to_string().contains("nothing moved"), "{err:#}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!dest.exists());
    }

    #[test]
    fn sending_feeds_the_file_and_reports_where_it_went() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("in.bin");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let out = dir.path().join("out.bin");
        let script = format!(
            "cat > '{}'; echo progress >&2; echo; echo /home/dev/inbox/in.bin; echo",
            out.display()
        );
        let at = send(&sh(&script), &src).unwrap();
        assert_eq!(at, "/home/dev/inbox/in.bin");
        assert_eq!(std::fs::read(&out).unwrap(), data);

        let err = send(&sh("cat >/dev/null; echo full >&2; exit 1"), &src).unwrap_err();
        assert_eq!(err.to_string(), "it exited with status 1: full");
        assert_eq!(send(&sh("cat >/dev/null"), &src).unwrap(), "");
    }

    #[test]
    fn dropped_files_are_recognized_and_anything_else_is_text() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a b.png");
        let b = dir.path().join("c'd.txt");
        std::fs::write(&a, "x").unwrap();
        std::fs::write(&b, "y").unwrap();
        let (a_s, b_s) = (a.display().to_string(), b.display().to_string());

        // As gnome-terminal (quoted), kitty/foot (escaped), and as URIs.
        let quoted = format!("'{a_s}' '{}' ", b_s.replace('\'', r"'\''"));
        assert_eq!(dropped_paths(&quoted), Some(vec![a.clone(), b.clone()]));
        let escaped = format!("{}\r{}", a_s.replace(' ', r"\ "), b_s.replace('\'', r"\'"));
        assert_eq!(dropped_paths(&escaped), Some(vec![a.clone(), b.clone()]));
        let uri = format!("file://{}", a_s.replace(' ', "%20"));
        assert_eq!(dropped_paths(&uri), Some(vec![a.clone()]));
        assert_eq!(dropped_paths(&format!("\"{a_s}\"")), Some(vec![a.clone()]));

        // Text, a missing file, a folder, a relative path, an open quote.
        for text in [
            "fix the bug please".to_string(),
            format!("{a_s} and more"),
            dir.path().display().to_string(),
            "Cargo.toml".to_string(),
            format!("'{a_s}"),
            "   ".to_string(),
        ] {
            assert_eq!(dropped_paths(&text), None, "{text:?}");
        }
    }

    #[test]
    fn typed_paths_quote_only_what_needs_it() {
        assert_eq!(
            typed_paths(&["/home/dev/inbox/a.png".into(), "/tmp/a b's.md".into()]),
            r"/home/dev/inbox/a.png '/tmp/a b'\''s.md' "
        );
        // Round trip through the drop parser's word splitting.
        let words = split_words(&typed_paths(&["/x/it's here".into()])).unwrap();
        assert_eq!(words, vec!["/x/it's here".to_string()]);
    }
}
