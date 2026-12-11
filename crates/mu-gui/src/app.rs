//! The app's window: the shell (tabs of tiles, `shell.rs`) with its first tab, and quitting. The window's root is
//! gpui-component's `Root` over the `Shell`, which is what the Textarea needs.
//!
//! `let _ = handle.update(..)`: the error is the window having closed, and then there is nothing to tell.

use crate::guard;
use crate::keys::{self, Run};
use crate::launch::{self, AgentRow, Started};
use crate::layouts::Layouts;
use crate::menus;
use crate::quit::{self, Choice};
use crate::session::DraftSettings;
use crate::settings;
use crate::shell::{AgentOptions, Shell};
use crate::theme::{self, Theme};
use crate::ux;
use crate::workspace::{Mode, WindowState, Workspace};
use gpui::{
    App, AppContext, Bounds, PromptButton, PromptLevel, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, point, px, size,
};
use gpui_component::Root;
use mu_base::config::{Configs, DisplayFold};
use mu_front::block::Fold;
use mu_front::keymap::Keymap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

/// What the app reads from the file system before its window exists: the UI thread asks it for nothing after that.
pub struct Preload {
    cfg: Configs,
    layouts: Layouts,
    /// The window as it was left, and the agents running now (what its sessions attach to): read together, as a
    /// session whose agent is not listed is started again on its file.
    workspace: Option<(Workspace, Result<Vec<AgentRow>, String>)>,
    /// Why the saved window could not be read, for the start-up alert.
    workspace_error: Option<String>,
}

impl Preload {
    pub fn read() -> Self {
        launch::init();
        let (workspace, workspace_error) = match Workspace::load() {
            Ok(w) => (w.map(|w| (w, launch::list_agents(&launch::mu_binary()))), None),
            Err(why) => (None, Some(why)),
        };
        Self { cfg: Configs::load(), layouts: Layouts::load(), workspace, workspace_error }
    }
}

/// The window's place as it was saved, when some display still shows enough of it.
fn saved_bounds(w: &WindowState, cx: &App) -> Option<WindowBounds> {
    let bounds = Bounds::new(point(px(w.x), px(w.y)), size(px(w.w), px(w.h)));
    let seen = cx.displays().iter().any(|d| {
        let shared = d.bounds().intersect(&bounds).size;
        shared.width > px(MIN_SHOWN) && shared.height > px(MIN_SHOWN)
    });
    seen.then_some(match w.mode {
        Mode::Windowed => WindowBounds::Windowed(bounds),
        Mode::Maximized => WindowBounds::Maximized(bounds),
        Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
    })
}

/// How much of the saved window a display must show, each way, for the window to open there.
const MIN_SHOWN: f32 = 120.0;

