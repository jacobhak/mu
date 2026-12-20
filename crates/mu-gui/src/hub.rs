//! What the windows of one profile share: the agent list's poll, the followers of the agents no window shows and
//! the notifications they make, and the prompt history. A window joins its profile's hub when it opens (or switches
//! profile) and holds it; the hub is dropped with the profile's last window, which ends the poll and the followers.
//!
//! The hub polls and tells its windows (`HubEvent::Polled`), each of which takes the rows into its own roster. This
//! machine's agents, the session sources and the "Recent" scan are read and published apart, so none waits for another.
//! The followers cover the agents none of the profile's windows shows, so one event is one notification however many
//! windows the profile has.

mod stops;

use crate::guard;
use crate::launch::{self, AgentRow};
use crate::notify::{Event, Notifier, Seen};
use crate::places::DraftHost;
use crate::shell::{SessionKey, Shell};
use crate::ux;
use crate::watch::{self, Roster, Watch, WatchEvent};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Subscription, Task, WeakEntity};
use mu_base::config::MuNotify;
use mu_common::paths::Home;
use mu_front::host::sessions::{LiveRow, Remote, remote_rows};
use mu_session::session::list::list_recent_rows_in;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The agent list's poll interval.
const POLL: Duration = Duration::from_secs(2);

/// How often the session files are scanned for "Recent".
const RECENT_EVERY: Duration = Duration::from_secs(30);

/// What a hub tells its windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubEvent {
    /// Part of a poll came back: the roster may have changed. `local` and `remote` say when this machine's listing
    /// and the sources' rows were asked for, when this publication brings them.
    Polled { local: Option<Instant>, remote: Option<Instant> },
    /// A followed agent's status changed: the list reads it again.
    Changed,
    /// `config.toml` or `models.toml` changed on disk (or `/reload` ran).
    ConfigReloaded,
}

/// A whole poll at once: this machine's agents (or why they could not be listed), the session sources' rows, and the
/// newest session files when the poll scanned for them.
#[cfg(test)]
pub type Polled = (Result<Vec<AgentRow>, String>, Remote, Option<Vec<mu_session::session::list::SessionInfo>>);

pub struct Hub {
    pub(crate) home: Home,
    pub(crate) software: crate::updates::Software,
    roster: Roster,
    pub(crate) last_used_host: DraftHost,
    /// `[sessions] sources`, which each poll reads.
    sources: Vec<Vec<String>>,
    /// Last-known agent rows, including unlisted rows, owned by the command that supplied them.
    remote_history: BTreeMap<Vec<String>, Vec<LiveRow>>,
    stops: stops::Stops,
    /// Whether this machine's agents are being listed.
    polling: bool,
    adopted: bool,
    /// Whether the session sources are being read.
    fetching: bool,
    /// Whether the session files are being scanned.
    scanning: bool,
    /// When this machine's agents were last asked for.
    poll_asked: Option<Instant>,
    /// A listing made to restore a window, which the first poll takes instead of listing again.
    seed: Option<Vec<AgentRow>>,
    /// When the session files were last scanned for the list's "Recent" (a scan reads every project's directory, so
    /// it runs less often than the poll).
    recent_at: Option<Instant>,
    ticker: Option<Task<()>>,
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
            home,
            roster: Roster::default(),
            last_used_host: DraftHost::default(),
            software: Default::default(),
            sources: Vec::new(),
            remote_history: BTreeMap::new(),
            polling: false,
            adopted: false,
            fetching: false,
            scanning: false,
            poll_asked: None,
            seed: None,
            recent_at: None,
            ticker: None,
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

    pub fn poll_asked(&self) -> Instant {
        self.poll_asked.unwrap_or_else(Instant::now)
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
        self.remote_history.retain(|source, _| sources.contains(source));
        self.sources = sources;
        self.set_notify(notify, cx);
    }

    /// The `[notify]` switches changed.
    pub fn set_notify(&mut self, notify: MuNotify, cx: &mut Context<Self>) {
        self.notifier.set_switches(notify);
        self.watch.update(cx, |w, _| w.set_notify(notify));
    }

    /// Starts the polls, every `POLL` and one now: `mu agent list` and the session sources. The first window of
    /// the profile starts them; the others find them running.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL).await;
                    if this.update(cx, |h, cx| h.poll(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        self.start_config_watch(cx);
        self.poll(cx);
    }

    /// A listing of this machine's agents made just now: the first poll publishes it instead of listing again. A hub
    /// that has already polled has newer rows and ignores it.
    pub fn seed(&mut self, rows: Vec<AgentRow>) {
        if self.poll_asked.is_none() {
            self.seed = Some(rows);
        }
    }

    /// Starts whatever part of a poll is not already running.
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        self.load_stops(cx);
        self.poll_local(cx);
        self.poll_sources(cx);
        self.scan_recent(cx);
    }

