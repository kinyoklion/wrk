//! The app's side of file transfers: the prompts for an offer and a drop,
//! the send-files dialog, and what to do with a finished transfer.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use wrk_plugin::proto::{Offer, OfferOutcome, OfferedFile, OfferedResult};

use super::received::ReceivedFile;
use super::{
    OfferFrom, Outgoing, PaneRef, Pending, PendingDrop, PendingOffer, check_name, check_offer,
    human_size, project_dir, tilde, typed_paths,
};
use crate::ui::ModalState;
use crate::ui::modal::SendFilesModal;
use crate::ui::prompt::PromptModal;
use crate::ui::received::{ReceivedListModal, ReceivedRow};
use crate::{App, Focus, plugin, push_error};

/// How many files a prompt lists before summing up the rest.
const LISTED: usize = 10;

/// The longest `expires_in` wrk takes (a day), so a huge one can't overflow
/// the clock.
const MAX_EXPIRES_IN: u64 = 24 * 60 * 60;

/// Who an offer is from, as [`App::offer_sender`] found it.
struct OfferSender {
    /// The project's key.
    key: String,
    /// Whom `fetch` and `offer_ended` go to.
    source: OfferFrom,
    /// The sender as the prompt's title names it: the tab, or the shell.
    who: String,
    /// The sender for messages: project and tab, or the project's shell.
    from: String,
}

/// Why wrk won't ask about an offer, and whom to tell (when wrk can tell
/// which plugin sent it).
struct Refusal {
    why: String,
    source: Option<OfferFrom>,
}

impl Refusal {
    fn new(why: impl Into<String>, source: Option<OfferFrom>) -> Box<Self> {
        Box::new(Refusal {
            why: why.into(),
            source,
        })
    }
}

impl App {
    /// A plugin offered files from one of its tabs or a project's shell:
    /// check them and ask, or refuse (telling the plugin, when it's known).
    pub(crate) fn handle_offer(&mut self, offer: Offer) {
        let expires_at = offer
            .expires_in
            .map(|secs| Instant::now() + Duration::from_secs(secs.min(MAX_EXPIRES_IN)));
        let sender = match self.offer_sender(&offer) {
            Ok(sender) => sender,
            Err(refusal) => {
                let Refusal { why, source } = *refusal;
                push_error(&mut self.error, why.clone());
                if let Some(source) = source {
                    self.end_offer(
                        source,
                        offer.offer,
                        OfferOutcome::Refused,
                        Some(why),
                        Vec::new(),
                    );
                }
                return;
            }
        };
        let OfferSender {
            key,
            source,
            who,
            from,
        } = sender;
        let paths = match check_offer(&offer.files) {
            Ok(paths) => paths,
            Err(e) => {
                let why = format!("{from}: refused the files it offered: {e}");
                push_error(&mut self.error, why.clone());
                self.end_offer(
                    source,
                    offer.offer,
                    OfferOutcome::Refused,
                    Some(why),
                    Vec::new(),
                );
                return;
            }
        };
        let label = self.project_label(&key);
        let dir = project_dir(&self.settings.receive_dir(), &key);
        let total: u64 = offer.files.iter().map(|f| f.size).sum();
        let title = format!(
            "{who} wants to send you {} ({})",
            count(offer.files.len(), "file"),
            human_size(total)
        );
        let mut lines = file_lines(offer.files.iter().zip(&paths).map(|(file, path)| {
            (
                file.name.clone(),
                file.size,
                offered_note(file, &dir.join(path)),
            )
        }));
        lines.push(String::new());
        lines.push(format!("into {}", tilde(&dir)));
        let accept = if offer.files.iter().any(|f| f.open) {
            "receive and open"
        } else {
            "receive"
        };
        let pending = Pending::Offer(PendingOffer {
            source,
            offer,
            dir,
            from,
        });
        let mut prompt = PromptModal::wrk(label, title, lines, accept, "decline", pending);
        prompt.expires_at = expires_at;
        self.prompts.push_back(prompt);
        self.tick_prompts();
    }

    /// Who an offer is from: an open plugin tab it names, or the remote
    /// shell of the project it names. Otherwise why wrk won't ask, and whom
    /// to tell (when wrk can tell which plugin sent it).
    fn offer_sender(&self, offer: &Offer) -> std::result::Result<OfferSender, Box<Refusal>> {
        match (offer.tab.is_empty(), offer.project.is_empty()) {
            (false, true) => self.offer_from_tab(&offer.tab),
            (true, false) => self.offer_from_shell(&offer.project),
            (named_tab, _) => {
                // Whom to tell: whichever one it names that wrk knows.
                let known = |found: std::result::Result<OfferSender, Box<Refusal>>| match found {
                    Ok(sender) => Some(sender.source),
                    Err(refusal) => refusal.source,
                };
                let source = known(self.offer_from_tab(&offer.tab))
                    .or_else(|| known(self.offer_from_shell(&offer.project)));
                let why = if named_tab {
                    "files were offered without naming a tab or a project"
                } else {
                    "files were offered naming both a tab and a project"
                };
                Err(Refusal::new(why, source))
            }
        }
    }

    fn offer_from_tab(&self, status_id: &str) -> std::result::Result<OfferSender, Box<Refusal>> {
        let found = self.sessions.iter().find_map(|(key, session)| {
            session
                .claude_tabs()
                .find(|t| t.status_id == status_id)
                .map(|t| (key.clone(), t.session_id.clone(), t.name.clone()))
        });
        let Some((key, session_id, tab)) = found else {
            return Err(Refusal::new(
                "files were offered for a tab that isn't open",
                self.plugin_tabs.get(status_id).cloned(),
            ));
        };
        let from = format!("{} · {tab}", self.project_label(&key));
        let project = self
            .project(&key)
            .ok_or_else(|| Refusal::new(format!("{from}: its project is gone"), None))?;
        let plugin = project.plugin.clone().ok_or_else(|| {
            Refusal::new(
                format!("{from}: files were offered for a tab no plugin runs"),
                None,
            )
        })?;
        Ok(OfferSender {
            source: OfferFrom {
                plugin,
                project: plugin::payload(project),
                session_id,
            },
            key,
            who: tab,
            from,
        })
    }