/// Starts the app: the keys and menus, the window with its first tab (a draft tile, which starts its agent with its
/// first message), and the start-up warnings. Returns the window and its shell (the end-to-end tests drive them).
pub fn start(cx: &mut App, pre: Preload) -> Option<(WindowHandle<Root>, gpui::Entity<Shell>)> {
    crate::guard::mark_ui_thread();
    let Preload { cfg, layouts, workspace, workspace_error } = pre;
    crate::history::Store::install(cx, mu_common::paths::profile_home().join("history.jsonl"));
    let mut warnings = cfg.warnings.clone();
    warnings.extend(keys::install(cx, &cfg.mu.keys));
    warnings.extend(workspace_error);
    menus::set_menus(cx, menus::Marks::default());
    crate::zoom::set(cx, cfg.mu.gui.zoom);
    let km = Rc::new(Keymap::build(&cfg.mu.keys).0);
    let t = Theme::build(palette_index(cfg.gui_theme_source()));
    let fold = match cfg.mu.display.fold {
        Some(DisplayFold::Expanded) => Fold::Expanded,
        _ => Fold::Folded,
    };
    let opts = AgentOptions {
        show_thinking: !cfg.gui_hides_thinking(),
        smooth: cfg.smooth_streaming(),
        fold,
        notify: cfg.mu.notify,
        draft: DraftSettings::from_config(&cfg),
        gui: cfg.mu.gui,
    };

    let bounds = Bounds::centered(None, size(px(1500.), px(900.)), cx);
    let window_bounds = workspace
        .as_ref()
        .and_then(|(w, _)| w.window.as_ref())
        .and_then(|w| saved_bounds(w, cx))
        .unwrap_or(WindowBounds::Windowed(bounds));
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        // The title bar is transparent, so the tab bar sits in it, as the sketch's does.
        titlebar: Some(TitlebarOptions { title: Some("mu".into()), appears_transparent: true, ..Default::default() }),
        // Both side bars and a transcript column the width of the palette.
        window_min_size: Some(size(
            crate::zoom::px_now(cx, theme::metrics::LEFT_BAR_W + theme::metrics::PALETTE_W),
            crate::zoom::px_now(cx, theme::metrics::FLOAT_H),
        )),
        ..Default::default()
    };
    let mut shell_view = None;
    let handle = cx.open_window(options, |window, cx| {
        if !cfg!(target_os = "macos") {
            window.on_window_should_close(cx, may_close);
        }
        crate::zoom::apply(window, cx);
        let shell = cx.new(|cx| Shell::new(km.clone(), t.clone(), opts, layouts, cx));
        shell_view = Some(shell.clone());
        cx.new(|cx| Root::new(shell, window, cx))
    });
    let (Ok(handle), Some(shell)) = (handle, shell_view) else {
        // gate: allow(swallowed-error) no window exists to show it in, and the app quits
        eprintln!("mu-gui: cannot open the window");
        cx.quit();
        return None;
    };
    let settings_shell = shell.clone();
    on_window_actions(cx, request_quit, move |cx: &mut App| {
        // Deferred: the action comes from inside the main window's update (a key or its menu), and a window that
        // is being updated cannot be updated again, so reading the hosts then would find none.
        let settings_shell = settings_shell.clone();
        cx.defer(move |cx: &mut App| {
            let hosts = handle
                .update(cx, |_, window, cx| settings_shell.update(cx, |s, cx| s.settings_hosts(window, cx)))
                // gate: allow(swallowed-error) a closed main window has no hosts to list: Settings opens with none
                .unwrap_or_default();
            let (shell, main) = (settings_shell.clone(), handle);
            let launch: settings::model::Launch = Rc::new(move |host, start, item, cx| {
                main.update(cx, |_, window, cx| {
                    shell.update(cx, |s, cx| s.setup_on_host(host, start, item, window, cx))
                })
                .unwrap_or_else(|_| Err("The main window is closed.".into()))
            });
            let (shell, main) = (settings_shell.clone(), handle);
            let apply: settings::model::Apply = Rc::new(move |cfg, cx| {
                ux::gone::window(&main, cx, |_, window, cx| shell.update(cx, |s, cx| s.apply_config(cfg, window, cx)));
            });
            settings::open(cx, hosts, launch, apply);
        });
    });
    let sources = cfg.mu.sessions.effective_sources();
    shell.update(cx, |s, _| s.set_sources(sources));
    if let Some((_, Err(why))) = &workspace {
        warnings.push(format!("The window's last layout was not restored, as the agents cannot be listed: {why}"));
    }
    ux::gone::window(&handle, cx, |_, window, cx| {
        shell.update(cx, |s, cx| {
            let restored = match &workspace {
                Some((saved, Ok(live))) => s.restore_workspace(saved, live, window, cx),
                Some((_, Err(_))) => false,
                None => false,
            };
            if !restored {
                s.new_tab(window, cx);
                s.show_agent_list(window, cx);
            }
            s.persist_workspace_on();
            s.start_polling(window, cx);
            s.listen(window, cx);
        });
        // The window has not been drawn yet: the composer takes the keys once it has.
        let shell = shell.clone();
        window.defer(cx, move |window, cx| shell.update(cx, |s, cx| s.focus_default(window, cx)));
    });
    if !warnings.is_empty() {
        alert(handle, &warnings, cx);
    }
    adopt_orphans(cx);
    cx.activate(true);
    Some((handle, shell))
}

/// The agents an earlier app instance started and died before recording are adopted, so quitting stops them.
fn adopt_orphans(cx: &mut App) {
    let (mu, path) = (launch::mu_binary(), Started::path());
    guard::spawn(cx.background_executor(), move || {
        ux::best_effort(launch::adopt_orphans(&mu, &path));
    })
    .detach();
}

/// The window actions the app takes itself, whatever view has the focus: Quit (a menu item, Cmd+Q, Ctrl+X Ctrl+C)
/// and closing the last tile (Cmd+W), which the shell lets through when it would close the window; and Settings.
/// One listener for all of them: GPUI runs the global listeners of a type last to first and stops at the first
/// that does not propagate, so a second listener would hide the first.
pub(crate) fn on_window_actions(
    cx: &mut App,
    quit: impl Fn(&mut App) + 'static,
    settings: impl Fn(&mut App) + 'static,
) {
    cx.on_action(move |run: &Run, cx: &mut App| match (run.ctx, run.name) {
        ("window", "quit" | "close_tile") => quit(cx),
        ("window", "settings") => settings(cx),
        ("menu", name) => match menus::System::of(name) {
            Some(op) => menus::run_system(op, cx),
            None => cx.propagate(),
        },
        _ => cx.propagate(),
    });
}

/// The palette named by `[theme] source`, or the first one: the app has the sketch's palettes only.
fn palette_index(source: &str) -> usize {
    theme::palette_names().iter().position(|n| *n == source).unwrap_or(0)
}