    fn poll_local(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        self.poll_asked = Some(Instant::now());
        #[cfg(test)]
        {
            self.polls += 1;
        }
        let listing = match self.seed.take() {
            Some(rows) => Task::ready(Ok(rows)),
            None => {
                let mu = launch::Mu::new(&self.home);
                guard::spawn(cx.background_executor(), move || launch::list_agents(&mu))
            }
        };
        cx.spawn(async move |this, cx| {
            let local = listing.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.polling = false;
                h.apply_local(local);
                if h.roster.local_listed && !h.adopted {
                    h.adopted = true;
                    let rows = h.roster.local.clone();
                    let path = launch::Started::path(&h.home);
                    guard::spawn(cx.background_executor(), move || {
                        ux::best_effort(launch::adopt_orphans(&rows, &path));
                    })
                    .detach();
                }
                let asked = h.poll_asked();
                // With no sources there is nothing else to wait for: the remote rows are known to be none.
                let remote = h.sources.is_empty().then(|| {
                    h.apply_remote(Remote::default());
                    asked
                });
                h.publish(Some(asked), remote, cx);
            });
        })
        .detach();
    }

    fn poll_sources(&mut self, cx: &mut Context<Self>) {
        if self.fetching || self.sources.is_empty() {
            return;
        }
        self.fetching = true;
        let asked = Instant::now();
        let home = self.home.clone();
        let sources = self.sources.clone();
        let configured = sources.clone();
        let rows = guard::spawn(cx.background_executor(), move || fetch_sources(&home, &sources));
        cx.spawn(async move |this, cx| {
            let remote = rows.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.fetching = false;
                if h.sources == configured {
                    h.apply_remote(remote);
                    h.publish(None, Some(asked), cx);
                } else {
                    h.poll_sources(cx);
                }
            });
        })
        .detach();
    }

    /// Scans the newest session files of every project, when the last scan is old enough.
    fn scan_recent(&mut self, cx: &mut Context<Self>) {
        if self.scanning || self.recent_at.is_some_and(|t| t.elapsed() < RECENT_EVERY) {
            return;
        }
        self.scanning = true;
        self.recent_at = Some(Instant::now());
        let home = self.home.clone();
        let scan = guard::spawn(cx.background_executor(), move || {
            let cwd = std::env::current_dir().unwrap_or_else(|_| mu_common::paths::home());
            list_recent_rows_in(&home, &cwd, watch::RECENT_SCAN)
        });
        cx.spawn(async move |this, cx| {
            let recent = scan.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.scanning = false;
                h.roster.recent = recent;
                h.publish(None, None, cx);
            });
        })
        .detach();
    }

    /// Takes a whole poll's result at once.
    #[cfg(test)]
    pub fn polled(&mut self, (local, remote, recent): Polled, cx: &mut Context<Self>) {
        self.polling = false;
        if let Some(recent) = recent {
            self.roster.recent = recent;
        }
        self.apply_local(local);
        self.apply_remote(remote);
        let asked = self.poll_asked();
        self.publish(Some(asked), Some(asked), cx);
    }

    /// This machine's rows are replaced (a failed `mu agent list` keeps the last ones).
    fn apply_local(&mut self, local: Result<Vec<AgentRow>, String>) {
        self.roster.local_listed = local.is_ok();
        match local {
            Ok(rows) => {
                // If a previously live local agent disappeared, refresh Recent on the next poll so it shows up
                // promptly as resumable instead of waiting up to RECENT_EVERY (30 s).
                if self.roster.local.iter().any(|old| !rows.iter().any(|cur| cur.id == old.id)) {
                    self.recent_at = None;
                }
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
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

    /// Acts on what was just applied and tells the windows: the followers cover the listed agents no window shows.
    fn publish(&mut self, local: Option<Instant>, remote: Option<Instant>, cx: &mut Context<Self>) {
        if let Some(asked) = remote {
            self.reconcile_stops(asked, cx);
            self.check_software(cx);
        }
        if local.is_some() {
            self.sync_followers(cx);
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

/// The sources' rows, on a background thread.
fn fetch_sources(home: &Home, sources: &[Vec<String>]) -> Remote {
    mu_base::runtime::current_thread_runtime()
        .map_or_else(|_| Remote::default(), |rt| rt.block_on(remote_rows(home, sources)))
}

#[cfg(test)]
mod tests;
