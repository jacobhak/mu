//! The app's main windows: each with its shell and the profile it runs under, in the order they opened, and which
//! one the user used last. What the app does as a whole (a key, a menu item, a quit) goes to the active one.
//!
//! The registry is a GPUI global, read and changed on the UI thread. It holds each shell weakly (a window owns its
//! shell), and the profile beside it so that reading it does not need the shell, which may be in the middle of an
//! update.
//!
//! It also keeps what outlives a window. Each window's layout as it last was goes to `windows.json`, which lists
//! every open window (and, once the last one has closed, the profile it was on); a window that closes is parked as
//! its profile's layout (`workspace.json`), which the next window on that profile claims, once. The files are
//! written one at a time, in the order they were queued, so that each is a whole file and the last queued is the
//! last written.

use crate::guard;
use crate::shell::{SessionKey, Shell};
use crate::workspace::{self, OpenWindows, SavedWindow, Workspace};
use gpui::{App, Entity, EntityId, Global, WeakEntity, Window, WindowHandle, WindowId};
use gpui_component::Root;
use mu_common::paths::Home;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Entry {
    pub handle: WindowHandle<Root>,
    shell: WeakEntity<Shell>,
    pub home: Home,
    /// When the window was last in front: higher is later.
    used: u64,
}

impl Entry {
    /// The window's shell; `None` once the window has closed.
    pub fn shell(&self) -> Option<Entity<Shell>> {
        self.shell.upgrade()
    }
}

#[derive(Default)]
struct Windows {
    entries: Vec<Entry>,
    clock: u64,
    /// Each window's layout as it last was: what `windows.json` holds of it, and what parking it saves.
    saved: HashMap<WindowId, Workspace>,
    /// The layouts parked in this run, by profile folder; `None` once a window has claimed it.
    parked: HashMap<PathBuf, Option<Workspace>>,
    writes: VecDeque<Write>,
    writing: bool,
    /// The app is quitting: its agents stop and its tiles go with them, and what that leaves is not what the user
    /// left, so nothing is written from then on.
    quitting: bool,
    /// Quits that are stopping agents: the tiles empty as they stop, so nothing is written meanwhile. A quit that
    /// does not end the app (`stopped`) lets go of it, and the files follow the windows again.
    stopping: usize,
    /// The profile of the window that closed last, once none is left: where the next window opens.
    last: Option<Home>,
    /// The hub of the window used last, held past its window: on macOS the app outlives its last window, and that
    /// profile's polls and notifications go on until a window opens again.
    front_hub: Option<Entity<crate::hub::Hub>>,
}

impl Windows {
    fn frozen(&self) -> bool {
        self.quitting || self.stopping > 0
    }
}

/// A file to write or remove.
enum Write {
    Open { path: PathBuf, file: OpenWindows },
    Park { path: PathBuf, workspace: Workspace },
    Clear { path: PathBuf },
}

impl Write {
    fn run(self) -> std::io::Result<()> {
        match self {
            Write::Open { path, file } => file.save_to(&path),
            Write::Park { path, workspace } => workspace.save_to(&path),
            Write::Clear { path } => Workspace::clear(&path),
        }
    }
}

impl Global for Windows {}

/// The window's title: `mu`, and the profile's name under a named profile.
pub fn title(home: &Home) -> String {
    match home.profile() {
        Some(profile) => format!("mu — {profile}"),
        None => "mu".to_string(),
    }
}

/// The title of a profile's Settings window: `Settings`, and the profile's name under a named profile.
pub fn settings_title(home: &Home) -> String {
    match home.profile() {
        Some(profile) => format!("Settings — {profile}"),
        None => "Settings".to_string(),
    }
}

/// Adds a window; it counts as the last one used. `saved` is the layout it opens from, which `windows.json` holds
/// until the window's own first one.
pub fn register(cx: &mut App, handle: WindowHandle<Root>, shell: &Entity<Shell>, home: Home, saved: Option<Workspace>) {
    debug_assert!(home.is_explicit(), "a window's profile is explicit: its children do not inherit the app's");
    let windows = cx.default_global::<Windows>();
    windows.clock += 1;
    let used = windows.clock;
    if let Some(saved) = saved {
        windows.saved.insert(handle.window_id(), saved);
    }
    windows.entries.push(Entry { handle, shell: shell.downgrade(), home: home.clone(), used });
    hold_hub(cx, &home);
    sync_pictures(cx);
}

