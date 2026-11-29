//! The spike (docs/design/gui-implementation-plan.md, Phase 2 step 1): one window with a Textarea, to
//! find out whether gpui-pre and gpui-component carry the app. Checked by hand on the Mac:
//! Japanese IME composition, `ctrl-a` bound through an action, Shift+Enter inserting a newline.
#![allow(dead_code)]

mod assets;
mod bridge;
mod keys;
mod launch;
mod menus;
mod quit;
#[cfg(feature = "shots")]
mod scenes;
#[cfg(feature = "shots")]
mod shots;
mod theme;
mod views;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, Window, WindowBounds, WindowOptions, actions, div, px, size,
};
use gpui_component::Root;
use gpui_component::input::{Textarea, TextareaState};

actions!(spike, [Home]);

struct Spike {
    text: Entity<TextareaState>,
    focus: FocusHandle,
}

impl Focusable for Spike {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Spike {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().p(px(12.)).child(Textarea::new(&self.text))
    }
}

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
        // Start-up shows these warnings as an alert (Phase 3); the spike has no UI for them.
        let _warnings = keys::install(cx, &mu_base::config::MuKeys::default());
        let bounds = Bounds::centered(None, size(px(640.), px(360.)), cx);
        let options = WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
        let _ = cx.open_window(options, |window, cx| {
            let text = cx.new(|cx| TextareaState::new(window, cx));
            let view = cx.new(|cx| Spike { text, focus: cx.focus_handle() });
            cx.new(|cx| Root::new(view, window, cx))
        });
        cx.activate(true);
    });
}
