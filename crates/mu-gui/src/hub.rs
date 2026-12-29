//! Each profile owns one local watch and one subscription per session source, independent of the number of windows.
//! Sources and Recent publish independently. Releasing the hub closes its subscriptions.

mod local;
mod stops;

pub(crate) use local::Local;

use crate::guard;
use crate::launch::{self, AgentRow};
use crate::lifecycle;
use crate::notify::{Event, Notifier, Seen};
use crate::places::{DraftHost, RecentProjects};
use crate::session::SessionView;
use crate::shell::{Quotas, SessionKey, Shell};
use crate::ux;
use crate::watch::{self, Roster, Watch, WatchEvent};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription, Task, WeakEntity};
use mu_base::config::MuNotify;
use mu_base::lifecycle::SessionRow;
use mu_common::paths::Home;
use mu_front::host::sessions::{LiveRow, Remote, follow_sources};
use mu_front::limits::{LIST_POLL, RECENT_EVERY};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;
use tokio::sync::mpsc;

pub(crate) type Restored = (Local, Result<Vec<AgentRow>, String>);

struct SubscriptionTask {
    refresh: mpsc::Sender<()>,
    _task: Task<()>,
    confirming: bool,
}

impl SubscriptionTask {
    fn refresh(&self) {
        // A pending refresh already covers the request; closing the task drops the receiver.
        ux::gone::reply(self.refresh.try_send(()));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub asked: Instant,
    /// A frame from one host is not evidence about the other hosts in the cached listing.
    pub hosts: Option<HashSet<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HubEvent {
    /// Part of a poll came back: the roster may have changed. `local` and `remote` say when this machine's listing
    /// and the sources' rows were asked for, when this publication brings them.
    Polled {
        local: Option<Instant>,
        remote: Option<Checked>,
    },
    /// A followed agent's status changed: the list reads it again.
    Changed,
    RecentProjectsChanged,
    /// `config.toml` or `models.toml` changed on disk (or `/reload` ran).
    ConfigReloaded,
    /// `RECENT_EVERY` passed.
    Tick,
}

/// A whole poll at once: this machine's agents (or why they could not be listed), the session sources' rows, and the
/// stored sessions when the poll listed them.
#[cfg(test)]
pub type Polled = (Result<Vec<AgentRow>, String>, Remote, Option<Vec<SessionRow>>);

/// What the last listing of the stored sessions held.
struct Scanned {
    archived: bool,
    /// The folders as they were just before it.
    stamp: lifecycle::Stamp,
}

pub struct Hub {
    pub(crate) home: Home,
    pub(crate) software: crate::updates::Software,
    roster: Roster,
    pub(crate) recent_projects: RecentProjects,
    pub(crate) last_used_host: DraftHost,
    /// `[sessions] sources` in configuration order.
    sources: Vec<Vec<String>>,
    /// Last-known agent rows, including unlisted rows, owned by the command that supplied them.
    remote_history: BTreeMap<Vec<String>, Vec<LiveRow>>,
    stops: stops::Stops,
    local: Option<SubscriptionTask>,
    remote: Option<SubscriptionTask>,
    adopted: bool,
    scanning: bool,
    /// A listing waits for this machine's agents to have been listed, with or without the archived ones.
    listing_wanted: Option<bool>,
    scanned: Option<Scanned>,
    /// Something changed since the last listing.
    stale: bool,
    checking_stamp: bool,
    /// Sessions a tile reads, while the tile lasts: a listing holds their rows even when it leaves the archived out.
    held: Vec<(WeakEntity<SessionView>, String)>,
    ticker: Option<Task<()>>,
    quotas: Option<Entity<Quotas>>,
    #[cfg(test)]
    poll_asked: Option<Instant>,
    config_watch: Option<Task<()>>,
    reloaded: Option<Result<std::rc::Rc<mu_base::config::Configs>, Vec<String>>>,
    watch: Entity<Watch>,
    _watch: Subscription,
    /// Posts the notifications of the followed agents; the windows' sessions post their own.
    pub(crate) notifier: Notifier,
    /// A followed agent has no tile and so no session key: one is made for it, the first time it notifies.
    watch_keys: BTreeMap<String, SessionKey>,
    next_key: u64,
    /// The windows on this profile.
    members: Vec<WeakEntity<Shell>>,
    #[cfg(test)]
    pub(crate) polls: usize,
}

impl EventEmitter<HubEvent> for Hub {}

/// The hubs of the open profiles, by the profile's folder.
#[derive(Default)]
struct Hubs(BTreeMap<PathBuf, WeakEntity<Hub>>);

impl Global for Hubs {}

#[derive(Default)]
pub(crate) struct ProjectWrites(Option<Task<()>>);
impl Global for ProjectWrites {}

impl ProjectWrites {
    pub fn finish(cx: &mut App) -> Task<()> {
        cx.default_global::<Self>().0.take().unwrap_or_else(|| Task::ready(()))
    }
}

impl Hub {
    /// The hub of `home`'s profile, made when no other window of the profile holds one; `shell` is a member of it.
    pub fn join(cx: &mut App, home: &Home, notify: MuNotify, shell: WeakEntity<Shell>) -> Entity<Hub> {
        let key = home.profile_home();
        let live = cx.default_global::<Hubs>().0.get(&key).and_then(WeakEntity::upgrade);
        let hub = match live {
            Some(hub) => hub,
            None => {
                crate::history::Store::open(cx, home);
                let made = cx.new(|cx| Hub::new(home.clone(), notify, cx));
                cx.default_global::<Hubs>().0.insert(key, made.downgrade());
                made
            }
        };
        hub.update(cx, |h, _| {
            h.members.retain(|m| m.upgrade().is_some());
            h.members.push(shell);
        });
        hub
    }

    pub(crate) fn quotas(&mut self, cx: &mut Context<Self>) -> Entity<Quotas> {
        self.quotas.get_or_insert_with(|| cx.new(|cx| Quotas::new(self.home.clone(), cx))).clone()
    }

    /// A window switched profiles but is still alive, so its weak reference would not expire.
    pub(crate) fn leave(&mut self, shell: gpui::EntityId) {
        self.members.retain(|m| m.upgrade().is_some_and(|m| m.entity_id() != shell));
    }

    /// The hub of `home`'s profile, while one is alive.
    pub fn of(cx: &App, home: &Home) -> Option<Entity<Hub>> {
        cx.try_global::<Hubs>()?.0.get(&home.profile_home()).and_then(WeakEntity::upgrade)
    }

    fn new(home: Home, notify: MuNotify, cx: &mut Context<Self>) -> Self {
        let watch = cx.new(|_| Watch::new(notify));
        let _watch = cx.subscribe(&watch, |this, _, ev: &WatchEvent, cx| this.on_watch(ev, cx));
        let released = home.clone();
        cx.on_release(move |_, cx| crate::history::Store::close(cx, &released)).detach();
        Self {
            stops: Default::default(),
            software: crate::updates::Software::for_profile(&home, cx),
            home,
            roster: Roster::default(),
            recent_projects: RecentProjects::default(),
            last_used_host: DraftHost::default(),
            sources: Vec::new(),
            remote_history: BTreeMap::new(),
            local: None,
            remote: None,
            adopted: false,
            scanning: false,
            listing_wanted: None,
            scanned: None,
            stale: false,
            checking_stamp: false,
            held: Default::default(),
            #[cfg(test)]
            poll_asked: None,
            ticker: None,
            quotas: None,
            config_watch: None,
            reloaded: None,
            watch,
            _watch,
            notifier: Self::notifier(notify),
            watch_keys: BTreeMap::new(),
            next_key: 0,
            members: Vec::new(),
            #[cfg(test)]
            polls: 0,
        }
    }

    #[cfg(not(test))]
    fn notifier(notify: MuNotify) -> Notifier {
        let (clicks, _) = tokio::sync::mpsc::unbounded_channel();
        Notifier::new(notify, Box::new(crate::notify::Os), clicks)
    }

    /// A click on a followed agent's notification has no tile to focus, so its clicks go nowhere.
    #[cfg(test)]
    fn notifier(_: MuNotify) -> Notifier {
        Notifier::quiet()
    }

    /// From now on the notifications of the followed agents are kept here, not posted (the tests).
    #[cfg(test)]
    pub(crate) fn record_posts(&mut self) -> std::rc::Rc<std::cell::RefCell<Vec<crate::notify::Notification>>> {
        struct Recorder(std::rc::Rc<std::cell::RefCell<Vec<crate::notify::Notification>>>);
        impl crate::notify::Poster for Recorder {
            fn post(&self, n: &crate::notify::Notification, _: Box<dyn FnOnce() + Send>) {
                self.0.borrow_mut().push(n.clone());
            }
        }
        let posted: std::rc::Rc<std::cell::RefCell<Vec<crate::notify::Notification>>> = std::rc::Rc::default();
        let (clicks, _) = tokio::sync::mpsc::unbounded_channel();
        self.notifier = Notifier::new(MuNotify::default(), Box::new(Recorder(posted.clone())), clicks);
        posted
    }

    /// How many windows are on this profile (the tests).
    #[cfg(test)]
    pub(crate) fn windows(&self) -> usize {
        self.members.iter().filter(|m| m.upgrade().is_some()).count()
    }

    pub fn roster(&self) -> &Roster {
        &self.roster
    }

    pub fn watch(&self) -> &Entity<Watch> {
        &self.watch
    }

    pub fn reloaded_config(&self) -> Option<&Result<std::rc::Rc<mu_base::config::Configs>, Vec<String>>> {
        self.reloaded.as_ref()
    }

    /// Reloads `config.toml` and `models.toml` off the UI thread and notifies every window on this profile.
    pub fn reload_config(&mut self, cx: &mut Context<Self>) {
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let res =
                guard::spawn(cx.background_executor(), move || mu_base::config::Configs::try_reload_in(&home)).await;
            ux::gone::update(&this, cx, |h, cx| {
                h.reloaded = Some(res.map(std::rc::Rc::new));
                cx.emit(HubEvent::ConfigReloaded);
            });
        })
        .detach();
    }

