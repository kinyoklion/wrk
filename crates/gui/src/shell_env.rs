//! The user's shell environment, for a window started from a desktop menu.
//!
//! A launcher (rofi, a desktop's app menu, the `.desktop` entry) starts
//! wrk-gui with the graphical session's environment. That often lacks what
//! the user's shell startup files add, most often `~/.local/bin`, where
//! Claude Code's native installer puts `claude`. Every agent, shell and plugin
//! wrk starts inherits wrk-gui's environment, so `claude` (or anything else
//! found through such a PATH entry) would work in the TUI, started from a
//! terminal, and fail with "not found" in the window.
//!
//! So when stdout isn't a terminal, wrk-gui first runs the user's `$SHELL` as
//! an interactive login shell. That shell runs this binary again with
//! [`PRINT_ENV`] set, which prints the environment it was given between two
//! markers, and wrk-gui adopts it, as VS Code and Zed do. Anything the startup
//! files print around it is skipped. The shell gets [`TIMEOUT`]; on any failure
//! the window keeps the environment it was started with, and says why in a
//! warning on stderr.

use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};

/// Set, to a marker, in the environment of the wrk-gui the shell runs: print
/// the environment between two markers and exit.
const PRINT_ENV: &str = "WRK_GUI_PRINT_ENV";

/// How long the user's shell gets to start up and print.
const TIMEOUT: Duration = Duration::from_secs(5);

/// Not adopted: this module's marker, and the throwaway shell's own
/// bookkeeping (its directory, nesting level and last command).
const SKIP: &[&str] = &[PRINT_ENV, "PWD", "OLDPWD", "SHLVL", "_"];

type Vars = Vec<(OsString, OsString)>;

/// When this process is the one the shell runs (see the module doc), print
/// the environment and return true: `main` then exits.
pub fn print_if_asked() -> bool {
    let Some(marker) = std::env::var_os(PRINT_ENV) else {
        return false;
    };
    let mut out = std::io::stdout().lock();
    // A failed write leaves the markers unmatched, which the parent reports.
    let _ = write_env(&mut out, marker.as_bytes(), std::env::vars_os());
    let _ = out.flush();
    true
}

/// Adopt the login shell's environment when wrk-gui wasn't started from a
/// terminal. Call it before anything else starts a thread: it sets
/// environment variables.
pub fn adopt_when_launched_from_desktop() {
    if std::io::stdout().is_terminal() {
        return;
    }
    let shell = match std::env::var_os("SHELL") {
        Some(shell) if !shell.is_empty() => PathBuf::from(shell),
        _ => {
            log::warn!("not using your shell's environment: SHELL isn't set");
            return;
        }
    };
    let vars = std::env::current_exe()
        .context("finding wrk-gui's own path")
        .and_then(|exe| {
            let args = shell_args(&shell, &exe)
                .ok_or_else(|| anyhow!("can't quote {} for {}", exe.display(), shell.display()))?;
            capture(&shell, &args, &marker(), TIMEOUT)
        });
    match vars {
        Ok(vars) => {
            let vars = adoptable(vars);
            for (name, value) in &vars {
                // SAFETY: called before the window starts, so no other
                // thread reads the environment. The only other threads are
                // `capture`'s, which read a pipe and wait for a child.
                unsafe { std::env::set_var(name, value) };
            }
            log::info!("took {} variables from {}", vars.len(), shell.display());
        }
        Err(e) => log::warn!("not using your shell's environment: {e:#}"),
    }
}

/// The variables to set: all but those in [`SKIP`].
fn adoptable(vars: Vars) -> Vars {
    vars.into_iter()
        .filter(|(name, _)| !SKIP.iter().any(|skip| name == *skip))
        .collect()
}

/// Arguments that make `shell` start as the user's interactive login shell
/// and run `exe`. None for a path the command line can't quote.
fn shell_args(shell: &Path, exe: &Path) -> Option<Vec<OsString>> {
    let exe = exe.to_str()?;
    if exe.contains('\'') {
        return None;
    }
    let quoted = format!("'{exe}'");
    let (flags, command): (&[&str], String) = match shell.file_name().and_then(|name| name.to_str())
    {
        // csh and tcsh take -l only on its own; -i still reads ~/.cshrc
        // (or ~/.tcshrc), where their users set PATH.
        Some("csh" | "tcsh") => (&["-i", "-c"], quoted),
        // Nushell runs a quoted path only as an external command.
        Some("nu") => (&["-l", "-i", "-c"], format!("^{quoted}")),
        // sh, bash, zsh, fish, ksh, …
        _ => (&["-l", "-i", "-c"], quoted),
    };
    Some(
        flags
            .iter()
            .map(OsString::from)
            .chain([OsString::from(command)])
            .collect(),
    )
}

