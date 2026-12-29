//! The app's windows: each a shell (tabs of tiles, `shell.rs`) opened by `open_main_window`, those the last run
//! left open reopened by `start`, a second launch handed to one (`listen_for_launches`), and quitting. A window's
//! root is gpui-component's `Root` over the `Shell`, which is what the Textarea needs. What the app does as a whole
//! (Quit, Settings, the windows' own keys) is read off the action stream here and goes to the window the user is in
//! (`windows.rs`).
//!
//! `let _ = handle.update(..)`: the error is the window having closed, and then there is nothing to tell.

use crate::guard;
use crate::handoff;
use crate::keys::{self, Run};
use crate::launch::{self, AgentRow, Started};
use crate::layouts::Layouts;
use crate::menus;
use crate::palette::Kind;
use crate::quit::{self, Choice};
use crate::session::DraftSettings;
use crate::settings;
use crate::shell::{AgentOptions, Shell};
use crate::theme::{self, Theme};
use crate::ux;
use crate::windows;
use crate::workspace::{Mode, OpenWindows, WindowState, Workspace};
use gpui::{
    App, AppContext, Bounds, Entity, PromptButton, PromptLevel, TitlebarOptions, WindowBounds, WindowHandle,
    WindowOptions, point, px, size,
};
use gpui_component::Root;
use mu_base::config::{Configs, DisplayFold};
use mu_common::paths::Home;
use mu_front::block::Fold;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tokio::sync::mpsc::UnboundedReceiver;

/// What a window reads from the file system before it opens: the UI thread asks it for nothing after that.
pub struct Preload {
    cfg: Configs,
    layouts: Layouts,
    /// The profile the window starts on.
    home: Home,
    /// The window as it was left, and the agents running now (what its sessions attach to): read together, as a
    /// session whose agent is not listed is started again on its file.
    workspace: Option<(Workspace, Result<Vec<AgentRow>, String>)>,
    local: Option<crate::hub::Local>,
    /// Why the window could not be prepared (a saved layout that cannot be read, a profile folder that cannot be
    /// made), for the alert.
    problem: Option<String>,
}

impl Preload {
    /// A window on `home`'s profile that opens `workspace` when there is one, else a new tab, with the agents it
    /// attaches to and the profile's config. A named profile's folder is made first (a profile named for the first
    /// time). A listing an `earlier` window of the profile made is used again.
    fn new(home: Home, workspace: Option<Workspace>, problem: Option<String>, earlier: &[Preload]) -> Self {
        launch::init();
        let folder = home
            .profile()
            // gate: allow(ui-thread-io) the caller runs this off the UI thread
            .and_then(|_| std::fs::create_dir_all(home.profile_home()).err())
            .map(|e| format!("the profile's folder could not be created: {e}"));
        let problem = Some(problem.into_iter().chain(folder).collect::<Vec<_>>().join("\n")).filter(|p| !p.is_empty());
        let mut local = None;
        let workspace = workspace.map(|w| {
            let listed = match Self::listed(earlier, &home) {
                Some(rows) => Ok(rows.to_vec()),
                None => {
                    let (rows, stream) = crate::hub::Local::restore(&home);
                    local = stream;
                    rows
                }
            };
            (w, listed)
        });
        Self { cfg: Configs::load_in(&home), layouts: Layouts::load(&home), home, workspace, local, problem }
    }

    /// A window that opens the layout parked for its profile (`found`, as a claim or a take read it), else a new tab.
    fn parked(home: Home, found: Result<Option<Workspace>, String>, earlier: &[Preload]) -> Self {
        match found {
            Ok(workspace) => Self::new(home, workspace, None, earlier),
            Err(why) => Self::new(home, None, Some(why), earlier),
        }
    }

    /// The agents one of `windows` listed for `home`'s profile.
    fn listed<'a>(windows: &'a [Preload], home: &Home) -> Option<&'a [AgentRow]> {
        windows.iter().filter(|p| p.home.profile_home() == home.profile_home()).find_map(|p| match &p.workspace {
            Some((_, Ok(rows))) => Some(rows.as_slice()),
            _ => None,
        })
    }
}