/// The window runs under `home`: its title says so, and the layout it had belongs to the profile it left.
pub fn set_home(cx: &mut App, window: &mut Window, home: &Home) {
    let id = window.window_handle().window_id();
    let windows = cx.default_global::<Windows>();
    windows.saved.remove(&id);
    if let Some(entry) = windows.entries.iter_mut().find(|e| e.handle.window_id() == id) {
        entry.home = home.clone();
    }
    window.set_window_title(&title(home));
    sync_pictures(cx);
}

/// The window came to the front.
pub fn touch(cx: &mut App, id: WindowId) {
    let windows = cx.default_global::<Windows>();
    windows.clock += 1;
    let used = windows.clock;
    let Some(entry) = windows.entries.iter_mut().find(|e| e.handle.window_id() == id) else {
        return;
    };
    entry.used = used;
    let home = entry.home.clone();
    hold_hub(cx, &home);
}

/// `home`'s hub is the one held past its windows.
fn hold_hub(cx: &mut App, home: &Home) {
    if let Some(hub) = crate::hub::Hub::of(cx, home) {
        cx.default_global::<Windows>().front_hub = Some(hub);
    }
}

/// Forgets the windows that have closed: each is parked under its profile, and `windows.json` loses it.
pub fn prune(cx: &mut App) {
    let open = open_ids(cx);
    let windows = cx.default_global::<Windows>();
    let (live, gone): (Vec<Entry>, Vec<Entry>) = std::mem::take(&mut windows.entries)
        .into_iter()
        .partition(|e| open.contains(&e.handle.window_id()) && e.shell().is_some());
    windows.entries = live;
    if windows.entries.is_empty()
        && let Some(last) = gone.iter().max_by_key(|e| e.used)
    {
        windows.last = Some(last.home.clone());
    }
    let left: Vec<(Home, Option<Workspace>)> =
        gone.into_iter().map(|e| (e.home, windows.saved.remove(&e.handle.window_id()))).collect();
    for (home, saved) in &left {
        if let Some(saved) = saved {
            park(cx, home, saved.clone());
        }
    }
    if let Some((home, _)) = left.first() {
        write_open(cx, home);
    }
    sync_pictures(cx);
}

/// The windows have opened: `windows.json` lists them, with the layouts they opened from.
pub fn opened(cx: &mut App) {
    if let Some(home) = all(cx).first().map(|e| e.home.clone()) {
        write_open(cx, &home);
    }
}

/// The window's layout changed: `windows.json` follows.
pub fn record(cx: &mut App, id: WindowId, workspace: Workspace) {
    let windows = cx.default_global::<Windows>();
    let Some(home) = windows.entries.iter().find(|e| e.handle.window_id() == id).map(|e| e.home.clone()) else {
        return;
    };
    windows.saved.insert(id, workspace);
    write_open(cx, &home);
}

/// The app is quitting: no file is written from now on.
pub fn quitting(cx: &mut App) {
    cx.default_global::<Windows>().quitting = true;
}

/// A quit begins to stop the agents: no file is written until `stopped`, as their tiles empty.
pub fn stopping(cx: &mut App) {
    cx.default_global::<Windows>().stopping += 1;
}

/// The stop that began with `stopping` is over: unless the app is quitting (`quitting`), the files follow the
/// windows again.
pub fn stopped(cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    windows.stopping = windows.stopping.saturating_sub(1);
}

/// Whether the windows' files are being written: not while the app quits or a quit stops its agents.
#[cfg(test)]
pub fn writing(cx: &App) -> bool {
    cx.try_global::<Windows>().is_none_or(|w| !w.frozen())
}

/// The app starts: it is not quitting (a test starts it again in one process).
pub fn started(cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    windows.quitting = false;
    windows.stopping = 0;
    windows.last = None;
    windows.front_hub = None;
}

