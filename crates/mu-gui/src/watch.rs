//! Observers (Phase 6): one connection per agent the list shows and no tile holds, so the list shows what each
//! agent is doing and what it waits for, live. A watcher is an observer (`Role::Observe`): it never controls the
//! agent, and the requests it is shown are not answered from here. Its events go through an `AgentView`, the same
//! reducer the tiles use, so its running state, cost and `[notify]` effects are the tiles' own.
use crate::bridge::{Session, SessionOut};
use crate::launch::{self, AgentRow};
use crate::views::agents::{Row, state_of};
use gpui::{Context, EventEmitter, Task};
use mu_base::config::{MuNotify, NotifyKind};
use mu_base::events::AgentEvent;
use mu_base::wire::Role;
use mu_front::agent_view::{AgentView, Effect};
use mu_front::host::sessions::{Actions, LiveRow};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Instant;

/// What the watchers tell the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// A watched agent's facts changed: the list reads them again.
    Changed,
    /// A watched agent asks for the user, as `[notify]` says to tell: the OS notification is the app's to post.
    Notify { agent: String, kind: NotifyKind },
}

/// What a watched agent is doing, as its observer has seen it so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Facts {
    /// A turn runs.
    pub running: bool,
    /// The session's spend in dollars.
    pub cost: f64,
    /// When a request began to wait on the user (a question, an approval, a review or a web setup), until it is
    /// answered or its turn ends.
    pub waiting_since: Option<Instant>,
    /// The agent's connection ended; the list keeps its last facts until the agent leaves the list.
    pub ended: bool,
}

struct Watched {
    /// The observer's connection. Dropping it leaves the agent, which then runs on as before.
    _session: Session,
    facts: Facts,
    _task: Task<()>,
}

/// The observers of the listed agents, by agent id.
pub struct Watch {
    watched: BTreeMap<String, Watched>,
    notify: MuNotify,
}

impl EventEmitter<WatchEvent> for Watch {}

impl Watch {
    /// No observers yet; `notify` is the `[notify]` policy the watchers' effects follow.
    pub fn new(notify: MuNotify) -> Self {
        Self { watched: BTreeMap::new(), notify }
    }

    /// The facts of the watched agent `id`, if one is watched.
    pub fn facts(&self, id: &str) -> Option<Facts> {
        self.watched.get(id).map(|w| w.facts)
    }

    /// Brings the observers in line with `want`, the agents that need one (see `plan`).
    pub fn sync(&mut self, want: &[String], mu: &Path, cx: &mut Context<Self>) {
        let watched: Vec<String> = self.watched.keys().cloned().collect();
        let (drop, start) = plan(&watched, want);
        for id in drop {
            self.watched.remove(&id);
        }
        for id in start {
            self.start(&id, mu, cx);
        }
    }

    fn start(&mut self, id: &str, mu: &Path, cx: &mut Context<Self>) {
        let Ok(mut session) = Session::start_as(launch::link_to(mu, id), Role::Observe) else { return };
        let mut output = session.take_output();
        let notify = self.notify;
        let agent = id.to_string();
        let task = cx.spawn(async move |this, cx| {
            let mut view = AgentView::new(false, false).with_notify(notify);
            let mut waiting = None;
            while let Some(out) = output.recv().await {
                let mut notes = Vec::new();
                match out {
                    SessionOut::Event(e) => {
                        if matches!(e, AgentEvent::Answered { .. }) {
                            waiting = None;
                        }
                        for fx in view.on_event(e) {
                            match fx {
                                Effect::Notify(kind) => notes.push(kind),
                                Effect::Ask { .. }
                                | Effect::Approve { .. }
                                | Effect::Review { .. }
                                | Effect::WebSetup { .. } => {
                                    waiting.get_or_insert_with(Instant::now);
                                }
                                Effect::TurnEnded { .. } => waiting = None,
                                _ => {}
                            }
                        }
                    }
                    SessionOut::Ended(_) => {
                        let _ = this.update(cx, |w, cx| w.ended(&agent, cx));
                        return;
                    }
                    _ => {}
                }
                let facts =
                    Facts { running: view.running, cost: view.status.cost, waiting_since: waiting, ended: false };
                let _ = this.update(cx, |w, cx| {
                    w.record(&agent, facts, cx);
                    for kind in notes {
                        cx.emit(WatchEvent::Notify { agent: agent.clone(), kind });
                    }
                });
            }
        });
        self.watched.insert(id.to_string(), Watched { _session: session, facts: Facts::default(), _task: task });
    }

