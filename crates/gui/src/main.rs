//! wrk-gui: wrk's projects, agent sessions and plugins in a desktop window.
//!
//! With no arguments it opens the window; with a subcommand it is the `wrk`
//! command line (`hook`, `view`, `review`, `api`, …), so the hooks and skills
//! that panes run through `"$WRK_BIN"` work whichever frontend launched them.
//! See docs/gui.md for the design.

mod chrome;
mod commands;
mod config;
mod dialogs;
mod document;
mod keys;
#[cfg(target_os = "macos")]
mod macos;
mod menu;
mod notify;
mod overlay;
mod panes;
mod platform;
mod review;
mod scroll;
mod shell_env;
mod shortcuts;
mod sidebar;
mod terminal;
mod text_field;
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

/// Where macOS's window buttons sit: inside wrk's 44 pt header, centred on
/// it. `chrome::TRAFFIC_LIGHTS_WIDTH` leaves them room.
const TRAFFIC_LIGHTS: gpui::Point<gpui::Pixels> = point(px(14.0), px(15.0));

/// The macOS app icon (Apple's icon grid; `wrk.svg` is the Linux one).
#[cfg(target_os = "macos")]
const MACOS_ICON: &[u8] = include_bytes!("../assets/wrk-macos.svg");

/// The Dock icon, rasterized at launch: a source install has no bundle and so
/// no `.icns`.
#[cfg(target_os = "macos")]
fn app_icon_png() -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(MACOS_ICON, &usvg::Options::default()).ok()?;
    const SIZE: u32 = 512;
    let mut pixmap = tiny_skia::Pixmap::new(SIZE, SIZE)?;
    let scale = SIZE as f32 / tree.size().width();
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().ok()
}

/// The window's first frame: the saved size, fitted to the screen, at the
/// saved place when that is still on screen, else centred.
fn initial_bounds(config: &config::GuiConfig, cx: &App) -> Bounds<gpui::Pixels> {
    let width = config.window_width.max(640.0);
    let height = config.window_height.max(420.0);
    #[cfg(target_os = "macos")]
    if let Some((x, y, w, h)) = macos::visible_frame() {
        let (width, height) = (width.min(w), height.min(h));
        let fits = |px_: f32, py: f32| {
            px_ >= x - 1.0
                && py >= y - 1.0
                && px_ + width <= x + w + 1.0
                && py + height <= y + h + 1.0
        };
        let origin = match (config.window_x, config.window_y) {
            (Some(sx), Some(sy)) if fits(sx, sy) => (sx, sy),
            _ => (x + (w - width) / 2.0, y + (h - height) / 2.0),
        };
        return Bounds::new(
            point(px(origin.0), px(origin.1)),
            size(px(width), px(height)),
        );
    }
    Bounds::centered(None, size(px(width), px(height)), cx)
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
    #[cfg(target_os = "macos")]
    macos::set_app_name(shortcuts::APP_NAME);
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

        #[cfg(target_os = "macos")]
        {
            macos::disable_window_tabbing();
            if let Some(png) = app_icon_png() {
                macos::set_app_icon(&png);
            }
        }

        let config = config::load();
        let bounds = initial_bounds(&config, cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("wrk".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(TRAFFIC_LIGHTS),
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