/// What the app opens at start: the windows the last run left open, each with its profile and layout, and the one
/// to bring forward.
pub struct Launch {
    windows: Vec<Preload>,
    /// The window brought forward, whose profile supplies the keys and zoom.
    front: usize,
    problem: Option<String>,
}

/// `home` with its profile made explicit, as every window's is: its children run under it whatever the environment says.
pub fn explicit(home: Home) -> Home {
    let profile = home.profile().map(str::to_string);
    home.with_profile(profile)
}

impl Launch {
    /// Reads `windows.json` and what each of its windows needs, off the UI thread (before the first window exists).
    /// A file that lists windows restores them and adds none: a window on the profile `home` names is added (or
    /// brought forward) only when `chosen`, that is when `--profile` was passed. A file that lists none (the last
    /// window had closed) opens a window on the profile it was on, else on `home`'s, claiming that profile's parked
    /// layout (the one a run before `windows.json` left), else a new tab.
    pub fn read(home: Home, chosen: bool) -> Self {
        let home = explicit(home);
        let (saved, problem) = match OpenWindows::load(&home) {
            Ok(file) => (file, None),
            Err(why) => (None, Some(why)),
        };
        let saved_front = saved.as_ref().map_or(0, |f| f.front);
        let last = saved.as_ref().and_then(OpenWindows::last);
        let mut windows: Vec<Preload> = Vec::new();
        for w in saved
            .into_iter()
            .flat_map(|f| f.windows)
            .filter(|w| w.profile.as_deref().is_none_or(mu_common::paths::valid_profile_name))
        {
            let next = Preload::new(home.clone().with_profile(w.profile), Some(w.workspace), None, &windows);
            windows.push(next);
        }
        let front = if windows.is_empty() || chosen {
            let profile = match (&last, chosen) {
                (Some(last), false) => last.clone().filter(|p| mu_common::paths::valid_profile_name(p)),
                _ => home.profile().map(str::to_string),
            };
            let wanted = home.clone().with_profile(profile);
            match windows.iter().position(|w| w.home.profile_home() == wanted.profile_home()) {
                Some(at) => at,
                None => {
                    let parked = Preload::parked(wanted.clone(), Workspace::take(&wanted), &windows);
                    windows.push(parked);
                    windows.len() - 1
                }
            }
        } else {
            saved_front.min(windows.len() - 1)
        };
        Self { windows, front, problem }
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

/// How far each window after the first is moved from the centre, so it does not hide the one before.
const CASCADE: f32 = 28.0;

/// Starts the app: the keys and menus, the app's handlers, and the windows (`open_main_window`), the front one
/// last. Returns the window of the profile it was started under and its shell (the end-to-end tests drive them).
pub fn start(cx: &mut App, launch: Launch) -> Option<(WindowHandle<Root>, gpui::Entity<Shell>)> {
    crate::guard::mark_ui_thread();
    windows::started(cx);
    cx.on_app_quit(crate::hub::ProjectWrites::finish).detach();
    let Launch { windows: pre, front, problem } = launch;
    let launched = &pre[front].cfg;
    keys::set_keyboard(launched.mu.gui.keyboard);
    let mut warnings = keys::install(cx, &launched.mu.keys);
    warnings.extend(problem);
    menus::set_menus(cx, menus::Marks::default());
    crate::zoom::follow(cx, launched.mu.gui.zoom);
    install_handlers(cx);
    let opened: Vec<Option<(WindowHandle<Root>, Entity<Shell>)>> =
        pre.into_iter().map(|p| open_main_window(cx, p, std::mem::take(&mut warnings))).collect();
    let Some(first) = opened.iter().flatten().next().cloned() else {
        // gate: allow(swallowed-error) no window exists to show it in, and the app quits
        eprintln!("mu-gui: cannot open the window");
        cx.quit();
        return None;
    };
    windows::opened(cx);
    cx.on_window_closed(|cx, _| windows::prune(cx)).detach();
    cx.activate(true);
    // The last window opened is in front; with several, the front one is brought forward.
    if opened.len() > 1
        && let Some((handle, _)) = opened.get(front).and_then(Option::as_ref)
    {
        ux::gone::window(handle, cx, |_, window, _| window.activate_window());
    }
    opened.get(front).cloned().flatten().or(Some(first))
}

/// Opens a window on `pre`'s profile: its saved layout when it has one, else a new tab. `warnings` are shown with
/// the config's, in one alert.
pub fn open_main_window(
    cx: &mut App,
    pre: Preload,
    mut warnings: Vec<String>,
) -> Option<(WindowHandle<Root>, Entity<Shell>)> {
    let Preload { cfg, layouts, home, workspace, local, problem } = pre;
    warnings.splice(0..0, cfg.warnings.clone());
    warnings.extend(problem);
    let km = Rc::new(keys::build(&cfg.mu.keys).0);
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
    let zoom = cfg.mu.gui.zoom;

    let open = windows::all(cx).len();
    let offset = px(CASCADE * (open % 8) as f32);
    let mut bounds = Bounds::centered(None, size(px(1500.), px(900.)), cx);
    bounds.origin = point(bounds.origin.x + offset, bounds.origin.y + offset);
    let window_bounds = workspace
        .as_ref()
        .and_then(|(w, _)| w.window.as_ref())
        .and_then(|w| saved_bounds(w, cx))
        .unwrap_or(WindowBounds::Windowed(bounds));
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        // The title bar is transparent, so the tab bar sits in it, as the sketch's does.
        titlebar: Some(TitlebarOptions {
            title: Some(windows::title(&home).into()),
            appears_transparent: true,
            ..Default::default()
        }),
        // Both side bars and a transcript column the width of the palette.
        window_min_size: Some(size(
            crate::zoom::px_at(zoom, theme::metrics::LEFT_BAR_W + theme::metrics::PALETTE_W),
            crate::zoom::px_at(zoom, theme::metrics::FLOAT_H),
        )),
        ..Default::default()
    };
    let mut shell_view = None;
    let handle = cx.open_window(options, |window, cx| {
        let shell = cx.new(|cx| Shell::new(km.clone(), t.clone(), opts, layouts, home.clone(), window, cx));
        if !cfg!(target_os = "macos") {
            window.on_window_should_close(cx, move |_, cx| may_close(cx));
        }
        shell_view = Some(shell.clone());
        cx.new(|cx| Root::new(shell, window, cx))
    });
    let (Ok(handle), Some(shell)) = (handle, shell_view) else { return None };
    windows::register(cx, handle, &shell, home.clone(), workspace.as_ref().map(|(w, _)| w.clone()));
    let sources = cfg.mu.session_sources();
    shell.update(cx, |s, cx| {
        s.set_sources(sources, cx);
        s.enable_updates(cfg.mu.update.check, cx);
    });
    if let Some((_, Err(why))) = &workspace {
        warnings.push(format!("The window's last layout was not restored, as the agents cannot be listed: {why}"));
    }
    ux::gone::window(&handle, cx, |_, window, cx| {
        shell.update(cx, |s, cx| {
            s.start_prs(cfg.mu.github.enabled, window, cx);
            s.start_quotas(cx);
            let restored = match &workspace {
                Some((saved, Ok(live))) => s.restore_workspace(saved, live, window, cx),
                Some((_, Err(_))) => false,
                None => false,
            };
            if !restored {
                s.new_tab(window, cx);
                s.show_agent_list(window, cx);
            }
            s.persist_workspace_on(window, cx);
            s.start_discovery(local.zip(workspace.map(|(_, live)| live)), window, cx);
            s.listen(window, cx);
        });
        // The window has not been drawn yet: the composer takes the keys once it has.
        let shell = shell.clone();
        window.defer(cx, move |window, cx| shell.update(cx, |s, cx| s.focus_default(window, cx)));
    });
    if !warnings.is_empty() {
        alert(handle, &warnings, cx);
    }
    Some((handle, shell))
}

/// A new window on `home`'s profile: the layout parked for it (a window of the profile that closed, or one that
/// switched away), which it claims, else a new tab. The config and layouts are read in the background first. Run
/// after the update that asks for it: the windows' tiles are read to leave out what another window shows.
pub fn new_window(cx: &mut App, home: Home) {
    cx.defer(move |cx| {
        let claim = windows::claim(cx, &home, None);
        let read = guard::spawn(cx.background_executor(), move || Preload::parked(home, claim.read(), &[]));
        cx.spawn(async move |cx| {
            let pre = read.await;
            cx.update(|cx| {
                if open_main_window(cx, pre, Vec::new()).is_some() {
                    windows::opened(cx);
                    cx.activate(true);
                }
            });
        })
        .detach();
    });
}

/// Serves the launches a second process hands over (`handoff.rs`) and removes `socket` when the app quits.
pub fn listen_for_launches(cx: &mut App, socket: PathBuf, mut launches: UnboundedReceiver<handoff::Request>) {
    cx.spawn(async move |cx| {
        while let Some(request) = launches.recv().await {
            cx.update(|cx| open_for(cx, request.open.profile));
        }
    })
    .detach();
    cx.on_app_quit(move |cx| {
        let socket = socket.clone();
        guard::spawn(cx.background_executor(), move || handoff::remove(&socket))
    })
    .detach();
}

/// A second launch: the window of `profile` the user used last comes forward, else one opens on it (as New Window
/// does); with no profile named, the window the user is in comes forward, or a window opens when none is left.
fn open_for(cx: &mut App, profile: Option<String>) {
    let entry = match profile {
        Some(profile) => {
            let home = Home::from_env().with_profile(Some(profile));
            match windows::last_on(cx, &home) {
                Some(entry) => Some(entry),
                None => return new_window(cx, home),
            }
        }
        None => windows::active(cx),
    };
    match entry {
        Some(entry) => {
            ux::gone::window(&entry.handle, cx, |_, window, _| window.activate_window());
            cx.activate(true);
        }
        None => new_window(cx, windows::last_home(cx).unwrap_or_else(launch_home)),
    }
}

/// The Dock icon was clicked while no window is open (macOS): a window opens on the profile the last one was on,
/// claiming its parked layout.
pub fn reopen(cx: &mut App) {
    if windows::count(cx) == 0 {
        new_window(cx, windows::last_home(cx).unwrap_or_else(launch_home));
    }
}

/// The profile the process was started under, as a window's `Home`.
fn launch_home() -> Home {
    explicit(Home::from_env())
}

/// The handlers of the actions the app takes itself, for whichever window is active.
fn install_handlers(cx: &mut App) {
    on_window_actions(cx, request_quit, open_settings, window_op);
}

/// The window actions the app takes itself, whatever view has the focus: Quit (a menu item, Cmd+Q, Ctrl+X Ctrl+C),
/// Settings, and the windows' own (`window_op`: closing the last tile (Cmd+W), which the shell lets through when it
/// would close the window, and opening, closing and cycling windows). One listener for all of them: GPUI runs the
/// global listeners of a type last to first and stops at the first that does not propagate, so a second listener
/// would hide the first.
pub(crate) fn on_window_actions(
    cx: &mut App,
    quit: impl Fn(&mut App) + 'static,
    settings: impl Fn(&mut App) + 'static,
    windows: impl Fn(&'static str, &mut App) + 'static,
) {
    cx.on_action(move |run: &Run, cx: &mut App| match (run.ctx, run.name) {
        ("window", "quit") => quit(cx),
        ("window", "settings") => settings(cx),
        ("window", name @ ("close_tile" | "close_window" | "new_window" | "new_window_profile" | "next_window")) => {
            windows(name, cx)
        }
        ("menu", name) => match menus::System::of(name) {
            Some(op) => menus::run_system(op, cx),
            None => cx.propagate(),
        },
        _ => cx.propagate(),
    });
}

/// A window action of the app's own, for the window the user is in. Deferred: the action comes from inside that
/// window's update (a key or its menu), and a window that is being updated cannot be updated again.
fn window_op(name: &'static str, cx: &mut App) {
    cx.defer(move |cx| match name {
        "close_tile" | "close_window" => close_active(cx),
        "new_window" => {
            let home = windows::active(cx).map_or_else(launch_home, |e| e.home);
            new_window(cx, home);
        }
        "new_window_profile" => {
            if let Some(entry) = windows::active(cx)
                && let Some(shell) = entry.shell()
            {
                ux::gone::window(&entry.handle, cx, |_, window, cx| {
                    shell.update(cx, |s, cx| s.profile_picker(Kind::WindowProfile, window, cx));
                });
            }
        }
        "next_window" => {
            if let Some(active) = windows::active(cx)
                && let Some(next) = windows::after(cx, active.handle.window_id())
            {
                ux::gone::window(&next.handle, cx, |_, window, _| window.activate_window());
            }
        }
        _ => {}
    });
}

/// Closes the window the user is in; the last window quits, through the same path as Quit. The window's agents keep
/// running: closing it detaches its sessions.
fn close_active(cx: &mut App) {
    windows::prune(cx);
    match windows::active(cx).filter(|_| windows::all(cx).len() > 1) {
        Some(entry) => ux::gone::window(&entry.handle, cx, |_, window, _| window.remove_window()),
        None => request_quit(cx),
    }
}

/// Opens Settings for the window the user is in.
fn open_settings(cx: &mut App) {
    // Deferred: the action comes from inside the main window's update (a key or its menu), and a window that
    // is being updated cannot be updated again, so reading the hosts then would find none.
    cx.defer(move |cx: &mut App| {
        let Some(entry) = windows::active(cx) else { return };
        let Some(shell) = entry.shell() else { return };
        let handle = entry.handle;
        let hosts = handle
            .update(cx, |_, window, cx| shell.update(cx, |s, cx| s.settings_hosts(window, cx)))
            // gate: allow(swallowed-error) a closed main window has no hosts to list: Settings opens with none
            .unwrap_or_default();
        let home = entry.home;
        let at = home.clone();
        // A flow runs in a window on the profile, the one the user used last.
        let launch: settings::model::Launch = Rc::new(move |host, start, item, cx| {
            let Some(main) = windows::last_on(cx, &at) else {
                return Err("No window is open on this profile.".into());
            };
            let Some(shell) = main.shell() else { return Err("The main window is closed.".into()) };
            main.handle
                .update(cx, |_, window, cx| shell.update(cx, |s, cx| s.setup_on_host(host, start, item, window, cx)))
                .unwrap_or_else(|_| Err("The main window is closed.".into()))
        });
        // The config is the profile's: every window on it takes it.
        let at = home.clone();
        let apply: settings::model::Apply = Rc::new(move |cfg, cx| {
            for entry in windows::on_profile(cx, &at) {
                if let Some(shell) = entry.shell() {
                    ux::gone::window(&entry.handle, cx, |_, window, cx| {
                        shell.update(cx, |s, cx| {
                            s.start_prs(cfg.mu.github.enabled, window, cx);
                            s.apply_config(cfg, window, cx);
                        });
                    });
                }
            }
        });
        settings::open(cx, home, hosts, launch, apply);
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

/// Linux: closing a window that is not the last just closes it (its agents keep running); closing the last quits,
/// through the same path as Quit. macOS never gets here. The quit runs after this window's update, which is still
/// open here: the window is not among the ones `cx` lists, so the registry counts them.
pub(crate) fn may_close(cx: &mut App) -> bool {
    if windows::count(cx) > 1 {
        return true;
    }
    cx.defer(request_quit);
    false
}

/// One profile's share of a quit: the `mu` that lists and stops its agents, and the file of the agents this app
/// started under it.
pub(crate) struct Target {
    pub(crate) mu: launch::Mu,
    pub(crate) path: PathBuf,
}

/// Quit: the agents this app started, under every profile a window is open on, are stopped, after one alert when
/// one of them is busy (a turn running or a request waiting). Agents the app did not start are left alone. `mu agent
/// list` is read in the background first; when it cannot be read, no agent is stopped.
pub fn request_quit(cx: &mut App) {
    windows::prune(cx);
    let mut homes = windows::homes(cx);
    if homes.is_empty() {
        homes.push(launch_home());
    }
    let targets = homes.iter().map(|h| Target { mu: launch::Mu::new(h), path: Started::path(h) }).collect::<Vec<_>>();
    quit_with(
        cx,
        targets,
        quit::stop_all,
        Rc::new(|cx| {
            windows::quitting(cx);
            cx.quit()
        }),
    );
}

/// What ends the app once the agents are dealt with.
type Done = Rc<dyn Fn(&mut App)>;
type StopAgents = fn(&launch::Mu, &Path, &[String]) -> Vec<String>;

fn quit_with(cx: &mut App, targets: Vec<Target>, stop: StopAgents, done: Done) {
    // The listings and the agents this app started are read together, off the UI thread.
    let listed = guard::spawn(cx.background_executor(), move || {
        targets
            .into_iter()
            .map(|t| {
                let live = launch::list_agents(&t.mu)?;
                Ok((Started::load(&t.path), t, live))
            })
            .collect::<Result<Vec<_>, String>>()
    });
    cx.spawn(async move |cx| match listed.await {
        Ok(read) => cx.update(|cx| decide_quit(cx, read, stop, done)),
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
fn decide_quit(cx: &mut App, read: Vec<(Started, Target, Vec<AgentRow>)>, stop: StopAgents, done: Done) {
    let plans: Vec<(Target, quit::Plan)> =
        read.into_iter().map(|(started, target, live)| (target, quit::plan(&started, &live))).collect();
    let busy: usize = plans.iter().map(|(_, p)| p.busy).sum();
    if busy == 0 {
        return stop_and_quit(cx, plans, stop, done);
    }
    let Some(first) = windows::active(cx)
        .map(|e| e.handle)
        .or_else(|| cx.windows().into_iter().find_map(|any| any.downcast::<Root>()))
    else {
        return done(cx);
    };
    let lines: Vec<String> = plans.iter().filter_map(|(t, p)| quit::summary(t.mu.home().profile(), p)).collect();
    let Ok(asked) = first.update(cx, |_, w, cx| quit::ask(w, cx, busy, &lines)) else { return };
    cx.spawn(async move |cx| {
        let choice = asked.await;
        cx.update(|cx| match choice {
            Choice::Cancel => {}
            Choice::LeaveRunning => done(cx),
            Choice::StopAndQuit => stop_and_quit(cx, plans, stop, done),
        })
    })
    .detach();
}

/// Stops the agents of every profile in the background, each under its own, prints what did not stop, and quits.
/// Only an agent that is gone leaves its `started.json`.
fn stop_and_quit(cx: &mut App, plans: Vec<(Target, quit::Plan)>, stop: StopAgents, done: Done) {
    // What the windows hold now is what the next start restores: stopping the agents empties the tiles, and that
    // must not be written over it. When the quit does not end the app, the files follow the windows again.
    windows::stopping(cx);
    let stopping = guard::spawn(cx.background_executor(), move || {
        std::thread::scope(|scope| {
            let runs: Vec<_> = plans
                .iter()
                .map(|(target, plan)| {
                    scope.spawn(move || {
                        for id in &plan.forget {
                            // Best effort: an id left in the file names an agent that is stopped, which quitting finds nothing to stop.
                            // gate: allow(destructive-without-confirmed) forgets ids of agents that are already gone; no agent is touched
                            ux::best_effort(Started::remove(&target.path, id));
                        }
                        stop(&target.mu, &target.path, &plan.stop)
                    })
                })
                .collect();
            runs.into_iter()
                .flat_map(|run| run.join().unwrap_or_else(|_| vec!["a stop did not finish".to_string()]))
                .collect::<Vec<_>>()
        })
    });
    cx.spawn(async move |cx| {
        for failure in stopping.await {
            // gate: allow(swallowed-error) the app is quitting: no window is left to show it in
            eprintln!("mu: {failure}");
        }
        cx.update(|cx| {
            done(cx);
            windows::stopped(cx);
        })
    })
    .detach();
}

#[cfg(test)]
mod tests;
