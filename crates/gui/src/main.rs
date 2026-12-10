//! wrk-gui: wrk's projects, agent sessions and plugins in a desktop window.
//!
//! With no arguments it opens the window; with a subcommand it is the `wrk`
//! command line (`hook`, `view`, `review`, `api`, …), so the hooks and skills
//! that panes run through `"$WRK_BIN"` work whichever frontend launched them.
//! See docs/gui.md for the design.

mod chrome;
mod config;
mod dialogs;
mod document;
mod keys;
mod menu;
mod overlay;
mod panes;
mod review;
mod shell_env;
mod sidebar;
mod terminal;
mod theme;
mod workspace;

use std::borrow::Cow;

use gpui::{
    App, AppContext as _, Application, AssetSource, Bounds, SharedString, TitlebarOptions,
    WindowBounds, WindowDecorations, WindowOptions, point, px, size,
};

use workspace::Workspace;

/// Icons are compiled into the binary so it runs from anywhere.
struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")) as &[u8])),*]
    };
}

const ICONS: &[(&str, &[u8])] = icons![
    "bell",
    "chevron-down",
    "chevron-right",
    "close",
    "doc",
    "maximize",
    "minimize",
    "plus",
    "pr",
    "restore",
    "search",
    "send",
    "sidebar",
    "sliders",
    "split",
    "tabs",
    "terminal",
    "trash",
    "widgets",
];

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/AtkinsonCalc-300.ttf"),
    include_bytes!("../assets/fonts/AtkinsonCalc-400.ttf"),
    include_bytes!("../assets/fonts/AtkinsonCalc-500.ttf"),
    include_bytes!("../assets/fonts/AtkinsonCalc-600.ttf"),
    include_bytes!("../assets/fonts/AtkinsonCalcMono-400.ttf"),
    include_bytes!("../assets/fonts/AtkinsonCalcMono-600.ttf"),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

fn main() -> anyhow::Result<()> {
    if shell_env::print_if_asked() {
        return Ok(());
    }
    wrk::run_cli_with(run_window)
}

fn run_window() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    // Before anything starts a thread, and before the core reads settings or
    // launches plugins: every process wrk starts inherits this environment.
    shell_env::adopt_when_launched_from_desktop();
    Application::new().with_assets(Assets).run(|cx: &mut App| {
        cx.text_system()
            .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
            .expect("bundled fonts are valid");

        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let config = config::load();
        let bounds = Bounds::centered(
            None,
            size(
                px(config.window_width.max(640.0)),
                px(config.window_height.max(420.0)),
            ),
            cx,
        );
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("wrk".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.0), px(15.0))),
                }),
                window_background: Workspace::initial_background(&config),
                window_decorations: Some(WindowDecorations::Client),
                window_min_size: Some(size(px(640.0), px(420.0))),
                app_id: Some("wrk-gui".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Workspace::new(window, cx)),
        )
        .expect("failed to open the wrk window");
        cx.activate(true);
    });
    Ok(())
}