    fn offer_from_shell(&self, key: &str) -> std::result::Result<OfferSender, Box<Refusal>> {
        let Some(project) = self.project(key) else {
            return Err(Refusal::new(
                format!("files were offered for project '{key}', which wrk doesn't have"),
                None,
            ));
        };
        let label = self.project_label(key);
        let from = format!("{label}'s shell");
        let Some(plugin) = project.plugin.clone() else {
            return Err(Refusal::new(
                format!("{from}: files were offered for a project no plugin runs"),
                None,
            ));
        };
        let session = self.sessions.get(key);
        let source = OfferFrom {
            plugin,
            project: plugin::payload(project),
            session_id: session.and_then(|s| s.shell_for.clone()),
        };
        match session {
            Some(s) if s.shell.is_some() && s.shell_remote => Ok(OfferSender {
                key: key.to_string(),
                source,
                who: from.clone(),
                from,
            }),
            Some(s) if s.shell.is_some() => Err(Refusal::new(
                format!("{from}: files were offered from a shell that runs on this machine"),
                Some(source),
            )),
            _ => Err(Refusal::new(
                format!("{from}: files were offered from a shell that isn't open"),
                Some(source),
            )),
        }
    }

    /// Tell the plugin an offer ended (best-effort; it may not know how to
    /// hear it).
    fn end_offer(
        &mut self,
        source: OfferFrom,
        offer: String,
        outcome: OfferOutcome,
        error: Option<String>,
        files: Vec<OfferedResult>,
    ) {
        let job = plugin::Job::OfferEnded {
            project: source.project,
            session_id: source.session_id,
            offer,
            outcome,
            error,
            files,
        };
        self.plugins.submit(&source.plugin, job);
    }

    /// Act on the answer to one of wrk's own prompts.
    pub(crate) fn settle_prompt(&mut self, pending: Pending, accepted: bool) {
        match pending {
            Pending::Offer(offer) if accepted => self.start_receive(offer),
            Pending::Offer(offer) => {
                self.info = Some(format!("declined the files {} offered", offer.from));
                let id = offer.offer.offer;
                self.end_offer(offer.source, id, OfferOutcome::Declined, None, Vec::new());
            }
            Pending::Drop(drop) if accepted => self.start_send(drop.send),
            Pending::Drop(drop) => {
                self.paste_into(&drop.send.project.name, &drop.send.target, &drop.text);
            }
        }
    }

    /// One of wrk's own prompts went unanswered past its time.
    pub(crate) fn expire_prompt(&mut self, pending: Pending) {
        match pending {
            Pending::Offer(offer) => {
                self.info = Some(format!(
                    "{} took back the files it offered (no answer in time)",
                    offer.from
                ));
                let id = offer.offer.offer;
                self.end_offer(offer.source, id, OfferOutcome::Expired, None, Vec::new());
            }
            // Drops never expire; were one to, it's as if declined.
            Pending::Drop(drop) => self.settle_prompt(Pending::Drop(drop), false),
        }
    }

    fn start_receive(&mut self, offer: PendingOffer) {
        let files: Vec<(OfferedFile, PathBuf)> = offer
            .offer
            .files
            .into_iter()
            .filter_map(|file| {
                let path = offer.dir.join(check_name(&file.name).ok()?);
                Some((file, path))
            })
            .collect();
        self.info = Some(format!(
            "receiving {} from {}…",
            count(files.len(), "file"),
            offer.from
        ));
        let job = plugin::Job::Receive {
            project: offer.source.project,
            session_id: offer.source.session_id,
            offer: offer.offer.offer,
            files,
        };
        self.plugins.submit(&offer.source.plugin, job);
    }

    /// An offer's files arrived (or didn't): say where, record them in the
    /// received files list, open the ones the offer asked to open (listed
    /// under the tab of `source.session_id`, the session that sent them), and
    /// tell the plugin how each one went.
    pub(crate) fn finish_receive(
        &mut self,
        source: OfferFrom,
        offer: String,
        files: Vec<(OfferedFile, PathBuf, Result<()>)>,
    ) {
        let project = source.project.name.clone();
        let project = project.as_str();
        let session_id = source.session_id.clone();
        let mut saved = Vec::new();
        let mut results = Vec::new();
        let mut opened = 0;
        let tab_name = session_id
            .as_deref()
            .and_then(|id| {
                let open = self.sessions.get(project).and_then(|s| {
                    s.claude_tabs()
                        .find(|t| t.session_id.as_deref() == Some(id))
                        .map(|t| t.name.clone())
                });
                open.or_else(|| self.project(project)?.session_names.get(id).cloned())
            })
            .unwrap_or_default();
        for (file, path, result) in files {
            let mut outcome = OfferedResult {
                name: file.name.clone(),
                ..Default::default()
            };
            if let Err(e) = result {
                push_error(&mut self.error, format!("receiving {}: {e:#}", file.name));
                outcome.error = Some(format!("{e:#}"));
                results.push(outcome);
                continue;
            }
            outcome.path = Some(path.to_string_lossy().into_owned());
            self.received.record(ReceivedFile {
                path: path.clone(),
                project: project.to_string(),
                session_id: session_id.clone(),
                tab_name: tab_name.clone(),
                size: file.size,
                received_at: crate::prs::now_secs(),
            });
            if file.open && self.sessions.contains_key(project) {
                if std::fs::read(&path).is_ok_and(|bytes| std::str::from_utf8(&bytes).is_ok()) {
                    match self.add_document(project, path.clone(), session_id.clone()) {
                        Ok(()) => {
                            opened += 1;
                            outcome.opened = true;
                        }
                        Err(e) => {
                            push_error(&mut self.error, format!("opening {}: {e:#}", file.name))
                        }
                    }
                } else {
                    push_error(
                        &mut self.error,
                        format!("{} isn't text, so it was saved but not opened", file.name),
                    );
                }
            }
            results.push(outcome);
            saved.push(path);
        }
        if !saved.is_empty()
            && let Err(e) = self.received.save()
        {
            push_error(
                &mut self.error,
                format!("saving the received files list: {e:#}"),
            );
        }
        self.refresh_received_list();
        let dir = project_dir(&self.settings.receive_dir(), project);
        self.info = match saved.as_slice() {
            [] => None,
            [one] => Some(format!("received {}", tilde(one))),
            many => Some(format!(
                "received {} in {}{}",
                count(many.len(), "file"),
                tilde(&dir),
                if opened > 0 {
                    format!(", opened {opened}")
                } else {
                    String::new()
                }
            )),
        };
        self.end_offer(source, offer, OfferOutcome::Received, None, results);
    }

