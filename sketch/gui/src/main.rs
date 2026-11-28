//! A throwaway GPUI sketch of mu's desktop app: fake data, no wire, no agent. See docs/design/gui-sketch.md.
//!
//! Environment: `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE` (indexes) choose what it opens on.
mod data;
mod menus;
mod scenes;
mod shell;
#[cfg(feature = "shots")]
mod shots;
mod theme;
mod views;

use data::AgentState;
use gpui::{
    App, AppContext as _, AssetSource, Bounds, Focusable as _, PathPromptOptions, PromptButton, PromptLevel,
    SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, px, size,
};
use shell::Shell;
use std::borrow::Cow;

/// `assets/` on disk: the Lucide icons.
pub(crate) struct Assets;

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
    if std::env::var_os("MU_SKETCH_LIST").is_some() {
        shell::print_scenes();
        return;
    }
    #[cfg(feature = "shots")]
    if let Some(dir) = std::env::args().skip_while(|a| a != "--shots").nth(1) {
        if let Err(e) = shots::run(std::path::Path::new(&dir)) {
            eprintln!("shots: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    // Without the feature, `--shots` must not fall through to opening the interactive window.
    #[cfg(not(feature = "shots"))]
    if std::env::args().any(|a| a == "--shots") {
        eprintln!("shots: build with `--features shots`");
        std::process::exit(2);
    }
    let app = gpui_platform::application().with_assets(Assets);
    // macOS: a click on the Dock icon with no window open shows one again.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_window(cx);
        }
    });
    app.run(|cx: &mut App| {
        // Before the window's keys: the menus show the first binding of each action.
        menus::bind_keys(cx);
        shell::bind_keys(cx);
        menus::set_menus(cx);
        cx.on_action(|_: &menus::UploadFiles, cx| choose_files(cx));
        views::setup::bind(cx);
        // The sketch's Settings window alone, when `MU_SKETCH_SETTINGS` names a pane (for screenshots).
        if views::settings::open_from_env(cx) {
            cx.activate(true);
            return;
        }
        open_window(cx);
        // macOS keeps the app running with no window (the Dock); Linux quits with the last window.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !cfg!(target_os = "macos") {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
}

fn open_window(cx: &mut App) {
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
            if !cfg!(target_os = "macos") {
                window.on_window_should_close(cx, |window, cx| may_close(window, cx));
            }
            let shell = cx.new(Shell::new);
            let focus = shell.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            shell
        },
    )
    .expect("open the window");
}

/// Quit (Cmd+Q, the App menu, C-x C-c). When an agent the app would stop is busy, the alert asks first.
pub(crate) fn quit(window: &mut Window, cx: &mut App) {
    if busy_agents() == 0 {
        cx.quit();
    } else {
        ask_quit(window, cx);
    }
}

/// Linux: closing the last window quits, through the same alert when an agent is busy. macOS never gets here.
fn may_close(window: &mut Window, cx: &mut App) -> bool {
    if cx.windows().len() > 1 || busy_agents() == 0 {
        return true;
    }
    ask_quit(window, cx);
    false
}

/// The quit alert, as GPUI's native prompt. NSAlert lays its buttons out right to left with the first one the
/// default, so the list runs trailing to leading: the primary button is trailing, Cancel leading (HIG alerts).
fn ask_quit(window: &mut Window, cx: &mut App) {
    let answers =
        [PromptButton::ok("Stop Agents and Quit"), PromptButton::new("Leave Running"), PromptButton::cancel("Cancel")];
    let answer = window.prompt(
        PromptLevel::Warning,
        "Quit mu with agents running?",
        Some("Leave Running quits and keeps them going. Stop Agents and Quit ends the agents this app started."),
        &answers,
        cx,
    );
    cx.spawn(async move |cx| {
        if matches!(answer.await, Ok(0 | 1)) {
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

/// Agents the app would stop: a turn running or a request waiting. The fake data stands in for the real agents.
fn busy_agents() -> usize {
    data::build().sessions.iter().filter(|s| s.request.is_some() || s.state == AgentState::Running).count()
}

/// Bare `/upload`: the OS file chooser. The sketch takes no paths, so the answer is dropped.
fn choose_files(cx: &mut App) {
    let _ = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("Upload".into()),
    });
}
