//! Sign-in callbacks for sessions on other machines.
//!
//! An OAuth sign-in a program runs in a session (Claude Code signing in to an
//! MCP server, say) opens a link whose `redirect_uri` is a loopback address
//! (`http://localhost:<port>/callback`), and listens on that port for the
//! browser to come back with the code. When the session runs on another
//! machine through a session plugin, the browser is here and the port is
//! there, so the callback finds nothing.
//!
//! When such a link is opened from one of a plugin's panes and the plugin
//! advertises `forward`, wrk asks it for a command that reaches the port in
//! the session (`ssh -W 127.0.0.1:<port> <host>`), listens on the same port
//! on this machine ([`Forwards::start`]), and runs that command for each
//! connection the browser makes, piping the connection through it — and only
//! then opens the link. The listener stops once the callback has gone
//! through, or after [`LISTEN_FOR`].

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use wrk_plugin::proto::{ProjectPayload, TransferResponse};

use crate::transfer;

mod app;

/// How long a callback listener waits for the browser.
pub const LISTEN_FOR: Duration = Duration::from_secs(10 * 60);
/// How long the browser has to send a request's head once connected.
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// The most of a request's head read before it is passed on regardless.
const HEAD_LIMIT: usize = 64 * 1024;
/// How long [`port_answers`] waits for a connection.
const PROBE_TIMEOUT: Duration = Duration::from_millis(100);
/// How often a listener looks for connections and for being done.
const POLL: Duration = Duration::from_millis(50);

/// Where a sign-in link sends the browser back to: a port on the loopback
/// interface, and the path there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callback {
    pub port: u16,
    pub path: String,
}

/// The loopback callback of sign-in link `url`: its `redirect_uri` (or
/// `redirect_url`) query parameter, when that is `http(s)://localhost`,
/// `127.0.0.1` or `[::1]` with an explicit port.
pub fn callback_of(url: &str) -> Option<Callback> {
    let lower = url.get(..8)?.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    let query = url.split('#').next()?.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        let key = percent_decode(key)?;
        if key != "redirect_uri" && key != "redirect_url" {
            return None;
        }
        loopback(&percent_decode(value)?)
    })
}

/// `uri` as a [`Callback`] when it names a port on the loopback interface.
fn loopback(uri: &str) -> Option<Callback> {
    let rest = ["http://", "https://"].iter().find_map(|scheme| {
        uri.get(..scheme.len())
            .filter(|s| s.eq_ignore_ascii_case(scheme))
            .map(|_| &uri[scheme.len()..])
    })?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    // A user-info part isn't a callback anyone means.
    if authority.contains('@') {
        return None;
    }
    let (host, port) = authority.rsplit_once(':')?;
    let host = host.to_ascii_lowercase();
    if !matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return None;
    }
    let port: u16 = port.parse().ok().filter(|p| *p != 0)?;
    let path = tail.split(['?', '#']).next().unwrap_or("");
    Some(Callback {
        port,
        path: if path.is_empty() { "/" } else { path }.to_string(),
    })
}

/// Decode `%XX` escapes and `+` (a form-encoded space). `None` when the result
/// isn't UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// A sign-in link opened from a plugin's pane, whose callback wrk forwards.
#[derive(Debug, Clone)]
pub struct Forward {
    pub plugin: String,
    pub project: ProjectPayload,
    /// The session of the pane the link came from.
    pub session_id: Option<String>,
    pub callback: Callback,
    /// The link, opened once the listener is up.
    pub url: String,
    /// Who the callback is for, for messages ("box · fix").
    pub to: String,
}

/// What became of a forwarded callback, for the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// The callback reached the session.
    Passed { to: String },
    /// A connection couldn't be carried to the session.
    Failed { to: String, error: String },
}

/// Where one listener sends its connections, shared with its thread.
struct Target {
    resp: TransferResponse,
    path: String,
    to: String,
    until: Instant,
    /// The callback went through: stop listening.
    done: bool,
    /// The thread still holds the port. Cleared, with the port let go, under
    /// the lock, so [`Forwards::start`] either retargets a live listener or
    /// finds the port free.
    alive: bool,
}