/// A marker the shell's startup files won't print by chance.
fn marker() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!("wrk-gui-env-{}-{nanos}", std::process::id())
}

/// Run `program args` with [`PRINT_ENV`] set to `marker` and return the
/// environment printed between the markers.
///
/// Reading stops at the second marker, not at end of file: a startup file
/// may leave a background process (an agent, a daemon) holding the pipe.
fn capture(program: &Path, args: &[OsString], marker: &str, timeout: Duration) -> Result<Vars> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env(PRINT_ENV, marker)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(home) = std::env::var_os("HOME") {
        command.current_dir(home);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", program.display()))?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0; 8192];
        while let Ok(n @ 1..) = stdout.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });

    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let result = loop {
        if let Some(vars) = parse(&output, marker.as_bytes()) {
            break Ok(vars);
        }
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(chunk) => output.extend_from_slice(&chunk),
            Err(RecvTimeoutError::Timeout) => {
                break Err(anyhow!(
                    "{} didn't print its environment within {} s",
                    program.display(),
                    timeout.as_secs_f32()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                // Its stdout closed; it has usually exited too.
                let status = loop {
                    match child.try_wait() {
                        Ok(Some(status)) => break status.to_string(),
                        Ok(None) if Instant::now() < deadline => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        _ => break "still running".to_string(),
                    }
                };
                break Err(anyhow!(
                    "{} closed its output ({status}) without printing its environment",
                    program.display()
                ));
            }
        }
    };
    if result.is_ok() {
        // The shell may still be running logout files; reap it whenever.
        std::thread::spawn(move || child.wait());
    } else {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

/// `marker NUL`, then `NAME=value NUL` per variable, then `marker NUL`.
fn write_env(
    out: &mut impl Write,
    marker: &[u8],
    vars: impl Iterator<Item = (OsString, OsString)>,
) -> std::io::Result<()> {
    out.write_all(marker)?;
    out.write_all(b"\0")?;
    for (name, value) in vars {
        out.write_all(name.as_bytes())?;
        out.write_all(b"=")?;
        out.write_all(value.as_bytes())?;
        out.write_all(b"\0")?;
    }
    out.write_all(marker)?;
    out.write_all(b"\0")
}

/// The variables [`write_env`] wrote somewhere in `output`, or None until both
/// markers are there.
fn parse(output: &[u8], marker: &[u8]) -> Option<Vars> {
    let mut start = marker.to_vec();
    start.push(0);
    let at = output
        .windows(start.len())
        .position(|window| window == start.as_slice())?;
    let mut vars = Vec::new();
    let mut rest = &output[at + start.len()..];
    loop {
        let end = rest.iter().position(|&b| b == 0)?;
        let field = &rest[..end];
        rest = &rest[end + 1..];
        if field == marker {
            return Some(vars);
        }
        if let Some(eq) = field.iter().position(|&b| b == b'=')
            && eq > 0
        {
            vars.push((
                OsString::from_vec(field[..eq].to_vec()),
                OsString::from_vec(field[eq + 1..].to_vec()),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(s: &str) -> OsString {
        s.into()
    }

    fn strings(args: Option<Vec<OsString>>) -> Option<Vec<String>> {
        args.map(|args| args.into_iter().map(|a| a.into_string().unwrap()).collect())
    }

    #[test]
    fn it_starts_each_shell_as_an_interactive_login_shell() {
        let exe = Path::new("/usr/bin/wrk-gui");
        let args = |shell: &str| strings(shell_args(Path::new(shell), exe));
        let usual = Some(vec![
            "-l".to_string(),
            "-i".into(),
            "-c".into(),
            "'/usr/bin/wrk-gui'".into(),
        ]);
        assert_eq!(args("/run/current-system/sw/bin/zsh"), usual);
        assert_eq!(args("/bin/bash"), usual);
        assert_eq!(args("/usr/bin/fish"), usual);
        assert_eq!(
            args("/usr/bin/tcsh"),
            Some(vec!["-i".into(), "-c".into(), "'/usr/bin/wrk-gui'".into()])
        );
        assert_eq!(
            args("/usr/bin/nu").unwrap().last().unwrap(),
            "^'/usr/bin/wrk-gui'"
        );
        assert_eq!(
            shell_args(Path::new("/bin/zsh"), Path::new("/opt/it's/wrk-gui")),
            None,
            "a quote in the path can't be quoted the same way for every shell"
        );
    }

    #[test]
    fn it_finds_the_environment_between_the_markers() {
        let vars = vec![
            (os("PATH"), os("/home/u/.local/bin:/usr/bin")),
            (os("EQUALS"), os("a=b=c")),
            (os("MULTI"), os("one\ntwo")),
            (os("EMPTY"), os("")),
            (
                OsString::from_vec(b"RAW".to_vec()),
                OsString::from_vec(vec![0xff, b'x']),
            ),
        ];
        let mut out = b"Last login: today\nwelcome\0 to zsh\n".to_vec();
        write_env(&mut out, b"MARK", vars.clone().into_iter()).unwrap();
        out.extend_from_slice(b"logout\n");
        assert_eq!(parse(&out, b"MARK"), Some(vars));
    }

    #[test]
    fn it_waits_for_both_markers() {
        let mut out = Vec::new();
        write_env(&mut out, b"MARK", [(os("A"), os("1"))].into_iter()).unwrap();
        for cut in 0..out.len() {
            assert_eq!(parse(&out[..cut], b"MARK"), None, "cut at {cut}");
        }
        assert_eq!(parse(b"no markers at all\n", b"MARK"), None);
        let mut empty = Vec::new();
        write_env(&mut empty, b"MARK", std::iter::empty()).unwrap();
        assert_eq!(parse(&empty, b"MARK"), Some(vec![]));
    }

    /// Run `script` with `sh -c` the way `capture` runs the shell: it stands
    /// in for the startup files plus the wrk-gui the shell runs, printing the
    /// variables in `print` the way [`write_env`] does.
    fn run(script: &str, timeout: Duration) -> Result<Vars> {
        capture(
            Path::new("sh"),
            &[os("-c"), os(script)],
            "test-marker",
            timeout,
        )
    }

    const PRINT: &str = r#"printf '%s\0' "$WRK_GUI_PRINT_ENV" "PATH=$PATH" "FROM_RC=$FROM_RC" "$WRK_GUI_PRINT_ENV""#;

    #[test]
    fn it_takes_what_the_startup_files_set() {
        let script = format!(
            "echo 'Welcome!'; export FROM_RC='set by rc'; export PATH=\"/home/u/.local/bin:$PATH\"; {PRINT}; echo bye"
        );
        let vars = run(&script, Duration::from_secs(10)).unwrap();
        let get = |name: &str| {
            vars.iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.to_str().unwrap().to_string())
        };
        assert_eq!(get("FROM_RC").as_deref(), Some("set by rc"));
        assert!(get("PATH").unwrap().starts_with("/home/u/.local/bin:"));
    }

    #[test]
    fn it_doesnt_wait_for_a_background_process_holding_the_pipe() {
        // The startup files left something running with the shell's stdout.
        let script = format!("sleep 5 & {PRINT}");
        let started = Instant::now();
        let vars = run(&script, Duration::from_secs(10)).unwrap();
        assert!(!vars.is_empty());
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "read until the marker, not until end of file"
        );
    }

    #[test]
    fn it_gives_up_on_a_shell_that_hangs_or_prints_nothing() {
        let started = Instant::now();
        let err = run("sleep 30", Duration::from_millis(300)).unwrap_err();
        assert!(err.to_string().contains("didn't print"), "{err:#}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "killed, not waited for"
        );

        let err = run(
            "echo 'tmux: not a terminal'; exit 3",
            Duration::from_secs(10),
        )
        .unwrap_err();
        assert!(err.to_string().contains("exit status: 3"), "{err:#}");
    }

    #[test]
    fn it_skips_the_throwaway_shells_bookkeeping() {
        let vars = adoptable(vec![
            (os("PWD"), os("/home/u")),
            (os("OLDPWD"), os("/")),
            (os("SHLVL"), os("2")),
            (os("_"), os("/usr/bin/wrk-gui")),
            (os(PRINT_ENV), os("marker")),
            (os("PATH"), os("/home/u/.local/bin:/usr/bin")),
        ]);
        assert_eq!(vars, vec![(os("PATH"), os("/home/u/.local/bin:/usr/bin"))]);
    }
}