/// The profile of the window that closed last, while no window is open: where the next one opens.
pub fn last_home(cx: &App) -> Option<Home> {
    cx.try_global::<Windows>().and_then(|w| w.last.clone())
}

/// How many main windows are registered. The window being closed is still among them, as it is not among the ones
/// `cx` lists while it is being updated.
pub fn count(cx: &App) -> usize {
    cx.try_global::<Windows>().map_or(0, |w| w.entries.iter().filter(|e| e.shell().is_some()).count())
}

/// Queues `windows.json`: the open windows with a layout, in the order they opened, and the one used last.
fn write_open(cx: &mut App, home: &Home) {
    let open = all(cx);
    let windows = cx.default_global::<Windows>();
    if windows.frozen() {
        return;
    }
    let (mut list, mut front, mut latest) = (Vec::new(), 0, 0);
    for e in &open {
        let Some(workspace) = windows.saved.get(&e.handle.window_id()) else { continue };
        if e.used >= latest {
            (front, latest) = (list.len(), e.used);
        }
        list.push(SavedWindow { profile: e.home.profile().map(str::to_string), workspace: workspace.clone() });
    }
    let last = open.is_empty().then(|| windows.last.as_ref().map(|h| h.profile().map(str::to_string))).flatten();
    queue(cx, Write::Open { path: home.windows_file(), file: OpenWindows::new(front, list).with_last(last) });
}

/// Parks `workspace` as `home`'s profile's layout, for the next window on that profile.
pub fn park(cx: &mut App, home: &Home, workspace: Workspace) {
    let windows = cx.default_global::<Windows>();
    if windows.frozen() || workspace.tabs.is_empty() {
        return;
    }
    windows.parked.insert(home.profile_home(), Some(workspace.clone()));
    queue(cx, Write::Park { path: workspace::path(home), workspace });
}

/// What a window that opens on a profile picks up of that profile's parked layout (`claim`).
pub struct Claim {
    home: Home,
    /// What this run parked, when it did: `Some(None)` is a layout already claimed.
    held: Option<Option<Workspace>>,
    shown: BTreeSet<String>,
}

/// Claims the layout parked for `home`'s profile: no other window gets it. The agents the profile's windows other
/// than `except` show are not in it.
pub fn claim(cx: &mut App, home: &Home, except: Option<EntityId>) -> Claim {
    let shown = shown(cx, home, except);
    let windows = cx.default_global::<Windows>();
    let held = windows.parked.insert(home.profile_home(), None);
    if matches!(held, Some(Some(_))) {
        queue(cx, Write::Clear { path: workspace::path(home) });
    }
    Claim { home: home.clone(), held, shown }
}

impl Claim {
    /// The layout, read from its file when this run did not park it (which removes the file): off the UI thread.
    pub fn read(self) -> Result<Option<Workspace>, String> {
        let found = match self.held {
            Some(held) => held,
            None => Workspace::take(&self.home)?,
        };
        Ok(found.and_then(|w| w.without_agents(&self.shown)))
    }
}

/// The agents the windows of `home`'s profile show, other than the one whose shell is `except`.
fn shown(cx: &App, home: &Home, except: Option<EntityId>) -> BTreeSet<String> {
    all(cx)
        .into_iter()
        .filter(|e| e.home.profile_home() == home.profile_home())
        .filter_map(|e| e.shell())
        .filter(|s| Some(s.entity_id()) != except)
        .flat_map(|s| s.read(cx).shown_agents(cx))
        .collect()
}

fn queue(cx: &mut App, write: Write) {
    let writes = &mut cx.default_global::<Windows>().writes;
    let pending = matches!(write, Write::Open { .. })
        .then(|| writes.iter_mut().find(|w| matches!(w, Write::Open { .. })))
        .flatten();
    match pending {
        Some(pending) => *pending = write,
        None => writes.push_back(write),
    }
    write_next(cx);
}

/// Starts the next queued write, unless one runs; each one starts the next when it is done.
fn write_next(cx: &mut App) {
    let windows = cx.default_global::<Windows>();
    if windows.writing {
        return;
    }
    let Some(write) = windows.writes.pop_front() else { return };
    windows.writing = true;
    let job = guard::spawn(cx.background_executor(), move || write.run());
    cx.spawn(async move |cx| {
        let done = job.await;
        cx.update(|cx| {
            cx.default_global::<Windows>().writing = false;
            if let Err(why) = done {
                tell(cx, &why);
            }
            write_next(cx);
        });
    })
    .detach();
}

