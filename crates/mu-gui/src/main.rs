//! mu's desktop app: one window, and the tiles in it (docs/design/gui.md). The views draw mu-front's state; the
//! session tile (`session.rs`) is the one the first window opens, attached to an agent the app starts.
#![allow(dead_code)] // the helpers of Phase 4 and later (palettes, tiles, settings, the floating panel) are not drawn yet

mod app;
mod assets;
mod bridge;
mod child;
mod cursor;
mod keys;
mod launch;
mod layouts;
mod menus;
mod notify;
mod palette;
mod quit;
#[cfg(feature = "shots")]
mod scenes;
mod session;
mod settings;
mod setup;
mod shell;
#[cfg(feature = "shots")]
mod shots;
mod theme;
mod tile_views;
mod tiling;
mod views;
mod watch;

use gpui::App;

fn main() {
    // `--shots <dir> [filter]`: the scenes rendered headless. Without the feature it must not fall through to
    // opening a window.
    #[cfg(feature = "shots")]
    if let Some(i) = std::env::args().position(|a| a == "--shots") {
        let args: Vec<String> = std::env::args().skip(i + 1).collect();
        let Some(dir) = args.first() else {
            eprintln!("shots: --shots <dir> [filter]");
            std::process::exit(2);
        };
        if let Err(e) = shots::run(std::path::Path::new(dir), args.get(1).map_or("", String::as_str)) {
            eprintln!("shots: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(not(feature = "shots"))]
    if std::env::args().any(|a| a == "--shots") {
        eprintln!("shots: build with `--features shots`");
        std::process::exit(2);
    }
    gpui_platform::application().with_assets(assets::Assets).run(|cx: &mut App| {
        gpui_component::init(cx);
        app::start(cx);
    });
}