    /// Records the facts a watcher read; the list is told only when they differ.
    fn record(&mut self, id: &str, facts: Facts, cx: &mut Context<Self>) {
        let Some(w) = self.watched.get_mut(id) else { return };
        if w.facts.running != facts.running
            || w.facts.cost != facts.cost
            || w.facts.waiting_since != facts.waiting_since
            || w.facts.ended != facts.ended
        {
            w.facts = facts;
            cx.emit(WatchEvent::Changed);
        }
    }

    /// The agent's connection ended: its facts stop changing, and it is not started again until it leaves the list.
    fn ended(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(w) = self.watched.get_mut(id) else { return };
        w.facts = Facts { running: false, waiting_since: None, ended: true, ..w.facts };
        cx.emit(WatchEvent::Changed);
    }
}

/// Which observers a sync drops (the watched agents no longer wanted) and which it starts (the wanted agents not
/// watched yet). An agent that stays wanted keeps its connection.
pub fn plan(watched: &[String], want: &[String]) -> (Vec<String>, Vec<String>) {
    let drop = watched.iter().filter(|w| !want.contains(w)).cloned().collect();
    let start = want.iter().filter(|w| !watched.contains(w)).cloned().collect();
    (drop, start)
}

/// The agents the last polls listed: `mu agent list` for this machine, and the `[sessions] sources` rows.
#[derive(Default)]
pub struct Roster {
    pub local: Vec<AgentRow>,
    pub remote: Vec<LiveRow>,
    /// The commands of the remote rows, by (host, id): what the list's actions run.
    pub actions: HashMap<(String, String), Actions>,
    /// Why the last poll failed, if it did; the list keeps the rows it had.
    pub note: Option<String>,
}

/// What a tile says of the agent it shows. It is fresher than an observer's facts, so it wins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub running: bool,
    pub waiting: bool,
    pub waiting_since: Option<Instant>,
    pub cost: f64,
}

/// The key a remote row is listed and acted on by: its host and its id.
pub fn remote_key(r: &LiveRow) -> (String, String) {
    let id = r.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    (r.host_label().to_string(), id)
}

/// A remote row's key in the list (`Row::key`): `host/id`.
pub fn row_key(r: &LiveRow) -> String {
    let (host, id) = remote_key(r);
    format!("{host}/{id}")
}

/// The list's rows: this machine's agents from `roster.local`, with the facts of their tile or their observer
/// (`facts` gives an observer's, by id), then the remote rows. `home` shortens a project's path to `~`; `now` is
/// unix seconds, for the ages.
pub fn rows(
    roster: &Roster,
    facts: impl Fn(&str) -> Facts,
    shown: &HashMap<String, Shown>,
    home: &str,
    now: i64,
) -> Vec<Row> {
    let local = roster.local.iter().map(|a| {
        let tile = shown.get(&a.id).copied();
        let facts = facts(&a.id);
        let running = a.running || facts.running || tile.is_some_and(|t| t.running);
        let waiting = a.waiting || a.locked || facts.waiting_since.is_some() || tile.is_some_and(|t| t.waiting);
        Row {
            key: a.id.clone(),
            title: a.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Untitled".into()),
            host: "here".into(),
            attached: a.client.as_ref().map_or_else(|| "—".into(), |c| c.host.clone()),
            ran: age(now - a.started),
            cost: money(tile.map_or(facts.cost, |t| t.cost)),
            state: state_of(waiting, running, None),
            project: project(&a.cwd, home),
            started: a.started,
            waiting_since: tile.and_then(|t| t.waiting_since).or(facts.waiting_since),
        }
    });
    let remote = roster.remote.iter().map(|r| {
        let host = r.host_label().to_string();
        let started = r.live.started.parse::<jiff::Timestamp>().map_or(0, |t| t.as_second());
        let cwd = r.live.cwd.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Row {
            key: row_key(r),
            title: r.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Untitled".into()),
            attached: r.live.client.as_ref().map_or_else(|| "—".into(), |c| c.host.clone()),
            ran: if started > 0 { age(now - started) } else { String::new() },
            cost: String::new(),
            state: state_of(r.live.waiting || r.live.locked, false, None),
            project: project(&cwd, home),
            host,
            started,
            waiting_since: None,
        }
    });
    local.chain(remote).collect()
}

