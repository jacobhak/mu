//! A throwaway GPUI sketch of mu's desktop app: fake data, no wire, no agent. See docs/design/gui-sketch.md.
//!
//! Environment: `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE` (indexes) choose what it opens on.
mod data;
mod menus;
mod scenes;
mod shell;
mod theme;
mod views;

use gpui::{
    App, AppContext as _, AssetSource, Bounds, Focusable as _, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use shell::Shell;
use std::borrow::Cow;

/// `assets/` on disk: the Lucide icons.
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(path);
        Ok(std::fs::read(p).ok().map(Cow::Owned))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(path);
        Ok(std::fs::read_dir(p)
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned().into()).collect())
            .unwrap_or_default())
    }
}

fn main() {
    gpui_platform::application().with_assets(Assets).run(|cx: &mut App| {
        shell::bind_keys(cx);
        views::setup::bind(cx);
        // The sketch's Settings window alone, when `MU_SKETCH_SETTINGS` names a pane (for screenshots).
        if views::settings::open_from_env(cx) {
            cx.activate(true);
            return;
        }
        let bounds = Bounds::centered(None, size(px(1500.), px(900.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // The tab bar sits in the title bar, after the window controls, as a unified macOS title bar does.
                titlebar: Some(TitlebarOptions {
                    title: Some("mu".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |window, cx| {
                let shell = cx.new(Shell::new);
                let focus = shell.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
                shell
            },
        )
        .expect("open the window");
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}