/// The start-up warnings, as one native alert over the window.
fn alert(handle: WindowHandle<Root>, lines: &[String], cx: &mut App) {
    let detail = lines.join("\n");
    ux::gone::window(&handle, cx, |_, window, cx| {
        let answer = window.prompt(
            PromptLevel::Warning,
            "mu found problems in its settings",
            Some(&detail),
            &[PromptButton::ok("OK")],
            cx,
        );
        cx.spawn(async move |_, _| {
            // OK is the only button: the answer says nothing (a closed window answers with an error).
            // gate: allow(swallowed-error) OK is the only button
            let _ = answer.await;
        })
        .detach();
    });
}

/// Linux: closing the last window quits, through the same path as Quit. macOS never gets here. The quit runs after
/// this window's update, which is still open here.
fn may_close(_: &mut Window, cx: &mut App) -> bool {
    if cx.windows().len() > 1 {
        return true;
    }
    cx.defer(request_quit);
    false
}

/// Quit: the agents this app started are stopped, after the alert when one of them is busy (a turn running or a
/// request waiting). Agents the app did not start are left alone. `mu agent list` is read in the background first;
/// when it cannot be read, no agent is stopped.
pub fn request_quit(cx: &mut App) {
    quit_with(cx, launch::mu_binary(), Started::path(), quit::STOP_WAIT, Rc::new(|cx| cx.quit()));
}

/// What ends the app once the agents are dealt with.
type Done = Rc<dyn Fn(&mut App)>;

fn quit_with(cx: &mut App, mu: PathBuf, path: PathBuf, wait: Duration, done: Done) {
    // The listing and the agents this app started are read together, off the UI thread.
    let listed = guard::spawn(cx.background_executor(), {
        let (mu, path) = (mu.clone(), path.clone());
        move || launch::list_agents(&mu).map(|live| (live, Started::load(&path)))
    });
    cx.spawn(async move |cx| match listed.await {
        Ok((live, started)) => cx.update(|cx| decide_quit(cx, mu, path, wait, &live, &started, done)),
        Err(why) => cx.update(|cx| quit_unlisted(cx, &why, done)),
    })
    .detach();
}

/// `mu agent list` failed: nothing is stopped or forgotten, and the alert says so.
fn quit_unlisted(cx: &mut App, why: &str, done: Done) {
    let Some(first) = cx.windows().into_iter().find_map(|any| any.downcast::<Root>()) else {
        return done(cx);
    };
    let Ok(asked) = first.update(cx, |_, w, cx| quit::ask_unlisted(w, cx, why)) else { return };
    cx.spawn(async move |cx| {
        if asked.await {
            cx.update(|cx| done(cx));
        }
    })
    .detach();
}

/// The quit once the agents are known: at once when none is busy, else after the alert.
fn decide_quit(
    cx: &mut App,
    mu: PathBuf,
    path: PathBuf,
    wait: Duration,
    live: &[AgentRow],
    started: &Started,
    done: Done,
) {
    let plan = quit::plan(started, live);
    if plan.busy == 0 {
        return stop_and_quit(cx, mu, path, wait, plan, done);
    }
    let Some(first) = cx.windows().into_iter().find_map(|any| any.downcast::<Root>()) else {
        return done(cx);
    };
    let Ok(asked) = first.update(cx, |_, w, cx| quit::ask(w, cx, plan.busy)) else { return };
    cx.spawn(async move |cx| {
        let choice = asked.await;
        cx.update(|cx| match choice {
            Choice::Cancel => {}
            Choice::LeaveRunning => done(cx),
            Choice::StopAndQuit => stop_and_quit(cx, mu, path, wait, plan, done),
        })
    })
    .detach();
}

/// Stops the agents in the background, waiting up to `wait` for them, prints what did not stop, and quits. Only an
/// agent that is gone leaves `started.json`.
fn stop_and_quit(cx: &mut App, mu: PathBuf, path: PathBuf, wait: Duration, plan: quit::Plan, done: Done) {
    let quit::Plan { stop, forget, .. } = plan;
    // What the window holds now is what the next start restores: stopping the agents empties the tiles, and that
    // must not be written over it. (Tests run quits in one process; they do not freeze it.)
    #[cfg(not(test))]
    crate::workspace::freeze();
    let stopping = guard::spawn(cx.background_executor(), move || {
        for id in &forget {
            // Best effort: an id left in the file names an agent that is stopped, which quitting finds nothing to stop.
            // gate: allow(destructive-without-confirmed) forgets ids of agents that are already gone; no agent is touched
            ux::best_effort(Started::remove(&path, id));
        }
        quit::stop_all(&mu, &path, &stop, wait)
    });
    cx.spawn(async move |cx| {
        for failure in stopping.await {
            // gate: allow(swallowed-error) the app is quitting: no window is left to show it in
            eprintln!("mu: {failure}");
        }
        cx.update(|cx| done(cx))
    })
    .detach();
}

#[cfg(test)]
mod tests;