/// `4m`, `2h`, `1d`: how long ago, in the list's terms.
pub fn age(secs: i64) -> String {
    match secs.max(0) {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

/// `$0.41`, or nothing when nothing has been spent (or it is not known).
fn money(cost: f64) -> String {
    if cost > 0.0 { format!("${cost:.2}") } else { String::new() }
}

/// A working directory as the list groups it: `~` for the home directory, `~/code/x` under it.
pub fn project(cwd: &str, home: &str) -> String {
    if cwd.is_empty() {
        return "Unknown directory".into();
    }
    if !home.is_empty() {
        if cwd == home {
            return "~".into();
        }
        if let Some(rest) = cwd.strip_prefix(&format!("{home}/")) {
            return format!("~/{rest}");
        }
    }
    cwd.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::AgentState;
    use mu_base::live::{ClientInfo, LiveSession};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn a_sync_drops_the_unwanted_and_starts_only_the_new() {
        let (drop, start) = plan(&s(&["a", "b"]), &s(&["b", "c"]));
        assert_eq!((drop, start), (s(&["a"]), s(&["c"])));
        assert_eq!(plan(&s(&["a"]), &s(&["a"])), (vec![], vec![]), "a kept observer is not started again");
        assert_eq!(plan(&[], &s(&["x", "y"])), (vec![], s(&["x", "y"])));
    }

    #[test]
    fn ages_read_as_the_list_prints_them() {
        assert_eq!(age(-3), "0s");
        assert_eq!(age(59), "59s");
        assert_eq!(age(4 * 60 + 9), "4m");
        assert_eq!(age(2 * 3600 + 30), "2h");
        assert_eq!(age(26 * 3600), "1d");
    }

    #[test]
    fn a_project_is_its_directory_with_the_home_shortened() {
        assert_eq!(project("/home/me", "/home/me"), "~");
        assert_eq!(project("/home/me/code/mu", "/home/me"), "~/code/mu");
        assert_eq!(project("/srv/x", "/home/me"), "/srv/x");
        assert_eq!(project("", "/home/me"), "Unknown directory");
        assert_eq!(project("/home/mex", "/home/me"), "/home/mex", "a prefix of a name is not the home directory");
    }

    fn local(id: &str, title: Option<&str>, waiting: bool, running: bool) -> AgentRow {
        AgentRow {
            id: id.into(),
            cwd: "/home/me/code/mu".into(),
            started: 1_000,
            title: title.map(String::from),
            owner: None,
            client: None,
            clients: Vec::new(),
            running,
            waiting,
            locked: false,
        }
    }

    #[test]
    fn a_tile_is_fresher_than_an_observer_and_a_request_needs_you() {
        let roster = Roster {
            local: vec![local("a", Some("A"), false, false), local("b", None, false, false)],
            ..Roster::default()
        };
        let observed = |id: &str| match id {
            "a" => Facts { running: true, cost: 0.2, ..Facts::default() },
            _ => Facts::default(),
        };
        let mut shown = HashMap::new();
        shown.insert("b".to_string(), Shown { running: false, waiting: true, waiting_since: None, cost: 1.5 });
        let got = rows(&roster, observed, &shown, "/home/me", 1_240);
        let a = got.iter().find(|r| r.key == "a").unwrap();
        assert_eq!((a.state, a.cost.as_str(), a.ran.as_str()), (AgentState::Running, "$0.20", "4m"));
        let b = got.iter().find(|r| r.key == "b").unwrap();
        assert_eq!((b.state, b.cost.as_str(), b.title.as_str()), (AgentState::NeedsYou, "$1.50", "Untitled"));
        assert_eq!(b.project, "~/code/mu");
    }

    #[test]
    fn a_remote_row_is_listed_by_its_host_and_id_with_its_own_waiting() {
        let live = LiveSession {
            path: "remote/far/r1.jsonl".into(),
            pid: 0,
            print_run: false,
            inbox: false,
            started: "2026-01-01T00:00:00Z".into(),
            kind: Some("agent".into()),
            agent: None,
            cwd: Some("/w".into()),
            parent: None,
            abort: false,
            waiting: true,
            locked: false,
            client: Some(ClientInfo { host: "laptop".into(), since: 1, observer: false }),
            clients: Vec::new(),
            running: false,
        };
        let r = LiveRow {
            live,
            parent: None,
            modified: None,
            title: Some("Deploy".into()),
            host: Some("far".into()),
            hint: None,
            attach: None,
            helper: None,
            state_key: None,
            actions: Vec::new(),
        };
        assert_eq!(remote_key(&r), ("far".to_string(), "r1".to_string()));
        let roster = Roster { remote: vec![r], ..Roster::default() };
        let got = rows(&roster, |_| Facts::default(), &HashMap::new(), "/home/me", 0);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].key.as_str(), got[0].host.as_str(), got[0].attached.as_str()), ("far/r1", "far", "laptop"));
        assert_eq!((got[0].state, got[0].title.as_str()), (AgentState::NeedsYou, "Deploy"));
    }
}
