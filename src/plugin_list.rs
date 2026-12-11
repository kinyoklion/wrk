//! The `Alt+k` plugin list: the daemons wrk talks to, and restarting or
//! stopping one (say, to pick up a newer build of a plugin).

use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::plugin::{Control, DaemonStatus, Job};
use crate::ui::ModalState;
use crate::ui::plugins::PluginListModal;
use crate::{App, push_error};

/// How often the open list asks each daemon how it is.
pub const PROBE_EVERY: Duration = Duration::from_secs(2);

impl App {
    /// `Alt+k`: the list of configured plugins and their daemons.
    pub(crate) fn open_plugin_list(&mut self) {
        let mut modal = PluginListModal::new(self.settings.plugin_names());
        for row in &mut modal.rows {
            row.busy = self.plugin_controls.get(&row.name).copied();
        }
        self.modal = Some(ModalState::Plugins(modal));
        self.probe_plugin_list();
    }

    /// Probe again while the list is open, every [`PROBE_EVERY`].
    pub(crate) fn tick_plugin_list(&mut self) {
        if let Some(ModalState::Plugins(m)) = &self.modal
            && m.probed_at.is_none_or(|at| at.elapsed() >= PROBE_EVERY)
        {
            self.probe_plugin_list();
        }
    }

    fn probe_plugin_list(&mut self) {
        let Some(ModalState::Plugins(m)) = self.modal.as_mut() else {
            return;
        };
        m.probed_at = Some(Instant::now());
        let names: Vec<String> = m.rows.iter().map(|r| r.name.clone()).collect();
        for name in names {
            self.plugins.submit(&name, Job::Probe);
        }
    }

    pub(crate) fn finish_probe(&mut self, plugin: &str, status: DaemonStatus) {
        if let Some(ModalState::Plugins(m)) = self.modal.as_mut()
            && let Some(row) = m.row_mut(plugin)
        {
            row.status = Some(status);
        }
    }

    /// Restart or stop `plugin`'s daemon, off the UI thread. One at a time
    /// per plugin.
    pub(crate) fn control_plugin(&mut self, plugin: &str, control: Control) {
        if self.settings.plugin_config(plugin).is_none() {
            push_error(
                &mut self.error,
                format!("plugin {plugin}: there is no [plugin.{plugin}] table in settings.toml"),
            );
            return;
        }
        if self.plugin_controls.contains_key(plugin) {
            self.info = Some(format!(
                "plugin {plugin} is already being restarted or stopped"
            ));
            return;
        }
        self.plugin_controls.insert(plugin.to_string(), control);
        if let Some(ModalState::Plugins(m)) = self.modal.as_mut()
            && let Some(row) = m.row_mut(plugin)
        {
            row.busy = Some(control);
        }
        self.info = Some(match control {
            Control::Restart => format!("restarting plugin {plugin}…"),
            Control::Stop => format!("stopping plugin {plugin}…"),
        });
        self.plugins.submit(plugin, Job::Control(control));
    }

    pub(crate) fn finish_control(
        &mut self,
        plugin: &str,
        control: Control,
        result: Result<Option<u32>>,
    ) {
        self.plugin_controls.remove(plugin);
        if let Some(ModalState::Plugins(m)) = self.modal.as_mut()
            && let Some(row) = m.row_mut(plugin)
        {
            row.busy = None;
        }
        match (control, result) {
            (_, Err(e)) => {
                let doing = match control {
                    Control::Restart => "restarting",
                    Control::Stop => "stopping",
                };
                push_error(
                    &mut self.error,
                    format!("plugin {plugin}: {doing} failed: {e:#}"),
                );
            }
            (Control::Restart, Ok(pid)) => {
                self.info = Some(match pid {
                    Some(pid) => format!("plugin {plugin} restarted (pid {pid})"),
                    None => format!("plugin {plugin} restarted"),
                });
            }
            (Control::Stop, Ok(_)) => {
                self.info = Some(format!(
                    "plugin {plugin} stopped; wrk starts it again when something needs it"
                ));
            }
        }
        // A new daemon may list different projects or offer different things.
        self.remote.refresh_soon(plugin);
        self.probe_plugin_list();
    }