/// A write failed: the window the user is in says so.
fn tell(cx: &mut App, why: &std::io::Error) {
    if let Some(shell) = active(cx).and_then(|e| e.shell()) {
        shell.update(cx, |s, cx| s.show_note(format!("cannot save the windows' layout: {why}"), cx));
    }
}

fn open_ids(cx: &App) -> Vec<WindowId> {
    cx.windows().iter().map(|w| w.window_id()).collect()
}

/// Every open main window, in the order they opened.
pub fn all(cx: &App) -> Vec<Entry> {
    let open = open_ids(cx);
    let Some(windows) = cx.try_global::<Windows>() else { return Vec::new() };
    windows.entries.iter().filter(|e| open.contains(&e.handle.window_id()) && e.shell().is_some()).cloned().collect()
}

/// The main window the user is in: the active one, else the one used last.
pub fn active(cx: &App) -> Option<Entry> {
    let all = all(cx);
    let front = cx.active_window().and_then(|a| all.iter().find(|e| e.handle.window_id() == a.window_id()));
    front.or_else(|| all.iter().max_by_key(|e| e.used)).cloned()
}

/// The window after `id` in the order they opened, wrapping; `None` when it is the only one.
pub fn after(cx: &App, id: WindowId) -> Option<Entry> {
    let all = all(cx);
    let at = all.iter().position(|e| e.handle.window_id() == id)?;
    let next = all.get((at + 1) % all.len())?;
    (next.handle.window_id() != id).then(|| next.clone())
}

/// The windows on `home`'s profile, in the order they opened.
pub fn on_profile(cx: &App, home: &Home) -> Vec<Entry> {
    all(cx).into_iter().filter(|e| e.home.profile_home() == home.profile_home()).collect()
}

/// The window on `home`'s profile used last.
pub fn last_on(cx: &App, home: &Home) -> Option<Entry> {
    on_profile(cx, home).into_iter().max_by_key(|e| e.used)
}

/// Whether `window` is the one the user is in, as far as the app's keys, menus and zoom go: the active main window,
/// or the one used last while another kind of window (Settings, an alert) has the focus. A window that is not
/// registered is the front one when no registered window is.
pub fn is_front(cx: &App, window: &Window) -> bool {
    let me = window.window_handle().window_id();
    let Some(windows) = cx.try_global::<Windows>() else { return true };
    if !windows.entries.iter().any(|e| e.handle.window_id() == me) {
        return windows.entries.is_empty();
    }
    // The registry, not `all`: the window being updated is not among the windows `cx` lists.
    let active = cx.active_window().map(|a| a.window_id());
    if active == Some(me) {
        return true;
    }
    if active.is_some_and(|a| windows.entries.iter().any(|e| e.handle.window_id() == a)) {
        return false;
    }
    windows.entries.iter().max_by_key(|e| e.used).is_some_and(|e| e.handle.window_id() == me)
}

/// The profiles the windows run under, one `Home` for each.
pub fn homes(cx: &App) -> Vec<Home> {
    let mut homes: Vec<Home> = Vec::new();
    for e in all(cx) {
        if !homes.iter().any(|h| h.profile_home() == e.home.profile_home()) {
            homes.push(e.home);
        }
    }
    homes
}

/// The window of `home`'s profile, other than the one whose shell is `except`, whose tile shows the agent the list
/// row `row` names, and that tile's session.
pub fn showing(cx: &App, home: &Home, row: &str, except: EntityId) -> Option<(Entry, SessionKey)> {
    all(cx).into_iter().filter(|e| e.home.profile_home() == home.profile_home()).find_map(|e| {
        let shell = e.shell().filter(|s| s.entity_id() != except)?;
        let key = shell.read(cx).session_of_row(row, cx)?;
        Some((e, key))
    })
}

fn sync_pictures(cx: &mut App) {
    crate::views::transcript::set_picture_homes(homes(cx));
}