    /// The focused pane, if it's a plugin's and the plugin takes files: where
    /// a drop or the send-files key sends them. Otherwise, why not.
    fn send_target(&self) -> std::result::Result<Outgoing, String> {
        let key = self
            .active_project_name
            .clone()
            .ok_or("open a plugin's project first")?;
        let project = self.project(&key).ok_or("open a plugin's project first")?;
        let plugin = project
            .plugin
            .clone()
            .ok_or("this project's files are already on this machine")?;
        if !self.plugins.caps(&plugin).is_some_and(|c| c.put) {
            return Err(format!("plugin '{plugin}' can't receive files"));
        }
        let session = self.sessions.get(&key).ok_or("open the project first")?;
        let label = self.project_label(&key);
        let (target, session_id, to) = match self.focus {
            Focus::Claude => {
                let tab = session
                    .active_claude_tab()
                    .filter(|t| t.pane.is_some())
                    .ok_or("focus a running tab or the shell first")?;
                (
                    PaneRef::Agent(tab.status_id.clone()),
                    tab.session_id.clone(),
                    format!("{label} · {}", tab.name),
                )
            }
            Focus::Shell if session.shell.is_some() && session.shell_remote => (
                PaneRef::Shell,
                session.shell_for.clone(),
                format!("{label}'s shell"),
            ),
            Focus::Shell => return Err("this shell runs on this machine".into()),
            Focus::Projects => return Err("focus a running tab or the shell first".into()),
        };
        Ok(Outgoing {
            plugin,
            project: plugin::payload(project),
            session_id,
            target,
            files: Vec::new(),
            to,
        })
    }

    /// A paste into the focused pane: if it is files dropped on a plugin's
    /// pane that takes them, ask whether to send them (and return true);
    /// anything else is the caller's to paste.
    pub(crate) fn offer_drop(&mut self, paste: &str) -> bool {
        let Ok(mut send) = self.send_target() else {
            return false;
        };
        let Some(files) = super::dropped_paths(paste) else {
            return false;
        };
        let sizes: Vec<u64> = files
            .iter()
            .map(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0))
            .collect();
        let title = format!(
            "send {} ({}) to {}?",
            count(files.len(), "file"),
            human_size(sizes.iter().sum()),
            send.to
        );
        // Files from one folder are listed by name, with the folder once.
        let folder = files[0]
            .parent()
            .filter(|dir| files.iter().all(|f| f.parent() == Some(*dir)));
        let shown = |f: &PathBuf| match (folder, f.file_name()) {
            (Some(_), Some(name)) => name.to_string_lossy().into_owned(),
            _ => tilde(f),
        };
        let mut lines = file_lines(
            files
                .iter()
                .zip(&sizes)
                .map(|(f, size)| (shown(f), *size, String::new())),
        );
        lines.push(String::new());
        if let Some(dir) = folder {
            lines.push(format!("from {}", tilde(dir)));
        }
        lines.push("Their paths there are typed into the pane.".into());
        let source = self.project_label(&send.project.name);
        send.files = files;
        let pending = Pending::Drop(PendingDrop {
            send,
            text: paste.to_string(),
        });
        self.prompts.push_back(PromptModal::wrk(
            source,
            title,
            lines,
            "send",
            "paste as text",
            pending,
        ));
        self.tick_prompts();
        true
    }

    /// The send-files key: open the dialog for the focused pane, or say why
    /// there's nowhere to send to.
    pub(crate) fn open_send_files(&mut self) {
        match self.send_target() {
            Ok(send) => self.modal = Some(ModalState::SendFiles(SendFilesModal::new(send))),
            Err(why) => self.info = Some(format!("can't send files here: {why}")),
        }
    }

    /// The send-files dialog's Enter: send what it names, or say what's wrong
    /// (the dialog stays open).
    pub(crate) fn submit_send_files(&mut self) {
        let Some(ModalState::SendFiles(m)) = &self.modal else {
            return;
        };
        let base = self
            .project(&m.send.project.name)
            .map(|p| p.path.clone())
            .unwrap_or_else(crate::remote::home_dir);
        match local_files(&m.path_input, &base) {
            Ok(files) => {
                let Some(ModalState::SendFiles(m)) = self.modal.take() else {
                    return;
                };
                let mut send = m.send;
                send.files = files;
                self.start_send(send);
            }
            Err(e) => {
                if let Some(ModalState::SendFiles(m)) = self.modal.as_mut() {
                    m.error = Some(e.to_string());
                }
            }
        }
    }

    fn start_send(&mut self, send: Outgoing) {
        self.info = Some(format!(
            "sending {} to {}…",
            count(send.files.len(), "file"),
            send.to
        ));
        let plugin = send.plugin.clone();
        self.plugins.submit(&plugin, plugin::Job::Put(send));
    }

    /// Files went into a session (or didn't): type the paths they have there
    /// into the pane they were for.
    pub(crate) fn finish_send(&mut self, send: Outgoing, results: Vec<Result<String>>) {
        let mut at = Vec::new();
        let mut sent = 0;
        for (path, result) in send.files.iter().zip(results) {
            match result {
                Ok(remote) => {
                    sent += 1;
                    if !remote.is_empty() {
                        at.push(remote);
                    }
                }
                Err(e) => push_error(&mut self.error, format!("sending {}: {e:#}", tilde(path))),
            }
        }
        if sent == 0 {
            return;
        }
        let typed =
            !at.is_empty() && self.paste_into(&send.project.name, &send.target, &typed_paths(&at));
        self.info = Some(match (typed, at.as_slice()) {
            (false, [one]) => format!("sent to {}: {one}", send.to),
            _ => format!("sent {} to {}", count(sent, "file"), send.to),
        });
    }

    /// Paste `text` into one of a project's panes, if it's still running.
    fn paste_into(&mut self, project: &str, target: &PaneRef, text: &str) -> bool {
        let Some(session) = self.sessions.get_mut(project) else {
            return false;
        };
        let pane = match target {
            PaneRef::Agent(id) => session
                .claude_tabs_mut()
                .find(|t| t.status_id == *id)
                .and_then(|t| t.pane.as_mut()),
            PaneRef::Shell => session.shell.as_mut(),
        };
        let Some(pane) = pane else {
            return false;
        };
        let bytes = crate::paste_bytes(pane, &crate::normalize_paste(text));
        let _ = pane.write(&bytes);
        pane.scroll_to_bottom();
        true
    }
}