/// The callback listeners wrk is running, one per port.
pub struct Forwards {
    listeners: HashMap<u16, Arc<Mutex<Target>>>,
    notes_tx: Sender<Note>,
    notes: Receiver<Note>,
}

impl Default for Forwards {
    fn default() -> Self {
        let (notes_tx, notes) = channel();
        Forwards {
            listeners: HashMap::new(),
            notes_tx,
            notes,
        }
    }
}

impl Forwards {
    /// Listen on `forward`'s callback port on this machine, carrying each
    /// connection to the session through `resp`'s command. A listener already
    /// on that port is pointed at this session instead.
    pub fn start(&mut self, forward: &Forward, resp: TransferResponse) -> Result<()> {
        self.start_for(forward, resp, LISTEN_FOR)
    }

    fn start_for(
        &mut self,
        forward: &Forward,
        resp: TransferResponse,
        wait: Duration,
    ) -> Result<()> {
        let port = forward.callback.port;
        let target = Target {
            resp,
            path: forward.callback.path.clone(),
            to: forward.to.clone(),
            until: Instant::now() + wait,
            done: false,
            alive: true,
        };
        if let Some(shared) = self.listeners.get(&port) {
            let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
            if current.alive {
                *current = target;
                return Ok(());
            }
        }
        // Binding alone can't tell: std sets `SO_REUSEADDR`, which on macOS
        // (BSD rules) lets a loopback bind shadow a server on the wildcard
        // address, taking its local traffic. Anything answering there means
        // the port is taken.
        if port_answers(port) {
            return Err(anyhow!(
                "listening on port {port} for the sign-in callback: \
                 something on this machine already listens there"
            ));
        }
        let v4 = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
            .with_context(|| format!("listening on port {port} for the sign-in callback"))?;
        // A browser may try `localhost` over IPv6 first; it falls back to
        // IPv4 when nothing listens there.
        let v6 = TcpListener::bind(SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port))).ok();
        let listeners: Vec<TcpListener> = std::iter::once(v4).chain(v6).collect();
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        let shared = Arc::new(Mutex::new(target));
        self.listeners.insert(port, shared.clone());
        let notes = self.notes_tx.clone();
        std::thread::spawn(move || listen(listeners, shared, notes));
        Ok(())
    }

    /// What happened to forwarded callbacks since the last call.
    pub fn take_notes(&mut self) -> Vec<Note> {
        self.listeners
            .retain(|_, shared| shared.lock().unwrap_or_else(|e| e.into_inner()).alive);
        self.notes.try_iter().collect()
    }
}

/// Whether something on this machine accepts connections on loopback `port`.
fn port_answers(port: u16) -> bool {
    [
        SocketAddr::from(([127, 0, 0, 1], port)),
        SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)),
    ]
    .iter()
    .any(|addr| TcpStream::connect_timeout(addr, PROBE_TIMEOUT).is_ok())
}

