//! The app's window: one window with one session tile, the start of the agent behind it, and quitting. The window's
//! root is gpui-component's `Root` over the `SessionView`, which is what the Textarea needs.

use crate::bridge::Session;
use crate::keys::{self, Run};
use crate::launch::{self, Started};
use crate::menus;
use crate::quit::{self, Choice};
use crate::session::SessionView;
use crate::theme::{self, Theme};
use gpui::{
    App, AppContext, Bounds, Entity, PromptButton, PromptLevel, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, px, size,
};
use gpui_component::Root;
use mu_base::config::{Configs, DisplayFold};
use mu_front::agent_view::AgentView;
use mu_front::block::Fold;
use mu_front::keymap::Keymap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Starts the app: the keys and menus, the window with its tile, and the agent the tile attaches to.
pub fn start(cx: &mut App) {
    let cfg = Configs::load();
    let mut warnings = cfg.warnings.clone();
    warnings.extend(keys::install(cx, &cfg.mu.keys));
    menus::set_menus(cx);
    // Quit is the window's, whatever window has the focus (a menu item, Cmd+Q, Ctrl+X Ctrl+C).
    cx.on_action(|run: &Run, cx: &mut App| {
        if run.ctx == "window" && run.name == "quit" {
            request_quit(cx);
        }
    });

    let km = Rc::new(Keymap::build(&cfg.mu.keys).0);
    let t = Theme::build(palette_index(&cfg.mu.theme.source));
    let fold = match cfg.mu.display.fold {
        Some(DisplayFold::Expanded) => Fold::Expanded,
        _ => Fold::Folded,
    };
    let agent = AgentView::new(!cfg.hide_thinking_block(), cfg.smooth_streaming()).with_fold(fold);

    let bounds = Bounds::centered(None, size(px(1500.), px(900.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // The title bar is transparent, so the tile's header sits in it, as the sketch's does.
        titlebar: Some(TitlebarOptions { title: Some("mu".into()), appears_transparent: true, ..Default::default() }),
        ..Default::default()
    };
    let mut session_view = None;
    let handle = cx.open_window(options, |window, cx| {
        if !cfg!(target_os = "macos") {
            window.on_window_should_close(cx, may_close);
        }
        let view = cx.new(|cx| SessionView::new(agent, km.clone(), t.clone(), window, cx));
        session_view = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });
    let (Ok(handle), Some(view)) = (handle, session_view) else {
        eprintln!("mu-gui: cannot open the window");
        cx.quit();
        return;
    };
    if !warnings.is_empty() {
        alert(handle, &warnings, cx);
    }
    start_agent(handle, view, cx);
    cx.activate(true);
}

/// The palette named by `[theme] source`, or the first one: the app has the sketch's palettes only.
fn palette_index(source: &str) -> usize {
    theme::palette_names().iter().position(|n| *n == source).unwrap_or(0)
}

/// Starts the agent in the background (the mu binary runs in a child process) and attaches the tile to it. A
/// failure is shown in the tile.
fn start_agent(handle: WindowHandle<Root>, view: Entity<SessionView>, cx: &mut App) {
    let mu = launch::mu_binary();
    let cwd = launch::start_dir();
    cx.spawn(async move |cx| {
        let started =
            cx.background_executor().spawn(async move { launch::start_agent(&mu, &cwd).map(|id| (id, mu)) }).await;
        cx.update(|cx| match started {
            Ok((id, mu)) => attach(handle, view, id, &mu, cx),
            Err(why) => {
                let _ = handle.update(cx, |_, window, cx| {
                    view.update(cx, |v, cx| v.start_failed(format!("the agent did not start: {why}"), window, cx))
                });
            }
        })
    })
    .detach();
}

fn attach(handle: WindowHandle<Root>, view: Entity<SessionView>, id: String, mu: &Path, cx: &mut App) {
    if let Err(e) = Started::add(&Started::path(), &id) {
        let why = format!("cannot record the agent in {}: {e}", Started::path().display());
        let _ = handle.update(cx, |_, window, cx| view.update(cx, |v, cx| v.start_failed(why, window, cx)));
        return;
    }
    let link = launch::link_to(mu, &id);
    match Session::start(link) {
        Ok(session) => {
            let _ = handle.update(cx, |_, window, cx| {
                view.update(cx, |v, cx| {
                    v.set_agent_id(id);
                    v.attach(session, window, cx);
                })
            });
        }
        Err(e) => {
            let why = format!("cannot start the session's thread: {e}");
            let _ = handle.update(cx, |_, window, cx| view.update(cx, |v, cx| v.start_failed(why, window, cx)));
        }
    }
}

/// The start-up warnings, as one native alert over the window.
fn alert(handle: WindowHandle<Root>, lines: &[String], cx: &mut App) {
    let detail = lines.join("\n");
    let _ = handle.update(cx, |_, window, cx| {
        let answer = window.prompt(
            PromptLevel::Warning,
            "mu found problems in its settings",
            Some(&detail),
            &[PromptButton::ok("OK")],
            cx,
        );
        cx.spawn(async move |_, _| {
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
/// request waiting). Agents the app did not start are left alone.
pub fn request_quit(cx: &mut App) {
    let mut attached = Vec::new();
    let mut first = None;
    for any in cx.windows() {
        let Some(h) = any.downcast::<Root>() else { continue };
        first.get_or_insert(h);
        let facts = h.read_with(cx, |root, cx| {
            root.view().clone().downcast::<SessionView>().ok().and_then(|v| v.read(cx).attached())
        });
        if let Ok(Some(a)) = facts {
            attached.push(a);
        }
    }
    let path = Started::path();
    let plan = quit::plan(&Started::load(&path), &attached);
    let mu: PathBuf = launch::mu_binary();
    if plan.busy == 0 {
        stop_and_quit(cx, mu, path, plan.stop);
        return;
    }
    let asked = match first {
        Some(h) => match h.update(cx, |_, w, cx| quit::ask(w, cx, plan.busy)) {
            Ok(task) => task,
            Err(_) => return,
        },
        None => return cx.quit(),
    };
    cx.spawn(async move |cx| {
        let choice = asked.await;
        cx.update(|cx| match choice {
            Choice::Cancel => {}
            Choice::LeaveRunning => cx.quit(),
            Choice::StopAndQuit => stop_and_quit(cx, mu, path, plan.stop),
        })
    })
    .detach();
}

/// Stops the agents in the background, prints what did not stop, and quits.
fn stop_and_quit(cx: &mut App, mu: PathBuf, path: PathBuf, ids: Vec<String>) {
    let stopping = cx.background_executor().spawn(async move { quit::stop_all(&mu, &path, &ids) });
    cx.spawn(async move |cx| {
        for failure in stopping.await {
            eprintln!("mu: {failure}");
        }
        cx.update(|cx| cx.quit())
    })
    .detach();
}