    fn start_config_watch(&mut self, cx: &mut Context<Self>) {
        if self.config_watch.is_some() {
            return;
        }
        let home = self.home.clone();
        self.config_watch = Some(cx.spawn(async move |this, cx| {
            let start_home = home.clone();
            let started = guard::spawn(cx.background_executor(), move || {
                mu_base::config::watch::ConfigWatcher::start_parts(&start_home)
            })
            .await;
            let (_guard, mut rx) = match started {
                Ok(parts) => parts,
                Err(e) => {
                    ux::gone::update(&this, cx, |h, cx| {
                        h.reloaded = Some(Err(vec![format!("cannot watch config files: {e}")]));
                        cx.emit(HubEvent::ConfigReloaded);
                    });
                    return;
                }
            };
            while rx.recv().await.is_some() {
                let reload_home = home.clone();
                let res = guard::spawn(cx.background_executor(), move || {
                    mu_base::config::Configs::try_reload_in(&reload_home)
                })
                .await;
                if this
                    .update(cx, |h, cx| {
                        h.reloaded = Some(res.map(std::rc::Rc::new));
                        cx.emit(HubEvent::ConfigReloaded);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// Takes in `[sessions] sources` (call before `start`) and the `[notify]` switches.
    pub fn configure(&mut self, sources: Vec<Vec<String>>, notify: MuNotify, cx: &mut Context<Self>) {
        self.set_notify(notify, cx);
        if self.sources != sources {
            self.remote = None;
            self.remote_history.retain(|source, _| sources.contains(source));
            self.sources = sources;
            if self.ticker.is_some() {
                self.start_sources(cx);
            }
        }
    }

    /// The `[notify]` switches changed.
    pub fn set_notify(&mut self, notify: MuNotify, cx: &mut Context<Self>) {
        self.notifier.set_switches(notify);
        self.watch.update(cx, |w, _| w.set_notify(notify));
    }

    pub fn start(&mut self, restored: Option<Restored>, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            // A new window needs the current roster, not another discovery request.
            cx.emit(HubEvent::Polled { local: None, remote: None });
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECENT_EVERY).await;
                if this
                    .update(cx, |h, cx| {
                        h.sync_followers(cx);
                        h.check_software(cx);
                        h.check_stamp(cx);
                        cx.emit(HubEvent::Tick);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.start_config_watch(cx);
        self.load_recent_projects(cx);
        self.load_stops(cx);
        self.start_sources(cx);
        let (stream, initial) = match restored {
            Some((stream, rows)) => (stream, Some(rows)),
            None => match Local::start(&self.home) {
                Ok(stream) => (stream, None),
                Err(why) => {
                    self.receive_local(Instant::now(), Err(why), cx);
                    return;
                }
            },
        };
        let Local { refresh, mut updates } = stream;
        let task = cx.spawn(async move |this, cx| {
            if let Some(initial) = initial {
                let update = initial.map(|upsert| local::Change { reset: true, upsert, removed: Vec::new() });
                ux::gone::update(&this, cx, |h, cx| h.receive_local(Instant::now(), update, cx));
            }
            while let Some((asked, update)) = updates.recv().await {
                ux::gone::update(&this, cx, |h, cx| h.receive_local(asked, update, cx));
            }
        });
        self.local = Some(SubscriptionTask { refresh, _task: task, confirming: false });
    }

    fn start_sources(&mut self, cx: &mut Context<Self>) {
        if self.sources.is_empty() {
            self.apply_remote(Remote::default());
            cx.emit(HubEvent::Polled { local: None, remote: None });
            return;
        }
        let (home, sources) = (self.home.clone(), self.sources.clone());
        let (refresh, requests) = mpsc::channel(1);
        let (out, mut updates) = mpsc::channel(8);
        if let Err(e) = crate::io::connect(move || follow_sources(home, sources, requests, out)) {
            self.roster.note = Some(format!("Cannot watch session sources: {e}"));
            cx.emit(HubEvent::Polled { local: None, remote: None });
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            while let Some((asked, remote, hosts)) = updates.recv().await {
                ux::gone::update(&this, cx, |h, cx| {
                    h.apply_remote(remote);
                    h.publish(None, Some(Checked { asked, hosts: Some(hosts) }), cx);
                });
            }
        });
        self.remote = Some(SubscriptionTask { refresh, _task: task, confirming: false });
    }

    pub fn poll(&mut self, cx: &mut Context<Self>) {
        self.load_stops(cx);
        self.check_stamp(cx);
        #[cfg(test)]
        {
            self.polls += 1;
        }
        if let Some(local) = &self.local {
            local.refresh();
        }
        self.refresh_sources();
    }

    pub fn refresh_sources(&self) {
        if let Some(remote) = &self.remote {
            remote.refresh();
        }
    }

    /// A missing client or agent needs a second independent observation, even if nothing else changes.
    pub fn confirm(&mut self, target: &crate::binding::Target, cx: &mut Context<Self>) {
        self.confirm_stream(matches!(target, crate::binding::Target::Local { .. }), cx);
    }

    fn confirm_stream(&mut self, local: bool, cx: &mut Context<Self>) {
        let Some(stream) = (if local { &mut self.local } else { &mut self.remote }) else { return };
        if std::mem::replace(&mut stream.confirming, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LIST_POLL).await;
            ux::gone::update(&this, cx, |h, _| {
                if let Some(stream) = if local { &mut h.local } else { &mut h.remote } {
                    stream.confirming = false;
                    stream.refresh();
                }
            });
        })
        .detach();
    }

    fn scan_if_visible(&mut self, cx: &mut Context<Self>) {
        let windows: Vec<Entity<Shell>> = self.members.iter().filter_map(WeakEntity::upgrade).collect();
        if windows.iter().any(|s| s.read(cx).shows_list()) {
            let archived = windows.iter().any(|s| s.read(cx).shows_archived());
            self.list_sessions(archived, cx);
        }
    }

    /// The tile `view` reads the session `id`: its row is listed, whether or not a list is on screen.
    pub fn hold_row(&mut self, view: WeakEntity<SessionView>, id: String, cx: &mut Context<Self>) {
        let listed = self.roster.stored.iter().any(|r| r.id.0 == id);
        let held = self.held.iter().any(|(_, held)| *held == id);
        self.held.retain(|(v, _)| *v != view);
        self.held.push((view, id));
        if !held && !listed {
            self.stale = true;
            self.list_sessions(false, cx);
        }
    }

    /// Lists the stored sessions, off the UI thread, unless the last listing still holds: the archived ones too when
    /// `archived`.
    pub fn list_sessions(&mut self, archived: bool, cx: &mut Context<Self>) {
        if !self.roster.local_listed && self.roster.note.is_none() {
            self.listing_wanted = Some(archived || self.listing_wanted == Some(true));
            return;
        }
        let held = self.scanned.as_ref().is_some_and(|s| s.archived || !archived);
        if self.scanning || (held && !self.stale) {
            return;
        }
        self.scanning = true;
        self.stale = false;
        let archived = archived || self.scanned.as_ref().is_some_and(|s| s.archived);
        let home = self.home.clone();
        self.held.retain(|(view, _)| view.upgrade().is_some());
        let extra: Vec<String> =
            self.roster.local.iter().map(|r| r.id.clone()).chain(self.held.iter().map(|(_, id)| id.clone())).collect();
        let scan = guard::spawn(cx.background_executor(), move || {
            let stamp = lifecycle::stamp(&home);
            let rows = lifecycle::list(&home, archived).map(|mut rows| {
                // An archived session that an agent runs or a tile reads is in neither list when archived ones are
                // left out.
                let missing: Vec<String> =
                    extra.iter().filter(|id| !rows.iter().any(|r| &r.id.0 == *id)).cloned().collect();
                rows.extend(lifecycle::rows_of(&home, &missing));
                rows
            });
            (stamp, rows)
        });
        cx.spawn(async move |this, cx| {
            let (stamp, rows) = scan.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.scanning = false;
                h.scanned = Some(Scanned { archived, stamp });
                match rows {
                    Ok(rows) => h.roster.stored = rows,
                    Err(why) => h.roster.note = Some(format!("Cannot list the sessions: {why}")),
                }
                h.publish(None, None, cx);
                // A tile's row was asked for while this listing ran.
                if h.stale {
                    h.list_sessions(false, cx);
                }
                h.scan_if_visible(cx);
            });
        })
        .detach();
    }

    /// Lists again if a session, a holder or a record came or went since the last listing: cheap when not.
    pub fn check_stamp(&mut self, cx: &mut Context<Self>) {
        // With nothing listed yet, the window that shows the list asks for it.
        let Some(scanned) = &self.scanned else { return };
        if self.checking_stamp {
            return;
        }
        self.checking_stamp = true;
        let (home, before) = (self.home.clone(), scanned.stamp.clone());
        let look = guard::spawn(cx.background_executor(), move || lifecycle::stamp(&home) != before);
        cx.spawn(async move |this, cx| {
            let changed = look.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.checking_stamp = false;
                h.stale |= changed;
                h.scan_if_visible(cx);
            });
        })
        .detach();
    }

    /// Reads the rows of the sessions `ids` again.
    pub fn refresh_rows(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let home = self.home.clone();
        let read = guard::spawn(cx.background_executor(), move || lifecycle::rows_of(&home, &ids));
        cx.spawn(async move |this, cx| {
            let rows = read.await;
            ux::gone::update(&this, cx, |h, cx| h.apply_rows(rows, cx));
        })
        .detach();
    }

    /// Takes in what a host, an agent or the store says of sessions: this machine's, or `remote`'s.
    pub fn apply_row(&mut self, remote: Option<String>, row: SessionRow, cx: &mut Context<Self>) {
        match remote {
            Some(host) => {
                let key = (host, row.id.0.clone());
                if self.roster.remote_stored.get(&key) != Some(&row) {
                    self.roster.remote_stored.insert(key, row);
                    self.publish(None, None, cx);
                }
            }
            None => self.apply_rows(vec![row], cx),
        }
    }

    fn apply_rows(&mut self, rows: Vec<SessionRow>, cx: &mut Context<Self>) {
        let mut changed = false;
        for row in rows {
            match self.roster.stored.iter_mut().find(|r| r.id == row.id) {
                Some(held) if *held == row => {}
                Some(held) => {
                    *held = row;
                    changed = true;
                }
                None => {
                    self.roster.stored.push(row);
                    changed = true;
                }
            }
        }
        if changed {
            self.publish(None, None, cx);
        }
    }

    /// Keeps the spend of the sessions `costs` names, for when their agents exit.
    pub fn keep_costs(&mut self, costs: Vec<(String, f64)>) {
        self.roster.costs.extend(costs);
    }

    /// The spend of the followed agents, kept for when they exit.
    fn remember_costs(&mut self, cx: &App) {
        let watch = self.watch.read(cx);
        for agent in &self.roster.local {
            if let Some(status) = watch.status(&agent.id).filter(|s| s.cost > 0.0) {
                self.roster.costs.insert(agent.id.clone(), status.cost);
            }
        }
    }

    /// Takes a whole poll's result at once.
    #[cfg(test)]
    pub fn polled(&mut self, (local, remote, stored): Polled, cx: &mut Context<Self>) {
        if let Some(stored) = stored {
            self.roster.stored = stored;
        }
        self.apply_remote(remote);
        let asked = self.poll_asked.unwrap_or_else(Instant::now);
        self.roster.local_listed = local.is_ok();
        match local {
            Ok(rows) => {
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
        self.publish(Some(asked), Some(Checked { asked, hosts: None }), cx);
    }

    fn receive_local(&mut self, asked: Instant, update: Result<local::Change, String>, cx: &mut Context<Self>) {
        self.roster.local_listed = update.is_ok();
        match update {
            Ok(change) => {
                let removed = !change.removed.is_empty()
                    || (change.reset
                        && self.roster.local.iter().any(|old| !change.upsert.iter().any(|a| a.id == old.id)));
                // An agent that came, or whose turn or request changed, may have changed its session's state.
                let moved: Vec<String> = change
                    .upsert
                    .iter()
                    .filter(|new| {
                        let old = self.roster.local.iter().find(|old| old.id == new.id);
                        old.is_none_or(|old| (old.running, old.waiting) != (new.running, new.waiting))
                    })
                    .map(|a| a.id.clone())
                    .collect();
                change.apply(&mut self.roster.local);
                self.roster.note = None;
                if self.scanned.is_some() {
                    self.refresh_rows(moved, cx);
                }
                if removed {
                    self.stale = true;
                    self.scan_if_visible(cx);
                }
                if !self.adopted {
                    self.adopted = true;
                    let rows = self.roster.local.clone();
                    let path = launch::Started::path(&self.home);
                    guard::spawn(cx.background_executor(), move || {
                        ux::best_effort(launch::adopt_orphans(&rows, &path))
                    })
                    .detach();
                }
            }
            Err(why) => self.roster.note = Some(why),
        }
        if let Some(archived) = self.listing_wanted.take() {
            self.list_sessions(archived, cx);
        }
        if self.sources.is_empty() {
            self.check_software(cx);
        }
        self.publish(Some(asked), None, cx);
    }

    fn apply_remote(&mut self, remote: Remote) {
        self.update_remote_rows(&remote);
        self.roster.remote = remote.rows;
        self.roster.client_evidence = remote.client_evidence;
        self.roster.complete_hosts = remote.complete_hosts;
        self.roster.actions = remote.actions;
        self.roster.targets = remote.targets;
        self.roster.trusted_hosts = remote.host_commands.keys().cloned().collect();
        self.roster.host_commands = remote.host_commands;
        self.roster.maintain = remote.maintain;
    }

    fn load_recent_projects(&self, cx: &mut Context<Self>) {
        let home = self.home.clone();
        let read = guard::spawn(cx.background_executor(), move || RecentProjects::load(&home));
        cx.spawn(async move |this, cx| {
            ux::best_effort(read.await.map(|saved| {
                ux::gone::update(&this, cx, |h, cx| {
                    if h.recent_projects.merge(&saved) {
                        cx.emit(HubEvent::RecentProjectsChanged);
                    }
                });
            }));
        })
        .detach();
    }

    pub fn remember_project(&mut self, host: DraftHost, dir: PathBuf, cx: &mut Context<Self>) {
        if self.keep_recent_projects(RecentProjects::picked(host, dir), cx) {
            cx.emit(HubEvent::RecentProjectsChanged);
        }
    }

    fn keep_recent_projects(&mut self, projects: RecentProjects, cx: &mut Context<Self>) -> bool {
        if !self.recent_projects.merge(&projects) {
            return false;
        }
        let home = self.home.clone();
        let recent = self.recent_projects.clone();
        let prior = ProjectWrites::finish(cx);
        let write = guard::spawn(cx.background_executor(), move || ux::best_effort(recent.save(&home)));
        let pending = cx.background_executor().spawn(async move {
            prior.await;
            write.await;
        });
        cx.default_global::<ProjectWrites>().0 = Some(pending);
        true
    }

    /// Acts on what was just applied and tells the windows: the followers cover the listed agents no window shows.
    fn publish(&mut self, local: Option<Instant>, remote: Option<Checked>, cx: &mut Context<Self>) {
        self.keep_recent_projects(RecentProjects::observed(&self.roster), cx);
        if let Some(checked) = &remote {
            self.reconcile_stops(checked, cx);
            self.check_software(cx);
        }
        if local.is_some() {
            self.sync_followers(cx);
            self.remember_costs(cx);
        }
        cx.emit(HubEvent::Polled { local, remote });
    }

    fn sync_followers(&mut self, cx: &mut Context<Self>) {
        let tiled: Vec<String> =
            self.members.iter().filter_map(WeakEntity::upgrade).flat_map(|s| s.read(cx).tiled_agents(cx)).collect();
        let listed: Vec<(String, bool)> = self
            .roster
            .local
            .iter()
            .filter(|r| !tiled.contains(&r.id))
            .map(|r| (r.id.clone(), r.running || r.waiting))
            .collect();
        let mu = launch::Mu::new(&self.home);
        self.watch.update(cx, |w, cx| w.sync(&listed, &mu, Instant::now(), cx));
    }

    fn update_remote_rows(&mut self, remote: &Remote) {
        let mut shown: HashSet<_> = remote.rows.iter().map(watch::remote_key).collect();
        let mut unlisted = Vec::new();
        let mut previous = std::mem::take(&mut self.remote_history);
        for (source, poll) in &remote.sources {
            let mut rows = std::mem::take(previous.entry(source.clone()).or_default());
            let fresh = if let Some(poll) = poll {
                let fresh = &remote.rows[poll.rows.clone()];
                if poll.failed_hosts.is_empty() {
                    rows.clear();
                } else {
                    let keys: HashSet<_> = fresh.iter().map(watch::remote_key).collect();
                    rows.retain(|row| {
                        poll.failed_hosts.contains(row.host_label()) && !keys.contains(&watch::remote_key(row))
                    });
                }
                fresh
            } else {
                &[]
            };
            unlisted.extend(rows.iter().filter(|row| shown.insert(watch::remote_key(row))).cloned());
            rows.extend_from_slice(fresh);
            if !rows.is_empty() {
                self.remote_history.insert(source.clone(), rows);
            }
        }
        self.roster.remote_unlisted = unlisted;
    }

    /// An observer's facts changed: the windows' lists read them again. A notification of a watched agent goes to the
    /// notifier, as a session's would, under the agent's own key.
    fn on_watch(&mut self, ev: &WatchEvent, cx: &mut Context<Self>) {
        match ev {
            WatchEvent::Changed => cx.emit(HubEvent::Changed),
            WatchEvent::Notify { agent, kind } => {
                let key = match self.watch_keys.get(agent) {
                    Some(k) => *k,
                    None => {
                        let k = SessionKey(self.next_key);
                        self.next_key += 1;
                        self.watch_keys.insert(agent.clone(), k);
                        k
                    }
                };
                let title = self
                    .roster
                    .local
                    .iter()
                    .find(|r| &r.id == agent)
                    .and_then(|r| watch::session_title(r.title.as_deref(), ""));
                let event = Event {
                    kind: *kind,
                    title: title.unwrap_or_else(|| watch::NEW_SESSION.into()),
                    host: "here".into(),
                    detail: String::new(),
                };
                // No tile shows a watched agent: the notification is the only sign of it.
                let seen = Seen { focused: false, visible: false, catching_up: false };
                self.notifier.handle(key, &event, seen);
            }
        }
    }
}

#[cfg(test)]
mod tests;