fn listen(listeners: Vec<TcpListener>, shared: Arc<Mutex<Target>>, notes: Sender<Note>) {
    loop {
        {
            let mut target = shared.lock().unwrap_or_else(|e| e.into_inner());
            if target.done || Instant::now() >= target.until {
                target.alive = false;
                drop(listeners);
                return;
            }
        }
        let mut accepted = false;
        for listener in &listeners {
            match listener.accept() {
                Ok((stream, _)) => {
                    accepted = true;
                    let shared = shared.clone();
                    let notes = notes.clone();
                    std::thread::spawn(move || connection(stream, shared, notes));
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => {}
            }
        }
        if !accepted {
            std::thread::sleep(POLL);
        }
    }
}

/// Carry one browser connection to the session, and note how it went.
fn connection(stream: TcpStream, shared: Arc<Mutex<Target>>, notes: Sender<Note>) {
    let (resp, path, to) = {
        let target = shared.lock().unwrap_or_else(|e| e.into_inner());
        (target.resp.clone(), target.path.clone(), target.to.clone())
    };
    match relay(stream, &resp, &path) {
        Ok(Relayed { callback: true }) => {
            shared.lock().unwrap_or_else(|e| e.into_inner()).done = true;
            let _ = notes.send(Note::Passed { to });
        }
        Ok(_) => {}
        Err(e) => {
            let _ = notes.send(Note::Failed {
                to,
                error: format!("{e:#}"),
            });
        }
    }
}

struct Relayed {
    /// The request was for the callback's path.
    callback: bool,
}

/// Pipe `stream` through `resp`'s command: the request in, the answer back.
fn relay(stream: TcpStream, resp: &TransferResponse, path: &str) -> Result<Relayed> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HEAD_TIMEOUT))?;
    let head = read_head(&stream)?;
    if head.is_empty() {
        // A connection the browser opened and closed unused.
        return Ok(Relayed { callback: false });
    }
    let callback = request_path(&head).is_some_and(|p| p == path);
    stream.set_read_timeout(None)?;

    let mut child = transfer::spawn(resp, Stdio::piped(), Stdio::piped())?;
    let stderr = transfer::last_stderr_line(&mut child);
    let mut stdin = child.stdin.take().expect("piped");
    let mut stdout = child.stdout.take().expect("piped");
    let mut from_browser = stream.try_clone()?;
    let upload = std::thread::spawn(move || {
        if stdin.write_all(&head).is_ok() {
            let _ = std::io::copy(&mut from_browser, &mut stdin);
        }
    });
    let mut to_browser = &stream;
    let answered = std::io::copy(&mut stdout, &mut to_browser).unwrap_or(0);
    // The session closed the connection: so does the browser's side, which
    // also ends the upload.
    let status = finish(&mut child);
    if answered == 0 {
        let why = match status {
            Some(status) if !status.success() => transfer::failure(status, &stderr),
            _ => "nothing answered on that port".to_string(),
        };
        let body = format!("wrk couldn't reach the sign-in callback in its session: {why}\n");
        let _ = to_browser.write_all(
            format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        );
        let _ = stream.shutdown(Shutdown::Both);
        let _ = upload.join();
        return Err(anyhow!("{why}"));
    }
    let _ = stream.shutdown(Shutdown::Both);
    let _ = upload.join();
    Ok(Relayed { callback })
}

/// Wait briefly for `child` to exit once its output ended, else stop it.
fn finish(child: &mut std::process::Child) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Read until the end of the request's head (a blank line), EOF, or
/// [`HEAD_LIMIT`]. Whatever was read is all passed on.
fn read_head(mut stream: &TcpStream) -> Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 4096];
    while head.len() < HEAD_LIMIT && !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e).context("reading the browser's request"),
        }
    }
    Ok(head)
}