    /// A key in the open plugin list.
    pub(crate) fn plugin_list_key(&mut self, key: KeyEvent) {
        let Some(ModalState::Plugins(m)) = self.modal.as_mut() else {
            return;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let row = m.selected_row().cloned();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.modal = None,
            KeyCode::Up | KeyCode::Char('k') => m.select_prev(),
            KeyCode::Down | KeyCode::Char('j') => m.select_next(),
            KeyCode::Char('p') if ctrl => m.select_prev(),
            KeyCode::Char('n') if ctrl => m.select_next(),
            KeyCode::Enter | KeyCode::Char('r') => {
                if let Some(row) = row {
                    self.control_plugin(&row.name, Control::Restart);
                }
            }
            KeyCode::Char('s') => {
                if let Some(row) = row {
                    self.control_plugin(&row.name, Control::Stop);
                }
            }
            KeyCode::Char('l') => {
                if let Some(log) = row.and_then(|r| r.status).map(|s| s.log) {
                    if log.exists() {
                        crate::open_url(&log.to_string_lossy());
                        self.info = Some(format!("opening {}", crate::transfer::tilde(&log)));
                    } else {
                        self.info = Some(format!(
                            "no log yet: {} is written when wrk starts the plugin",
                            crate::transfer::tilde(&log)
                        ));
                    }
                }
            }
            KeyCode::Char('y') => {
                if let Some(log) = row.and_then(|r| r.status).map(|s| s.log) {
                    let path = log.to_string_lossy().into_owned();
                    crate::copy_to_clipboard(&path);
                    self.info = Some(format!("copied {path}"));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::DaemonState;
    use crate::plugin::tests::spawn_fake;
    use crate::settings::PluginConfig;
    use wrk_plugin::proto::Capabilities;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn rows(app: &App) -> Vec<crate::ui::plugins::PluginRow> {
        match &app.modal {
            Some(ModalState::Plugins(m)) => m.rows.clone(),
            other => panic!("the plugin list isn't open: {other:?}"),
        }
    }

    /// Drain plugin events until `done` holds (or time runs out).
    fn pump(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(app) && Instant::now() < deadline {
            while let Some(event) = app.plugins.try_recv() {
                app.handle_plugin_event(event, crate::api::tests::BODY);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(done(app), "timed out");
    }

    #[test]
    fn lists_plugins_and_refuses_a_restart_it_cannot_finish() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("boxes.sock");
        let _fake = spawn_fake(&socket, Capabilities::default());
        let mut settings = crate::settings::Settings::default();
        settings.plugin.insert(
            "boxes".into(),
            PluginConfig {
                socket: Some(socket.to_string_lossy().into_owned()),
                ..Default::default()
            },
        );
        let mut app = App::new(crate::store::ProjectStore::default(), settings);
        app.plugins =
            crate::plugin::PluginHost::new(app.settings.plugin.clone(), dir.path().to_path_buf());

        app.open_plugin_list();
        pump(&mut app, |app| rows(app)[0].status.is_some());
        let status = rows(&app)[0].status.clone().unwrap();
        assert!(
            matches!(
                status.state,
                DaemonState::Running {
                    launched_here: false,
                    ..
                }
            ),
            "{status:?}"
        );
        assert!(!status.can_start, "no command is configured");

        // Restarting needs a command to start it again: refused, still running.
        app.plugin_list_key(key(KeyCode::Char('r')));
        pump(&mut app, |app| !app.plugin_controls.contains_key("boxes"));
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.contains("no `command`")),
            "{:?}",
            app.error
        );
        assert!(wrk_plugin::client::is_live(&socket));
    }
}
