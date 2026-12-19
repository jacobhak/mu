//! What the windows of one profile share: the agent list's poll, the followers of the agents no window shows and
//! the notifications they make, and the prompt history. A window joins its profile's hub when it opens (or switches
//! profile) and holds it; the hub is dropped with the profile's last window, which ends the poll and the followers.
//!
//! The hub polls and tells its windows (`HubEvent::Polled`), each of which takes the rows into its own roster. An
//! agent a window shows is that window's: the followers cover the agents none of the profile's windows shows, so one
//! event is one notification however many windows the profile has.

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
use mu_session::session::list::{SessionInfo, list_recent_in};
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
    /// A poll came back: the roster may have changed.
    Polled,
    /// A followed agent's status changed: the list reads it again.
    Changed,
    /// `config.toml` or `models.toml` changed on disk (or `/reload` ran).
    ConfigReloaded,
}

/// What one poll read: this machine's agents (or why they could not be listed), the session sources' rows, and the
/// newest session files when the poll scanned for them.
pub type Polled = (Result<Vec<AgentRow>, String>, Remote, Option<Vec<SessionInfo>>);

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
    polling: bool,
    poll_asked: Option<Instant>,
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
            poll_asked: None,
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

    /// Starts a poll, unless one runs. Its result comes back to `polled`.
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.load_stops(cx);
        self.polling = true;
        self.poll_asked = Some(Instant::now());
        #[cfg(test)]
        {
            self.polls += 1;
        }
        let mu = launch::Mu::new(&self.home);
        let sources = self.sources.clone();
        let scan = self.recent_at.is_none_or(|t| t.elapsed() >= RECENT_EVERY);
        if scan {
            self.recent_at = Some(Instant::now());
        }
        cx.spawn(async move |this, cx| {
            let configured = sources.clone();
            let polled = guard::spawn(cx.background_executor(), move || fetch(&mu, &sources, scan)).await;
            ux::gone::update(&this, cx, |h, cx| {
                if h.sources == configured {
                    h.polled(polled, cx);
                } else {
                    h.polling = false;
                    if scan {
                        h.recent_at = None;
                    }
                    h.poll(cx);
                }
            });
        })
        .detach();
    }

    /// A poll's result: the rows are replaced (a failed `mu agent list` keeps the last ones), the followers cover the
    /// listed agents no window shows, and the windows are told.
    pub fn polled(&mut self, (local, remote, recent): Polled, cx: &mut Context<Self>) {
        self.polling = false;
        self.roster.local_listed = local.is_ok();
        let had_recent = recent.is_some();
        if let Some(recent) = recent {
            self.roster.recent = recent;
        }
        match local {
            Ok(rows) => {
                // If a previously live local agent disappeared, refresh Recent on the next poll so it shows up
                // promptly as resumable instead of waiting up to RECENT_EVERY (30 s).
                let disappeared = self.roster.local.iter().any(|old| !rows.iter().any(|cur| cur.id == old.id));
                if disappeared && !had_recent {
                    self.recent_at = None;
                }
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
        self.update_remote_rows(&remote);
        self.roster.remote = remote.rows;
        self.roster.client_evidence = remote.client_evidence;
        self.roster.complete_hosts = remote.complete_hosts;
        self.roster.actions = remote.actions;
        self.roster.targets = remote.targets;
        self.roster.trusted_hosts = remote.host_commands.keys().cloned().collect();
        self.roster.host_commands = remote.host_commands;
        self.roster.maintain = remote.maintain;
        self.reconcile_stops(cx);
        self.check_software(cx);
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
        cx.emit(HubEvent::Polled);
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

/// One poll, on a background thread: `mu agent list`, the sources' rows when there are sources, and (when `scan`)
/// the newest session files of every project.
fn fetch(mu: &launch::Mu, sources: &[Vec<String>], scan: bool) -> Polled {
    let local = launch::list_agents(mu);
    let remote = match sources.is_empty() {
        true => Remote::default(),
        false => mu_base::runtime::current_thread_runtime()
            .map_or_else(|_| Remote::default(), |rt| rt.block_on(remote_rows(mu.home(), sources))),
    };
    let recent = scan.then(|| {
        let cwd = std::env::current_dir().unwrap_or_else(|_| mu_common::paths::home());
        list_recent_in(mu.home(), &cwd, None, watch::RECENT_SCAN)
    });
    (local, remote, recent)
}