/// The path of an HTTP request's request line (no query).
fn request_path(head: &[u8]) -> Option<&str> {
    let line = head.split(|b| *b == b'\n').next()?;
    let line = std::str::from_utf8(line).ok()?;
    let target = line.split_whitespace().nth(1)?;
    target.split(['?', '#']).next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_loopback_redirects() {
        let url = "https://auth.example.com/authorize?response_type=code&client_id=abc\
                   &redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&state=xyz";
        assert_eq!(
            callback_of(url),
            Some(Callback {
                port: 54545,
                path: "/callback".into()
            })
        );
        // Unescaped, 127.0.0.1, no path.
        let url = "https://a.example/oauth?redirect_uri=http://127.0.0.1:8123&x=1#frag";
        assert_eq!(
            callback_of(url),
            Some(Callback {
                port: 8123,
                path: "/".into()
            })
        );
        let url = "https://a.example/o?redirect_url=http%3A%2F%2F%5B%3A%3A1%5D%3A9%2Fcb%3Fa%3Db";
        assert_eq!(
            callback_of(url),
            Some(Callback {
                port: 9,
                path: "/cb".into()
            })
        );
    }

    #[test]
    fn ignores_other_links() {
        for url in [
            "https://github.com/o/r/pull/1",
            "https://a.example/o?redirect_uri=https%3A%2F%2Fconsole.example.com%2Fcallback",
            "https://a.example/o?redirect_uri=http%3A%2F%2Flocalhost%2Fcallback",
            "https://a.example/o?redirect_uri=http%3A%2F%2Flocalhost%3A0%2F",
            "https://a.example/o?redirect_uri=http%3A%2F%2Fevil%40localhost%3A80%2F",
            "https://a.example/o?next=http%3A%2F%2Flocalhost%3A80%2F",
            "file:///etc/passwd?redirect_uri=http://localhost:80/",
            "https://a.example/o?redirect_uri=http%3A%2F%2Flocalhost.evil.com%3A80%2F",
        ] {
            assert_eq!(callback_of(url), None, "{url}");
        }
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("a%20b+c%2"), Some("a b c%2".into()));
        assert_eq!(percent_decode("%zz"), Some("%zz".into()));
        assert_eq!(percent_decode("%ff"), None);
    }

    fn free_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    fn forward(port: u16) -> Forward {
        Forward {
            plugin: "p".into(),
            project: ProjectPayload {
                name: "box".into(),
                path: "/".into(),
                config: Default::default(),
            },
            session_id: Some("s1".into()),
            callback: Callback {
                port,
                path: "/callback".into(),
            },
            url: String::new(),
            to: "box · s1".into(),
        }
    }

    fn command(argv: &[&str]) -> TransferResponse {
        TransferResponse {
            command: argv.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn get(port: u16, path: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
            .unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    fn wait_notes(forwards: &mut Forwards, count: usize) -> Vec<Note> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut notes = Vec::new();
        while notes.len() < count && Instant::now() < deadline {
            notes.extend(forwards.take_notes());
            std::thread::sleep(Duration::from_millis(10));
        }
        notes
    }

    #[test]
    fn carries_the_callback_through_the_command_then_stops() {
        let port = free_port();
        let mut forwards = Forwards::default();
        // `cat` answers each request with itself, as a session's port would
        // answer it.
        forwards.start(&forward(port), command(&["cat"])).unwrap();
        // Something else first: passed on, and the listener stays.
        assert!(get(port, "/favicon.ico").starts_with("GET /favicon.ico HTTP/1.1"));
        let answer = get(port, "/callback?code=c0de&state=xyz");
        assert!(answer.starts_with("GET /callback?code=c0de"), "{answer}");
        assert_eq!(
            wait_notes(&mut forwards, 1),
            [Note::Passed {
                to: "box · s1".into()
            }]
        );
        // Done: the port is let go.
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpListener::bind(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "the listener kept the port");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(forwards.take_notes().is_empty());
        assert!(forwards.listeners.is_empty());
    }

    #[test]
    fn a_failed_connection_tells_the_browser_and_keeps_listening() {
        let port = free_port();
        let mut forwards = Forwards::default();
        forwards
            .start(
                &forward(port),
                command(&[
                    "sh",
                    "-c",
                    "cat >/dev/null; echo 'connect refused' >&2; exit 1",
                ]),
            )
            .unwrap();
        let answer = get(port, "/callback?code=1");
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer}");
        assert!(answer.contains("connect refused"), "{answer}");
        let notes = wait_notes(&mut forwards, 1);
        assert!(
            matches!(&notes[..], [Note::Failed { error, .. }] if error.contains("connect refused")),
            "{notes:?}"
        );
        // Opened again, the listener on the port is pointed at the new
        // command rather than started twice.
        forwards.start(&forward(port), command(&["cat"])).unwrap();
        assert!(get(port, "/callback?code=2").starts_with("GET /callback?code=2"));
        assert_eq!(wait_notes(&mut forwards, 1).len(), 1);
    }

    #[test]
    fn a_busy_port_is_an_error_and_an_idle_listener_expires() {
        let taken = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let mut forwards = Forwards::default();
        assert!(forwards.start(&forward(port), command(&["cat"])).is_err());
        drop(taken);
        // A server on the wildcard address takes the port too: on macOS a
        // loopback bind would succeed over it and shadow it.
        for wildcard in ["0.0.0.0:0", "[::]:0"] {
            let Ok(taken) = TcpListener::bind(wildcard) else {
                continue; // no IPv6 here
            };
            let port = taken.local_addr().unwrap().port();
            let err = forwards
                .start(&forward(port), command(&["cat"]))
                .unwrap_err();
            assert!(
                format!("{err:#}").contains("already listens"),
                "{wildcard}: {err:#}"
            );
            assert!(!forwards.listeners.contains_key(&port));
        }

        let port = free_port();
        forwards
            .start_for(
                &forward(port),
                command(&["cat"]),
                Duration::from_millis(100),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while TcpListener::bind(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "the listener never expired");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