/// The local files a send-files input names: shell-style words, each `~/…`,
/// absolute, or relative to `base`, and each an existing file.
fn local_files(input: &str, base: &Path) -> Result<Vec<PathBuf>> {
    let words = super::split_words(input).ok_or_else(|| anyhow!("a quote isn't closed"))?;
    if words.is_empty() {
        bail!("enter the files to send");
    }
    words
        .iter()
        .map(|word| {
            let path = crate::expand_tilde(word);
            let path = if path.is_absolute() {
                path
            } else {
                base.join(path)
            };
            if path.is_dir() {
                bail!("{} is a folder; send the files in it", tilde(&path));
            }
            if !path.is_file() {
                bail!("there's no file at {}", tilde(&path));
            }
            Ok(path)
        })
        .collect()
}

/// `n` of `thing`s: "1 file", "3 files".
fn count(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

/// What a prompt says beside an offered file.
fn offered_note(file: &OfferedFile, dest: &Path) -> String {
    let mut notes = Vec::new();
    if file.open {
        notes.push("opens");
    }
    if dest.exists() {
        notes.push("replaces yours");
    }
    notes.join(", ")
}

/// A prompt's list of files: name, size, and a note, in columns, the first
/// [`LISTED`] of them and then the rest summed up.
fn file_lines(files: impl Iterator<Item = (String, u64, String)>) -> Vec<String> {
    let files: Vec<_> = files.collect();
    let shown = &files[..files.len().min(LISTED)];
    let width = shown
        .iter()
        .map(|(name, ..)| name.chars().count())
        .max()
        .unwrap_or(0)
        .min(48);
    let mut lines: Vec<String> = shown
        .iter()
        .map(|(name, size, note)| {
            let line = format!("{name:<width$}  {:>7}", human_size(*size));
            if note.is_empty() {
                line
            } else {
                format!("{line}  {note}")
            }
        })
        .collect();
    let rest = &files[shown.len()..];
    if !rest.is_empty() {
        let size: u64 = rest.iter().map(|(_, size, _)| size).sum();
        lines.push(format!("…and {} more ({})", rest.len(), human_size(size)));
    }
    lines
}

impl App {
    /// `Alt+j`: the list of files sessions sent here.
    pub(crate) fn open_received_list(&mut self) {
        self.modal = Some(ModalState::ReceivedFiles(ReceivedListModal::default()));
        self.refresh_received_list();
    }

    /// Rebuild the open received files list from the store.
    pub(crate) fn refresh_received_list(&mut self) {
        if !matches!(self.modal, Some(ModalState::ReceivedFiles(_))) {
            return;
        }
        let rows: Vec<ReceivedRow> = self
            .received
            .files
            .iter()
            .map(|file| ReceivedRow {
                project: self.project_label(&file.project),
                session: file.tab_name.clone(),
                exists: file.path.exists(),
                file: file.clone(),
            })
            .collect();
        if let Some(ModalState::ReceivedFiles(m)) = self.modal.as_mut() {
            m.set_rows(rows, crate::prs::now_secs());
        }
    }

    /// A key in the open received files list.
    pub(crate) fn received_list_key(&mut self, key: KeyEvent, body: Rect) {
        let Some(ModalState::ReceivedFiles(m)) = self.modal.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if m.filtering {
            match key.code {
                KeyCode::Esc => {
                    m.query.clear();
                    m.filtering = false;
                    m.clamp();
                }
                KeyCode::Enter => m.filtering = false,
                KeyCode::Up => m.select_prev(),
                KeyCode::Down => m.select_next(),
                _ => {
                    if m.query.handle_key(key) == crate::ui::input::Edit::Changed {
                        m.selected = 0;
                        m.clamp();
                    }
                }
            }
            return;
        }
        let row = m.selected_row().cloned();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.modal = None,
            KeyCode::Up | KeyCode::Char('k') => m.select_prev(),
            KeyCode::Down | KeyCode::Char('j') => m.select_next(),
            KeyCode::Char('p') if ctrl => m.select_prev(),
            KeyCode::Char('n') if ctrl => m.select_next(),
            KeyCode::Char('/') => m.filtering = true,
            KeyCode::Enter | KeyCode::Char('o') => {
                if let Some(row) = row.filter(|r| self.still_there(r)) {
                    crate::open_url(&row.file.path.to_string_lossy());
                    self.info = Some(format!("opening {}", tilde(&row.file.path)));
                }
            }
            KeyCode::Char('r') => {
                if let Some(row) = row.filter(|r| self.still_there(r)) {
                    super::received::reveal(&row.file.path);
                    self.info = Some(format!("revealing {}", tilde(&row.file.path)));
                }
            }
            KeyCode::Char('v') => {
                if let Some(row) = row.filter(|r| self.still_there(r)) {
                    self.view_received(&row.file, body);
                }
            }
            KeyCode::Char('y') => {
                if let Some(row) = row {
                    let path = row.file.path.to_string_lossy().into_owned();
                    crate::copy_to_clipboard(&path);
                    self.info = Some(format!("copied {path}"));
                }
            }
            KeyCode::Char('d') => {
                if let Some(row) = row {
                    self.received.forget(&row.file.path);
                    if let Err(e) = self.received.save() {
                        push_error(
                            &mut self.error,
                            format!("saving the received files list: {e:#}"),
                        );
                    }
                    self.info = Some(format!("forgot {}; the file stays", row.name()));
                    self.refresh_received_list();
                }
            }
            _ => {}
        }
    }

    /// Whether `row`'s file is still there; says so in the status bar if not.
    fn still_there(&mut self, row: &ReceivedRow) -> bool {
        if row.file.path.exists() {
            return true;
        }
        self.info = Some(format!("{} is gone", tilde(&row.file.path)));
        false
    }

    /// Open a received text file as a document in the project that sent it
    /// (the shown one if that project is gone), under the tab that sent it.
    fn view_received(&mut self, file: &ReceivedFile, body: Rect) {
        if !std::fs::read(&file.path).is_ok_and(|b| std::str::from_utf8(&b).is_ok()) {
            self.info = Some(format!(
                "{} isn't text; Enter opens it with its app",
                tilde(&file.path)
            ));
            return;
        }
        let (project, opened_by) = if self.project(&file.project).is_some() {
            (file.project.clone(), file.session_id.clone())
        } else if let Some(active) = self.active_project_name.clone() {
            (active, None)
        } else {
            self.info = Some("open a project first".into());
            return;
        };
        self.modal = None;
        self.hide_widget();
        self.open_project(&project, None, body);
        if let Err(e) = self.add_document(&project, file.path.clone(), opened_by) {
            push_error(
                &mut self.error,
                format!("opening {}: {e:#}", tilde(&file.path)),
            );
        }
        self.focus = Focus::Claude;
        self.refresh_sidebar();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    use crate::api::tests::{BODY, open_app, screen, wait_for};
    use crate::ipc::{self, Reply};
    use crate::plugin::{Capabilities, PluginHost};
    use crate::settings::PluginConfig;
    use crate::{Tab, transfer};

    /// [`open_app`]'s project `p` as plugin `p`'s, served by an in-process
    /// fake plugin with `caps`, receiving into `<dir>/recv`.
    fn plugin_app(dir: &Path, caps: Capabilities) -> App {
        let mut app = open_app(dir);
        app.store.projects[0].plugin = Some("p".into());
        app.settings.transfer.dir = Some(dir.join("recv").display().to_string());
        let socket = dir.join("p.sock");
        let _ = crate::plugin::tests::spawn_fake(&socket, caps);
        let config = PluginConfig {
            socket: Some(socket.display().to_string()),
            command: None,
            startup_timeout: Some(5),
            request_timeout: Some(5),
        };
        app.plugins = PluginHost::new(BTreeMap::from([("p".to_string(), config)]), dir.into());
        app.plugins.learn_caps("p", caps);
        app
    }

    /// Wait for the next plugin job to finish, and apply it.
    fn finish_job(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(event) = app.plugins.try_recv() {
                app.handle_plugin_event(event, BODY);
                return;
            }
            assert!(Instant::now() < deadline, "the plugin job never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// Answer the prompt on screen.
    fn answer(app: &mut App, yes: bool) {
        let Some(ModalState::Prompt(mut m)) = app.modal.take() else {
            panic!("no prompt is up");
        };
        let pending = m.answer(yes).expect("one of wrk's own prompts");
        app.settle_prompt(pending, yes);
    }

    /// One `offer_ended`: outcome, session id, error, files.
    type Ended = (
        OfferOutcome,
        Option<String>,
        Option<String>,
        Vec<OfferedResult>,
    );

    /// The `offer_ended` requests the fake plugin of [`plugin_app`] got,
    /// waiting for at least `count`, as (outcome, session id, error, files).
    fn ended(dir: &Path, count: usize) -> Vec<Ended> {
        crate::plugin::tests::offers_ended(&dir.join("p.sock"), count)
            .into_iter()
            .map(|request| match request {
                wrk_plugin::proto::Request::OfferEnded {
                    project,
                    session_id,
                    offer,
                    outcome,
                    error,
                    files,
                } => {
                    assert_eq!((project.name.as_str(), offer.as_str()), ("p", "o1"));
                    (outcome, session_id, error, files)
                }
                other => panic!("{other:?}"),
            })
            .collect()
    }

    fn offer(files: &[(&str, u64, bool)]) -> ipc::Request {
        ipc::Request::Offer(Offer {
            tab: "t-main".into(),
            offer: "o1".into(),
            files: files
                .iter()
                .map(|(name, size, open)| OfferedFile {
                    name: name.to_string(),
                    size: *size,
                    open: *open,
                })
                .collect(),
            ..Default::default()
        })
    }

    #[test]
    fn an_offer_is_asked_about_then_received_and_opened() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            fetch: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        // The fake sends "<offer>:<file>": 7 bytes for a.md, 12 for img/b.png.
        app.handle_request(
            offer(&[("a.md", 7, true), ("img/b.png", 12, false)]),
            Reply::default(),
        );
        let Some(ModalState::Prompt(m)) = &app.modal else {
            panic!("expected the offer to be asked about");
        };
        assert_eq!(m.title, "main wants to send you 2 files (19 B)");
        assert_eq!(m.accept, "receive and open");
        assert_eq!(m.lines[0], "a.md           7 B  opens");
        let recv = dir.path().join("recv/p");
        assert_eq!(m.lines.last().unwrap(), &format!("into {}", tilde(&recv)));

        answer(&mut app, true);
        finish_job(&mut app);
        assert_eq!(app.error, None);
        assert_eq!(
            std::fs::read_to_string(recv.join("a.md")).unwrap(),
            "o1:a.md"
        );
        assert_eq!(
            std::fs::read_to_string(recv.join("img/b.png")).unwrap(),
            "o1:img/b.png"
        );
        assert_eq!(app.error, None);
        let session = &app.sessions["p"];
        let Some(Tab::Markdown(tab)) = session.current() else {
            panic!("a.md should be open");
        };
        assert_eq!(tab.path, recv.join("a.md"));
        // Listed under the tab whose session sent it.
        let sender = session.claude_tabs().next().unwrap().session_id.clone();
        assert!(sender.is_some());
        assert_eq!(tab.opened_by, sender);
        assert_eq!(
            app.info.as_deref(),
            Some(format!("received 2 files in {}, opened 1", tilde(&recv)).as_str())
        );
        // Both are in the received files list, newest first.
        let received: Vec<_> = app.received.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(received, [recv.join("img/b.png"), recv.join("a.md")]);
        assert_eq!(app.received.files[0].tab_name, "main");
        assert_eq!(app.received.files[0].session_id, sender);
        // The plugin hears how each file went.
        let [(outcome, session_id, error, files)] = &ended(dir.path(), 1)[..] else {
            panic!("expected one offer_ended");
        };
        assert_eq!(*outcome, OfferOutcome::Received);
        assert_eq!((session_id, error), (&sender, &None));
        assert_eq!(
            files,
            &[
                OfferedResult {
                    name: "a.md".into(),
                    path: Some(recv.join("a.md").display().to_string()),
                    opened: true,
                    error: None,
                },
                OfferedResult {
                    name: "img/b.png".into(),
                    path: Some(recv.join("img/b.png").display().to_string()),
                    opened: false,
                    error: None,
                },
            ]
        );
        app.open_received_list();
        let Some(ModalState::ReceivedFiles(m)) = &app.modal else {
            panic!("expected the received files list");
        };
        assert_eq!(m.rows.len(), 2);
        assert!(m.rows.iter().all(|r| r.exists));
        assert_eq!(m.selected_row().unwrap().origin(), "p · main");
        // `d` forgets one (the file stays); Esc closes the list.
        app.received_list_key(key(KeyCode::Char('d')), crate::api::tests::BODY);
        assert_eq!(app.received.files.len(), 1);
        assert!(recv.join("img/b.png").exists());
        app.received_list_key(key(KeyCode::Esc), crate::api::tests::BODY);
        assert!(app.modal.is_none());

        // Offered again, it says it replaces the received copy.
        assert_eq!(ended(dir.path(), 1).len(), 1);
        app.handle_request(offer(&[("a.md", 7, true)]), Reply::default());
        let Some(ModalState::Prompt(m)) = &app.modal else {
            panic!("expected the offer to be asked about");
        };
        assert!(
            m.lines[0].ends_with("opens, replaces yours"),
            "{:?}",
            m.lines
        );
        answer(&mut app, false);
        assert!(
            app.info
                .as_deref()
                .unwrap()
                .starts_with("declined the files p · main")
        );
        let ends = ended(dir.path(), 2);
        assert_eq!(ends.len(), 2);
        assert_eq!(ends[1].0, OfferOutcome::Declined);
        assert!(ends[1].3.is_empty());
    }

    #[test]
    fn a_failed_file_is_reported_with_its_error() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            fetch: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        // The fake has no `missing`, and b.md sends 7 bytes, not 3.
        app.handle_request(
            offer(&[
                ("missing", 1, false),
                ("b.md", 3, false),
                ("c.md", 7, false),
            ]),
            Reply::default(),
        );
        answer(&mut app, true);
        finish_job(&mut app);
        let [(outcome, _, _, files)] = &ended(dir.path(), 1)[..] else {
            panic!("expected one offer_ended");
        };
        assert_eq!(*outcome, OfferOutcome::Received);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].error.as_deref(), Some("no such file"));
        assert_eq!(files[0].path, None);
        assert!(
            files[1].error.as_deref().unwrap().contains("3 B"),
            "{files:?}"
        );
        assert!(files[2].error.is_none() && files[2].path.is_some());
        assert_eq!(app.received.files.len(), 1);
    }

    #[test]
    fn an_unanswered_offer_expires() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            fetch: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        let with_expiry = |secs| {
            let mut request = offer(&[("a.md", 7, false)]);
            if let ipc::Request::Offer(o) = &mut request {
                o.expires_in = Some(secs);
            }
            request
        };
        // A shown prompt comes down once its time is up.
        app.handle_request(with_expiry(600), Reply::default());
        let Some(ModalState::Prompt(m)) = app.modal.as_mut() else {
            panic!("expected the offer to be asked about");
        };
        assert!(m.expires_at.is_some());
        app.tick_prompts();
        assert!(app.modal.is_some(), "not yet");
        if let Some(ModalState::Prompt(m)) = app.modal.as_mut() {
            m.expires_at = Some(Instant::now());
        }
        app.tick_prompts();
        assert!(app.modal.is_none());
        assert_eq!(
            app.info.as_deref(),
            Some("p · main took back the files it offered (no answer in time)")
        );
        // So does one still queued behind another question.
        app.handle_request(offer(&[("b.md", 7, false)]), Reply::default());
        app.handle_request(with_expiry(0), Reply::default());
        assert!(app.prompts.is_empty(), "the queued offer expired");
        assert!(matches!(app.modal, Some(ModalState::Prompt(_))));
        let ends = ended(dir.path(), 2);
        assert_eq!(
            ends.iter().map(|e| e.0).collect::<Vec<_>>(),
            [OfferOutcome::Expired, OfferOutcome::Expired]
        );
        // Without `expires_in`, the prompt waits.
        let Some(ModalState::Prompt(m)) = &app.modal else {
            unreachable!()
        };
        assert_eq!(m.expires_at, None);
    }

    #[test]
    fn a_remote_shell_can_offer_files_for_its_session() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            fetch: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        let shell_offer = || {
            let mut request = offer(&[("a.md", 7, true)]);
            if let ipc::Request::Offer(o) = &mut request {
                o.tab.clear();
                o.project = "p".into();
            }
            request
        };
        // The open project's shell is local: refused.
        app.handle_request(shell_offer(), Reply::default());
        assert!(app.modal.is_none());
        let error = app.error.take().unwrap();
        assert!(error.contains("runs on this machine"), "{error}");
        assert_eq!(ended(dir.path(), 1)[0].0, OfferOutcome::Refused);

        let session = app.sessions.get_mut("p").unwrap();
        session.shell_remote = true;
        session.shell_for = Some("sess-side".into());
        app.handle_request(shell_offer(), Reply::default());
        let Some(ModalState::Prompt(m)) = &app.modal else {
            panic!("expected the offer to be asked about");
        };
        assert_eq!(m.title, "p's shell wants to send you 1 file (7 B)");
        answer(&mut app, true);
        finish_job(&mut app);
        assert_eq!(app.error, None);
        let recv = dir.path().join("recv/p");
        // Listed under the tab of the session the shell was attached for.
        let session = &app.sessions["p"];
        let Some(Tab::Markdown(tab)) = session.current() else {
            panic!("a.md should be open");
        };
        assert_eq!(tab.path, recv.join("a.md"));
        assert_eq!(tab.opened_by.as_deref(), Some("sess-side"));
        assert_eq!(app.received.files[0].tab_name, "side");
        let ends = ended(dir.path(), 2);
        assert_eq!(ends[0].0, OfferOutcome::Refused);
        assert!(
            ends[0]
                .2
                .as_deref()
                .unwrap()
                .contains("runs on this machine")
        );
        assert_eq!(ends[1].0, OfferOutcome::Received);
        assert_eq!(ends[1].1.as_deref(), Some("sess-side"));
        assert!(ends[1].3[0].opened);
    }

    #[test]
    fn bad_offers_are_refused_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            fetch: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        app.handle_request(offer(&[("../../.bashrc", 7, false)]), Reply::default());
        assert!(app.modal.is_none() && app.prompts.is_empty());
        let error = app.error.take().unwrap();
        assert!(error.contains("refused the files it offered"), "{error}");
        let ends = ended(dir.path(), 1);
        assert_eq!(ends[0].0, OfferOutcome::Refused);
        assert_eq!(ends[0].2.as_deref(), Some(error.as_str()));
        assert_eq!(ends[0].1.as_deref(), Some("sess-main"));

        // A tab that isn't open: the plugin hears only if it attached it.
        let mut gone = offer(&[("a.md", 1, false)]);
        if let ipc::Request::Offer(o) = &mut gone {
            o.tab = "t-nope".into();
        }
        app.handle_request(gone.clone(), Reply::default());
        assert!(app.error.take().unwrap().contains("isn't open"));
        app.plugin_tabs.insert(
            "t-nope".into(),
            transfer::OfferFrom {
                plugin: "p".into(),
                project: crate::plugin::payload(&app.store.projects[0]),
                session_id: Some("closed".into()),
            },
        );
        app.handle_request(gone, Reply::default());
        assert!(app.error.take().unwrap().contains("isn't open"));
        // (Each is awaited before the next, as they're sent concurrently.)
        assert_eq!(ended(dir.path(), 2)[1].1.as_deref(), Some("closed"));
        // Naming both a tab and a project, or neither.
        let mut both = offer(&[("a.md", 1, false)]);
        if let ipc::Request::Offer(o) = &mut both {
            o.project = "p".into();
        }
        app.handle_request(both, Reply::default());
        assert!(
            app.error
                .take()
                .unwrap()
                .contains("both a tab and a project")
        );
        let mut neither = offer(&[("a.md", 1, false)]);
        if let ipc::Request::Offer(o) = &mut neither {
            o.tab.clear();
        }
        app.handle_request(neither, Reply::default());
        assert!(app.error.take().unwrap().contains("without naming"));
        let ends = ended(dir.path(), 3);
        assert_eq!(ends.len(), 3, "nobody to tell about the last one");
        assert!(ends[2].2.as_deref().unwrap().contains("both"));
        assert!(app.modal.is_none());

        // A local project's tab.
        app.store.projects[0].plugin = None;
        app.handle_request(offer(&[("a.md", 1, false)]), Reply::default());
        assert!(app.error.take().unwrap().contains("no plugin runs"));
        assert!(app.modal.is_none());
    }

    #[test]
    fn files_dropped_on_a_remote_pane_are_sent_and_their_paths_typed() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            put: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        app.focus = Focus::Claude;
        let shot = dir.path().join("my shot.png");
        std::fs::write(&shot, "12345").unwrap();
        let dropped = format!("'{}' ", shot.display());

        assert!(app.offer_drop(&dropped));
        let Some(ModalState::Prompt(m)) = &app.modal else {
            panic!("expected the drop to be asked about");
        };
        assert_eq!(m.title, "send 1 file (5 B) to p · main?");
        assert_eq!(m.lines[0], "my shot.png      5 B");
        assert_eq!(m.lines[2], format!("from {}", tilde(dir.path())));
        assert_eq!(m.decline, "paste as text");
        answer(&mut app, true);
        finish_job(&mut app);
        assert_eq!(app.error, None);
        assert_eq!(app.info.as_deref(), Some("sent 1 file to p · main"));
        // The fake says where it went (with the size it took).
        let pane = app.sessions["p"].active_claude_pane().unwrap();
        let text = wait_for(pane, |s| s.contains("/inbox/sess-main/"));
        assert!(text.contains("'/inbox/sess-main/my shot.png:5'"), "{text}");

        // Declined, the paste is typed as it was.
        assert!(app.offer_drop(&dropped));
        answer(&mut app, false);
        let pane = app.sessions["p"].active_claude_pane().unwrap();
        let text = wait_for(pane, |s| s.contains("my shot.png'"));
        assert!(text.contains(&shot.display().to_string()), "{text}");

        // Text, and the local shell, are pasted as ever.
        assert!(!app.offer_drop("fix the tests"));
        app.focus = Focus::Shell;
        assert!(!app.offer_drop(&dropped));
    }

    #[test]
    fn drops_need_a_plugin_that_takes_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = plugin_app(dir.path(), Capabilities::default());
        app.focus = Focus::Claude;
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "x").unwrap();
        assert!(!app.offer_drop(&file.display().to_string()));
        app.open_send_files();
        assert!(app.modal.is_none());
        assert_eq!(
            app.info.as_deref(),
            Some("can't send files here: plugin 'p' can't receive files")
        );
        app.store.projects[0].plugin = None;
        app.open_send_files();
        assert!(
            app.info
                .as_deref()
                .unwrap()
                .contains("already on this machine")
        );
    }

    #[test]
    fn the_send_files_dialog_sends_what_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let caps = Capabilities {
            put: true,
            ..Default::default()
        };
        let mut app = plugin_app(dir.path(), caps);
        app.focus = Focus::Claude;
        std::fs::write(dir.path().join("notes.txt"), "abc").unwrap();
        app.open_send_files();
        let Some(ModalState::SendFiles(m)) = app.modal.as_mut() else {
            panic!("expected the send-files dialog");
        };
        m.path_input = "nope.txt".into();
        app.submit_send_files();
        let Some(ModalState::SendFiles(m)) = app.modal.as_mut() else {
            panic!("a bad path keeps the dialog open");
        };
        assert!(m.error.as_deref().unwrap().contains("no file at"));
        // Relative to the project's folder.
        m.path_input = "notes.txt".into();
        app.submit_send_files();
        assert!(app.modal.is_none());
        finish_job(&mut app);
        let pane = app.sessions["p"].active_claude_pane().unwrap();
        let text = wait_for(pane, |s| s.contains("notes.txt:3"));
        assert!(
            text.contains("/inbox/sess-main/notes.txt:3"),
            "{}",
            screen(pane)
        );
        let _ = transfer::STALL;
    }

    #[test]
    fn prompts_list_files_in_columns_and_sum_up_the_rest() {
        let files = (0..12).map(|i| (format!("f{i}.md"), 2048, String::new()));
        let lines = file_lines(files);
        assert_eq!(lines.len(), LISTED + 1);
        assert_eq!(lines[0], "f0.md   2.0 KB");
        assert_eq!(lines[LISTED], "…and 2 more (4.0 KB)");
        let lines = file_lines(
            [
                ("report.md".to_string(), 12_000, "opens".to_string()),
                ("img/a.png".to_string(), 10, String::new()),
            ]
            .into_iter(),
        );
        assert_eq!(
            lines,
            vec!["report.md    12 KB  opens", "img/a.png     10 B"]
        );
    }

    #[test]
    fn typed_files_must_exist_and_be_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a b.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let files = local_files("'a b.txt'", dir.path()).unwrap();
        assert_eq!(files, vec![dir.path().join("a b.txt")]);
        let abs = format!("\"{}\"", dir.path().join("a b.txt").display());
        assert_eq!(local_files(&abs, Path::new("/")).unwrap(), files);
        assert!(local_files("", dir.path()).is_err());
        assert!(local_files("'open", dir.path()).is_err());
        let err = local_files("sub", dir.path()).unwrap_err();
        assert!(err.to_string().contains("is a folder"), "{err}");
        let err = local_files("nope.txt", dir.path()).unwrap_err();
        assert!(err.to_string().contains("no file at"), "{err}");
    }
}
