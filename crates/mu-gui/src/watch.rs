//! Followers: a connection to a listed agent that no tile shows while that agent runs a turn or waits on the user,
//! so the list shows what it is doing and what it waits for, live, and notifications fire for it. A follower is an
//! observer (`Role::Observe`) that asks the agent for no history (`History::None`): the agent sends it its state
//! and the events that change it, never prose or tool output, so what the app keeps for an agent is a small
//! `AgentStatus`, not a transcript. It never controls the agent, and the requests it is shown are not answered from
//! here. A follower attaches when `mu agent list` shows its agent running or waiting, and lets go `OBSERVER_LINGER`
//! after it shows neither: an idle agent holds no connection from the app, and a request is noticed within one
//! poll at worst.
//!
//! `let _ = this.update(..)` in a task: the error is the list having closed while the task waited.
use crate::binding::{Seen, Target};
use crate::bridge::{Session, SessionOut};
use crate::launch::{self, AgentRow};
use crate::ux;
use crate::views::agents::{Row, state_of};
use gpui::{Context, EventEmitter, Task};
use mu_base::config::{MuNotify, NotifyKind};
use mu_base::events::AgentEvent;
use mu_base::lifecycle::{Group, SessionRow};
use mu_base::live::ClientInfo;
use mu_base::prlink::{GithubRepo, PrLink};
use mu_base::wire::{History, Role};
use mu_front::bell::{self, WokenBell};
use mu_front::host::sessions::{Actions, ClientEvidence, LiveRow, Maintain};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long a follower stays after its agent shows neither a running turn nor a waiting request.
pub const OBSERVER_LINGER: Duration = Duration::from_secs(60);

/// What the watchers tell the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchEvent {
    /// A watched agent's status changed: the list reads it again.
    Changed,
    /// A watched agent asks for the user, as `[notify]` says to tell: the OS notification is the app's to post.
    Notify { agent: String, kind: NotifyKind },
}

/// What a followed agent is doing, as its follower has seen it so far: all the app keeps of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentStatus {
    /// A turn runs.
    pub running: bool,
    /// The session's spend in dollars.
    pub cost: f64,
    /// The session's title, when it has one.
    pub title: Option<String>,
    /// When a request began to wait on the user (a question, an approval, a review or a web setup), until it is
    /// answered or its turn ends, and what it asks.
    pub waiting_since: Option<Instant>,
    pub waiting: Option<String>,
    /// The last error the agent reported.
    pub last_error: Option<String>,
    /// The agent's connection ended; the list keeps its last status until the agent leaves the list.
    pub ended: bool,
    /// What the agent's PRs are looked up by: its repository, its branch and how far ahead of its upstream that is,
    /// and the PRs it is linked to.
    pub repo: Option<Box<GithubRepo>>,
    pub branch: Option<String>,
    pub ahead: Option<u32>,
    pub pr_links: Vec<PrLink>,
}

/// The reducer of a follower: the events that come to a follower (see `mu_base::wire::follows`) into an
/// `AgentStatus`, and the notifications `[notify]` asks for.
pub struct Follower {
    pub status: AgentStatus,
    bell: WokenBell,
    notify: MuNotify,
    catching_up: bool,
    jobs_committed: HashSet<String>,
    jobs_running: bool,
}

impl Follower {
    pub fn new(notify: MuNotify) -> Self {
        Self {
            status: AgentStatus::default(),
            bell: WokenBell::default(),
            notify,
            catching_up: false,
            jobs_committed: HashSet::new(),
            jobs_running: false,
        }
    }

    fn gate(&self, kind: NotifyKind, notes: &mut Vec<NotifyKind>) {
        if let Some(kind) = bell::gate(kind, &self.notify, self.catching_up) {
            notes.push(kind);
        }
    }

    fn request(&mut self, summary: String, notes: &mut Vec<NotifyKind>) {
        self.status.waiting_since.get_or_insert_with(Instant::now);
        self.status.waiting = Some(summary);
        if self.bell.on_attention() {
            self.gate(NotifyKind::Request, notes);
        }
    }

    /// One event; the notifications it asks for.
    pub fn event(&mut self, e: AgentEvent) -> Vec<NotifyKind> {
        let mut notes = Vec::new();
        match e {
            AgentEvent::Replay(on) => self.catching_up = on,
            AgentEvent::TurnStart => {
                self.status.running = true;
                self.bell.on_turn_start();
            }
            AgentEvent::Woken { .. } => self.bell.on_woken(),
            AgentEvent::TurnFailed => self.bell.on_turn_failed(),
            AgentEvent::TurnEnd { aborted } => {
                self.status.running = false;
                self.status.waiting_since = None;
                self.status.waiting = None;
                if let Some(kind) = self.bell.on_turn_end(aborted, self.jobs_running) {
                    self.gate(bell::finished_as(kind, &self.notify), &mut notes);
                }
            }
            AgentEvent::Status(s) => {
                self.status.cost = s.cost;
                self.status.title = s.title.filter(|t| !t.trim().is_empty());
                self.status.repo = s.repo;
                self.status.branch = s.git.as_ref().and_then(|g| g.branch.clone());
                self.status.ahead = s.git.as_ref().map(|g| g.ahead);
                self.status.pr_links = s.pr_links;
            }
            AgentEvent::Jobs(jobs) => {
                if jobs.is_empty() {
                    self.jobs_committed.clear();
                }
                self.jobs_running = jobs.iter().any(|j| j.state.is_active());
                for j in jobs.iter().filter(|j| !j.state.is_active()) {
                    if self.jobs_committed.insert(j.name.clone()) {
                        self.gate(NotifyKind::JobDone, &mut notes);
                    }
                }
            }
            AgentEvent::Ask { questions, .. } => {
                // gate: allow(swallowed-error) a request with no question text notifies with a blank summary
                let summary = questions.first().map(|q| q.question.clone()).unwrap_or_default();
                self.request(summary, &mut notes);
            }
            AgentEvent::Approve { request, .. } => self.request(request.title, &mut notes),
            AgentEvent::Review { request, .. } => self.request(request.title, &mut notes),
            AgentEvent::WebSetup { .. } => self.request(String::new(), &mut notes),
            AgentEvent::Answered { .. } => {
                self.bell.on_answered();
                self.status.waiting_since = None;
                self.status.waiting = None;
            }
            AgentEvent::Error(text) => self.status.last_error = text.lines().next().map(str::to_string),
            AgentEvent::Exit => {
                self.status.running = false;
                self.status.waiting_since = None;
                self.status.waiting = None;
                self.status.ended = true;
            }
            _ => {}
        }
        notes
    }
}

struct Watched {
    /// The follower's connection. Dropping it leaves the agent, which then runs on as before.
    _session: Session,
    status: AgentStatus,
    /// Since when the agent shows neither a running turn nor a waiting request, for `OBSERVER_LINGER`.
    quiet_since: Option<Instant>,
    _task: Task<()>,
}

/// The followers of the listed agents, by agent id.
pub struct Watch {
    watched: BTreeMap<String, Watched>,
    notify: MuNotify,
}

impl EventEmitter<WatchEvent> for Watch {}

impl Watch {
    /// No followers yet; `notify` is the `[notify]` policy the followers' notifications follow.
    pub fn new(notify: MuNotify) -> Self {
        Self { watched: BTreeMap::new(), notify }
    }

    /// The `[notify]` policy the followers made from now on follow.
    pub fn set_notify(&mut self, notify: MuNotify) {
        self.notify = notify;
    }

    /// The status of the followed agent `id`, if one is followed.
    pub fn status(&self, id: &str) -> Option<AgentStatus> {
        self.watched.get(id).map(|w| w.status.clone())
    }

    /// How many followers there are.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.watched.len()
    }

    /// Brings the followers in line with the last poll: `listed` is every agent the list shows that no tile does,
    /// with whether it runs a turn or waits on the user. `now` is the poll's time (see `plan`).
    pub fn sync(&mut self, listed: &[(String, bool)], mu: &launch::Mu, now: Instant, cx: &mut Context<Self>) {
        let watched: Vec<(String, Option<Instant>)> =
            self.watched.iter().map(|(id, w)| (id.clone(), w.quiet_since)).collect();
        let Plan { drop, start, quiet } = plan(&watched, listed, now);
        for id in drop {
            self.watched.remove(&id);
        }
        for (id, since) in quiet {
            if let Some(w) = self.watched.get_mut(&id) {
                w.quiet_since = since;
            }
        }
        for id in start {
            self.start(&id, mu, cx);
        }
    }

    fn start(&mut self, id: &str, mu: &launch::Mu, cx: &mut Context<Self>) {
        let Ok(mut session) = Session::start_with(launch::link_to(mu, id), Role::Observe, History::None) else {
            return;
        };
        let mut output = session.take_output();
        let notify = self.notify;
        let agent = id.to_string();
        let task = cx.spawn(async move |this, cx| {
            let mut follower = Follower::new(notify);
            while let Some(out) = output.recv().await {
                let mut notes = Vec::new();
                match out {
                    SessionOut::Event(e) => notes = follower.event(e),
                    SessionOut::Ended(_) => {
                        ux::gone::update(&this, cx, |w, cx| w.ended(&agent, cx));
                        return;
                    }
                    _ => {}
                }
                let status = follower.status.clone();
                ux::gone::update(&this, cx, |w, cx| {
                    w.record(&agent, status, cx);
                    for kind in notes {
                        cx.emit(WatchEvent::Notify { agent: agent.clone(), kind });
                    }
                });
            }
        });
        self.watched.insert(
            id.to_string(),
            Watched { _session: session, status: AgentStatus::default(), quiet_since: None, _task: task },
        );
    }

    /// Records the status a follower read; the list is told only when it differs.
    fn record(&mut self, id: &str, status: AgentStatus, cx: &mut Context<Self>) {
        let Some(w) = self.watched.get_mut(id) else { return };
        if w.status != status {
            w.status = status;
            cx.emit(WatchEvent::Changed);
        }
    }

    /// The agent's connection ended: its status stops changing, and it is not followed again until it leaves the list.
    fn ended(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(w) = self.watched.get_mut(id) else { return };
        w.status = AgentStatus { running: false, waiting_since: None, waiting: None, ended: true, ..w.status.clone() };
        cx.emit(WatchEvent::Changed);
    }
}

/// What a sync does: the followers it drops, the agents it starts one for, and the new `quiet_since` of the
/// followers it keeps whose agent has changed between busy and quiet.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub drop: Vec<String>,
    pub start: Vec<String>,
    pub quiet: Vec<(String, Option<Instant>)>,
}

/// Which followers a sync drops and which it starts. `watched` is each follower and since when its agent has been
/// quiet; `listed` is each listed agent that no tile shows and whether it is busy (a turn runs or a request waits).
/// An agent that is not listed any more loses its follower; a busy one that has none gets one; a quiet one keeps
/// its follower for `OBSERVER_LINGER` and then loses it. A quiet agent that has no follower gets none.
pub fn plan(watched: &[(String, Option<Instant>)], listed: &[(String, bool)], now: Instant) -> Plan {
    let mut plan = Plan::default();
    for (id, quiet_since) in watched {
        match listed.iter().find(|(l, _)| l == id) {
            None => plan.drop.push(id.clone()),
            Some((_, true)) if quiet_since.is_some() => plan.quiet.push((id.clone(), None)),
            Some((_, true)) => {}
            Some((_, false)) => match quiet_since {
                None => plan.quiet.push((id.clone(), Some(now))),
                Some(since) if now.saturating_duration_since(*since) >= OBSERVER_LINGER => plan.drop.push(id.clone()),
                Some(_) => {}
            },
        }
    }
    for (id, busy) in listed {
        if *busy && !watched.iter().any(|(w, _)| w == id) {
            plan.start.push(id.clone());
        }
    }
    plan
}

/// The agents the last polls listed: `mu agent list` for this machine, and the `[sessions] sources` rows.
#[derive(Clone, Default)]
pub struct Roster {
    pub local: Vec<AgentRow>,
    pub remote: Vec<LiveRow>,
    /// Last-known rows for failed remote listings, for display only, never evidence of liveness.
    pub remote_unlisted: Vec<LiveRow>,
    /// The commands of the remote rows, by (host, id): what the list's actions run.
    pub actions: HashMap<(String, String), Actions>,
    /// The command that starts an agent on each remote, by remote name: what a draft on that host runs.
    pub targets: HashMap<String, Vec<String>>,
    /// Remotes whose configured sources advertise a trusted host command.
    pub trusted_hosts: HashSet<String>,
    /// Standalone host command for each remote that advertises one (`mu --host`), by remote name.
    pub host_commands: HashMap<String, String>,
    /// The commands that update or describe a remote's `mu`, and how many of its agents run an older build, by
    /// remote name.
    pub maintain: HashMap<String, Maintain>,
    /// Connection evidence from all source rows for each (host, id).
    pub client_evidence: HashMap<(String, String), ClientEvidence>,
    /// Remotes that explicitly marked a complete agent listing this poll.
    pub complete_hosts: HashSet<String>,
    /// Whether the last poll listed this machine's agents (`mu agent list` answered).
    pub local_listed: bool,
    /// Why the last poll failed, if it did; the list keeps the rows it had.
    pub note: Option<String>,
    /// The profile's stored sessions as last listed: every Active one and, once asked for, the newest archived.
    pub stored: Vec<SessionRow>,
    /// What a remote's agents' sessions are, by (host, id), as far as its host or a tile has said.
    pub remote_stored: HashMap<(String, String), SessionRow>,
    /// The last known spend of a session, by id: a row keeps it when its agent exits.
    pub costs: HashMap<String, f64>,
}

impl Roster {
    /// What the last poll found of `target` and the tile's active bridge.
    pub fn seen(&self, target: &Target, client_id: Option<&str>) -> Seen {
        let ours = |client: Option<&ClientInfo>, clients: &[ClientInfo], complete: bool| {
            let id = client_id.filter(|id| !id.is_empty())?;
            let mut unknown = !complete;
            for c in client.into_iter().chain(clients) {
                match c.client_id.as_deref() {
                    Some(found) if found == id => return Some(true),
                    None | Some("") => unknown = true,
                    Some(_) => {}
                }
            }
            (!unknown).then_some(false)
        };
        match target {
            Target::Local { id } if self.local_listed => match self.local.iter().find(|a| &a.id == id) {
                Some(a) => Seen::Listed { ours: ours(a.client.as_ref(), &a.clients, true) },
                None => Seen::Absent,
            },
            Target::Local { .. } => Seen::Unknown,
            Target::Remote { host, id, .. } => {
                let key = (host.clone(), id.clone());
                if let Some(evidence) = self.client_evidence.get(&key) {
                    let ours = client_id.filter(|id| !id.is_empty()).and_then(|id| evidence.contains(id));
                    Seen::Listed { ours }
                } else if let Some(r) = self.remote.iter().find(|r| remote_key(r) == key) {
                    Seen::Listed { ours: ours(r.live.client.as_ref(), &r.live.clients, false) }
                } else if self.complete_hosts.contains(host)
                    && !self.remote_unlisted.iter().any(|r| remote_key(r) == key)
                {
                    Seen::Absent
                } else {
                    Seen::Unknown
                }
            }
        }
    }
}

/// The key of an unsent draft session row: its `SessionKey` id.
pub const DRAFT_KEY: &str = "draft:";

pub(crate) fn unix(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The stored sessions with no live agent, as list rows. A row is keyed by its session id whether or not an agent runs
/// it, so it stays put when one starts or exits.
fn dormant_rows(roster: &Roster, home: &str, now: i64) -> Vec<Row> {
    let live: HashSet<&str> = roster.local.iter().map(|a| a.id.as_str()).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for s in &roster.stored {
        let id = s.id.0.as_str();
        let Some(title) = session_title(None, &s.title) else { continue };
        if live.contains(id) || !seen.insert(id) {
            continue;
        }
        out.push(Row {
            key: id.to_string(),
            title,
            host: "here".into(),
            attached: "—".into(),
            ran: age(now - s.modified),
            cost: roster.costs.get(id).map_or_else(String::new, |c| money(*c)),
            state: state_of(s.group == Group::NeedsYou, s.group == Group::Working, None),
            project: project(&s.cwd, home),
            started: s.modified,
            began: s.modified,
            waiting_since: None,
            archived: s.group == Group::Archived,
            dormant: true,
            pending: false,
            fresh: false,
            pr: None,
        });
    }
    out
}

/// What a tile says of the agent it shows. It is fresher than an observer's facts, so it wins.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// A turn runs or a background job is active.
    pub running: bool,
    pub waiting: bool,
    pub waiting_since: Option<Instant>,
    pub cost: f64,
    /// The title the tile has for the session (its agent's, else its first prompt), when it has one.
    pub title: Option<String>,
    /// The tile has read an empty conversation: the agent has had no message.
    pub fresh: bool,
}

/// The key a remote row is listed and acted on by: its host and its id.
pub fn remote_key(r: &LiveRow) -> (String, String) {
    // gate: allow(swallowed-error) a path with no file name keys as an empty id, which matches no tile
    let id = r.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    (r.host_label().to_string(), id)
}

/// A remote row's key in the list (`Row::key`): `host/id`.
pub fn row_key(r: &LiveRow) -> String {
    let (host, id) = remote_key(r);
    format!("{host}/{id}")
}

/// The list's rows: this machine's agents from `roster.local`, with the facts of their tile or their observer
/// (`facts` gives an observer's, by id), then the remote rows and the stored sessions no agent runs. A row's `started`
/// is its last activity: the session file's last write, or when the agent started if that is unknown. `home` shortens
/// a project's path to `~`; `now` is unix seconds, for the ages.
pub fn rows(
    roster: &Roster,
    facts: impl Fn(&str) -> AgentStatus,
    shown: &HashMap<String, Shown>,
    home: &str,
    now: i64,
) -> Vec<Row> {
    let files: HashMap<&str, &SessionRow> = roster.stored.iter().map(|s| (s.id.0.as_str(), s)).collect();
    let local = roster.local.iter().map(|a| {
        let tile = shown.get(&a.id);
        let facts = facts(&a.id);
        let file = files.get(a.id.as_str());
        let running = a.running || facts.running || tile.is_some_and(|t| t.running);
        let waiting = a.waiting || a.locked || facts.waiting_since.is_some() || tile.is_some_and(|t| t.waiting);
        let active = a.modified.or_else(|| file.map(|s| s.modified)).unwrap_or(a.started);
        let title = a.title.as_deref().or(facts.title.as_deref());
        let prompt = a.first_prompt.as_deref().unwrap_or_else(|| file.map_or("", |s| &s.title));
        let named = session_title(title, prompt).or_else(|| tile.and_then(|t| t.title.clone()));
        Row {
            key: a.id.clone(),
            // A turn or a request outranks a listing that has not caught up: nothing that wants the user is filed.
            archived: !running && !waiting && file.is_some_and(|s| s.group == Group::Archived),
            dormant: false,
            pending: file.is_some_and(|s| running && crate::lifecycle::pending(s)),
            pr: None,
            fresh: named.is_none() && !running && tile.is_none_or(|t| t.fresh),
            title: named.unwrap_or_else(|| NEW_SESSION.into()),
            host: "here".into(),
            attached: a.client.as_ref().map_or_else(|| "—".into(), |c| c.host.clone()),
            ran: age(now - active),
            cost: money(tile.map_or(facts.cost, |t| t.cost)),
            state: state_of(waiting, running, None),
            project: project(&a.cwd, home),
            started: active,
            began: a.started,
            waiting_since: tile.and_then(|t| t.waiting_since).or(facts.waiting_since),
        }
    });
    let remote = roster.remote.iter().chain(&roster.remote_unlisted).map(|r| {
        let host = r.host_label().to_string();
        // A remote agent's tile is known by the row that opened it.
        let tile = shown.get(&row_key(r));
        let running = r.live.running || tile.is_some_and(|t| t.running);
        let waiting = r.live.waiting || r.live.locked || tile.is_some_and(|t| t.waiting);
        let started = r.live.started.parse::<jiff::Timestamp>().map_or(0, |t| t.as_second());
        let active = started.max(r.modified.map_or(0, unix));
        // gate: allow(swallowed-error) an agent with no directory shows it blank
        let cwd = r.live.cwd.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        // A source says nothing of whether an untitled agent has had a message, so a row is "waiting for the first
        // message" only when a tile of the app has read its conversation and found it empty.
        let named = session_title(r.title.as_deref(), "").or_else(|| tile.and_then(|t| t.title.clone()));
        let stored = roster.remote_stored.get(&remote_key(r));
        Row {
            key: row_key(r),
            archived: !running && !waiting && stored.is_some_and(|s| s.group == Group::Archived),
            dormant: false,
            pending: stored.is_some_and(|s| running && crate::lifecycle::pending(s)),
            pr: None,
            fresh: named.is_none() && tile.is_some_and(|t| t.fresh),
            title: named.unwrap_or_else(|| NEW_SESSION.into()),
            attached: r.live.client.as_ref().map_or_else(|| "—".into(), |c| c.host.clone()),
            ran: if active > 0 { age(now - active) } else { String::new() },
            cost: String::new(),
            state: state_of(waiting, running, None),
            project: project(&cwd, home),
            host,
            started: active,
            began: started,
            waiting_since: None,
        }
    });
    local.chain(remote).chain(dormant_rows(roster, home, now)).collect()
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
pub(crate) fn money(cost: f64) -> String {
    if cost > 0.0 { format!("${cost:.2}") } else { String::new() }
}

/// What a session with no title and nothing said is called.
pub const NEW_SESSION: &str = "New session";

/// The one name a session has everywhere (tab, header, agent list, palette, notifications): its title, else its
/// first prompt as one plain line, else nothing (callers say `NEW_SESSION` or fall back to the id).
pub fn session_title(title: Option<&str>, first_prompt: &str) -> Option<String> {
    title.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).or_else(|| {
        let line = plain_line(first_prompt);
        (!line.is_empty()).then_some(line)
    })
}

/// `text` as one line without its markdown scaffolding: heading, quote and list markers at the start of a line,
/// emphasis and code marks, and runs of whitespace.
pub fn plain_line(text: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_start();
        loop {
            let next = rest
                .trim_start_matches('#')
                .strip_prefix(' ')
                .filter(|_| rest.starts_with('#'))
                .or_else(|| rest.strip_prefix("> ").or_else(|| rest.strip_prefix('>')))
                .or_else(|| ['-', '*', '+'].iter().find_map(|m| rest.strip_prefix(*m)?.strip_prefix(' ')))
                .or_else(|| {
                    let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
                    (digits.len() < rest.len()).then(|| digits.strip_prefix(". ")).flatten()
                });
            match next {
                Some(n) => rest = n.trim_start(),
                None => break,
            }
        }
        words.extend(rest.split_whitespace().map(|w| w.replace(['*', '`'], "").trim_matches('_').to_string()));
    }
    words.retain(|w| !w.is_empty());
    words.join(" ")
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

    fn quiet(ids: &[&str]) -> Vec<(String, Option<Instant>)> {
        ids.iter().map(|i| (i.to_string(), None)).collect()
    }

    fn listed(v: &[(&str, bool)]) -> Vec<(String, bool)> {
        v.iter().map(|(i, busy)| (i.to_string(), *busy)).collect()
    }

    #[test]
    fn a_follower_attaches_while_its_agent_is_busy_and_never_to_an_idle_agent() {
        let now = Instant::now();
        let p = plan(&[], &listed(&[("busy", true), ("idle", false)]), now);
        assert_eq!(p.start, s(&["busy"]), "an idle agent holds no connection from the app");
        let kept = plan(&quiet(&["busy"]), &listed(&[("busy", true)]), now);
        assert_eq!(kept, Plan::default(), "a follower is not started again");
    }

    #[test]
    fn a_follower_stays_for_the_linger_after_its_agent_goes_quiet_and_then_lets_go() {
        let t0 = Instant::now();
        let busy = plan(&quiet(&["a"]), &listed(&[("a", false)]), t0);
        assert_eq!(busy.quiet, [("a".to_string(), Some(t0))], "the clock starts when the agent goes quiet");
        let within = plan(&[("a".into(), Some(t0))], &listed(&[("a", false)]), t0 + OBSERVER_LINGER / 2);
        assert_eq!(within, Plan::default());
        let after = plan(&[("a".into(), Some(t0))], &listed(&[("a", false)]), t0 + OBSERVER_LINGER);
        assert_eq!(after.drop, s(&["a"]));
        let again = plan(&[("a".into(), Some(t0))], &listed(&[("a", true)]), t0 + OBSERVER_LINGER / 2);
        assert_eq!(again.quiet, [("a".to_string(), None)], "busy again: the clock stops");
        let gone = plan(&quiet(&["a"]), &[], t0);
        assert_eq!(gone.drop, s(&["a"]), "an agent that left the list loses its follower");
    }

    #[test]
    fn a_follower_reads_the_agents_state_from_the_events_it_is_sent() {
        use mu_base::events::{AskQuestion, StatusSnapshot};
        let mut f = Follower::new(MuNotify::default());
        f.event(AgentEvent::Status(StatusSnapshot { cost: 0.5, title: Some("Deploy".into()), ..Default::default() }));
        assert_eq!((f.status.cost, f.status.title.as_deref()), (0.5, Some("Deploy")));
        f.event(AgentEvent::TurnStart);
        assert!(f.status.running);
        let (reply, _rx) = tokio::sync::oneshot::channel();
        let question = AskQuestion {
            question: "Which?".into(),
            context: None,
            header: None,
            options: Vec::new(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        let notes = f.event(AgentEvent::Ask { questions: vec![question.clone()], reply });
        assert_eq!(notes, [NotifyKind::Request], "a request notifies once");
        assert_eq!(f.status.waiting.as_deref(), Some("Which?"));
        assert!(f.status.waiting_since.is_some());
        f.event(AgentEvent::Answered {
            approval: false,
            summary: "Which?".into(),
            host: "devbox".into(),
            answer: "A".into(),
        });
        let (reply, _rx) = tokio::sync::oneshot::channel();
        let notes = f.event(AgentEvent::Ask { questions: vec![question], reply });
        assert_eq!(notes, [NotifyKind::Request], "a request after the last was answered notifies again");
        f.event(AgentEvent::Error("boom\nmore".into()));
        assert_eq!(f.status.last_error.as_deref(), Some("boom"));
        let notes = f.event(AgentEvent::TurnEnd { aborted: false });
        assert!(!f.status.running && f.status.waiting_since.is_none(), "the turn's end clears the wait");
        assert!(notes.is_empty(), "the request already notified for this turn");
        f.event(AgentEvent::Exit);
        assert!(f.status.ended);
    }

    #[test]
    fn a_follower_notifies_when_a_turn_ends_with_nothing_asked() {
        let mut f = Follower::new(MuNotify::default());
        f.event(AgentEvent::TurnStart);
        assert_eq!(f.event(AgentEvent::TurnEnd { aborted: false }), [NotifyKind::TurnEnd]);
        // what it was sent while it caught up has already happened
        f.event(AgentEvent::Replay(true));
        f.event(AgentEvent::TurnStart);
        assert!(f.event(AgentEvent::TurnEnd { aborted: false }).is_empty());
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
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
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
            "a" => AgentStatus { running: true, cost: 0.2, ..AgentStatus::default() },
            _ => AgentStatus::default(),
        };
        let mut shown = HashMap::new();
        let tile = |title: Option<&str>, fresh| Shown {
            running: false,
            waiting: true,
            waiting_since: None,
            cost: 1.5,
            title: title.map(String::from),
            fresh,
        };
        shown.insert("b".to_string(), tile(None, true));
        let got = rows(&roster, observed, &shown, "/home/me", 1_240);
        let a = got.iter().find(|r| r.key == "a").unwrap();
        assert_eq!((a.state, a.cost.as_str(), a.ran.as_str()), (AgentState::Running, "$0.20", "4m"));
        let b = got.iter().find(|r| r.key == "b").unwrap();
        assert_eq!((b.state, b.cost.as_str(), b.title.as_str()), (AgentState::NeedsYou, "$1.50", NEW_SESSION));
        assert_eq!(b.project, "~/code/mu");
        assert!((b.fresh, a.fresh) == (true, false), "only an agent with no title or prompt is fresh");
    }

    #[test]
    fn a_title_falls_back_to_the_first_prompt_as_one_plain_line_and_then_to_nothing() {
        assert_eq!(session_title(Some(" Deploy "), "ignored").as_deref(), Some("Deploy"));
        assert_eq!(
            session_title(None, "# Goal\n\nRead-only audit of **the** `brewery`\n- first\n> quoted").as_deref(),
            Some("Goal Read-only audit of the brewery first quoted")
        );
        assert_eq!(session_title(Some("  "), "1. Fix it\n   now").as_deref(), Some("Fix it now"));
        assert_eq!(session_title(None, "## > - _keep_ #tag").as_deref(), Some("keep #tag"));
        assert_eq!(session_title(None, "  \n # \n"), None);
        assert_eq!(session_title(None, ""), None, "the working directory no longer names a session");
    }

    #[test]
    fn a_live_agent_is_sorted_by_its_session_files_last_write_and_named_from_its_first_prompt() {
        let roster = Roster {
            local: vec![local("busy", None, false, true), local("quiet", Some("Quiet"), false, false)],
            stored: vec![stored("busy", "# Fix the build", 5_000, Group::Working)],
            ..Roster::default()
        };
        let got = rows(&roster, |_| AgentStatus::default(), &HashMap::new(), "/home/me", 5_060);
        let busy = got.iter().find(|r| r.key == "busy").unwrap();
        assert_eq!(
            (busy.started, busy.began, busy.ran.as_str(), busy.title.as_str()),
            (5_000, 1_000, "1m", "Fix the build")
        );
        let quiet = got.iter().find(|r| r.key == "quiet").unwrap();
        assert_eq!((quiet.started, quiet.began), (1_000, 1_000), "no session file seen: the start time");
    }

    fn stored(id: &str, title: &str, modified: i64, group: Group) -> SessionRow {
        use mu_base::lifecycle::{Observation, Refusal};
        SessionRow {
            id: id.into(),
            path: format!("/s/2026-01-01T00-00-00-000Z_{id}.jsonl").into(),
            title: title.into(),
            cwd: "/home/me/code/mu".into(),
            modified,
            group,
            observation: Observation::Unavailable { reason: Refusal::Unavailable },
        }
    }

    #[test]
    fn stored_sessions_without_an_agent_keep_their_key_and_group() {
        let day = 86_400;
        let now = 100 * day;
        let at = |id: &str, title: &str, age: i64, group| stored(id, title, now - age, group);
        let roster = Roster {
            local: vec![local("live", Some("Running now"), false, true), local("warm", Some("Warm"), false, false)],
            stored: vec![
                at("live", "Running now", 60, Group::Working),
                at("warm", "Warm", 2 * day, Group::Archived),
                at("cold", "# Why is it slow", 3 * day, Group::Idle),
                at("done", "Ancient", 30 * day, Group::Archived),
                at("empty", "", 60, Group::Idle),
            ],
            ..Roster::default()
        };
        let got = rows(&roster, |_| AgentStatus::default(), &HashMap::new(), "/home/me", now);
        let seen: Vec<(&str, bool, bool)> = got.iter().map(|r| (r.key.as_str(), r.archived, r.dormant)).collect();
        assert_eq!(
            seen,
            [("live", false, false), ("warm", true, false), ("cold", false, true), ("done", true, true)],
            "each once, by id: a turn is never filed, an empty one is no session"
        );
        assert_eq!(
            (got[2].title.as_str(), got[2].ran.as_str(), got[2].state),
            ("Why is it slow", "3d", AgentState::Idle)
        );
    }

    #[test]
    fn a_row_keeps_its_place_and_content_when_its_agent_exits() {
        let at = stored("a", "Attach fix", 900, Group::Idle);
        let mut agent = local("a", Some("Attach fix"), false, false);
        agent.modified = Some(900);
        let costs = HashMap::from([("a".to_string(), 1.5)]);
        let live = Roster { local: vec![agent], stored: vec![at.clone()], costs: costs.clone(), ..Roster::default() };
        let gone = Roster { stored: vec![at], costs, ..Roster::default() };
        let facts = |_: &str| AgentStatus { cost: 1.5, ..AgentStatus::default() };
        let one = |r: &Roster| rows(r, facts, &HashMap::new(), "/home/me", 960).remove(0);
        let (a, b) = (one(&live), one(&gone));
        assert_eq!(
            (a.key, a.title, a.project, a.ran, a.cost, a.started),
            (b.key, b.title, b.project, b.ran, b.cost, b.started)
        );
    }

    fn remote_row(id: &str, running: bool, waiting: bool, locked: bool) -> LiveRow {
        let live = LiveSession {
            path: format!("remote/far/{id}.jsonl").into(),
            pid: 0,
            print_run: false,
            inbox: false,
            started: "2026-01-01T00:00:00Z".into(),
            kind: Some("agent".into()),
            agent: None,
            cwd: Some("/w".into()),
            parent: None,
            abort: false,
            waiting,
            locked,
            client: Some(ClientInfo { host: "laptop".into(), since: 1, client_id: None, observer: false }),
            clients: Vec::new(),
            running,
        };
        LiveRow {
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
        }
    }

    #[test]
    fn a_poll_says_whether_a_tiles_agent_runs_and_whether_its_bridge_is_connected() {
        let saved =
            crate::workspace::SavedSession { file: "remote/far/r1.jsonl".into(), cwd: "/w".into(), attach: None };
        let far = Target::remote("far/r1", saved);
        let here = Target::Local { id: "a".into() };
        let mut roster =
            Roster { local: vec![local("a", None, false, false)], local_listed: true, ..Roster::default() };
        let ours = Some("aec079de-bbeb-44a7-a5c9-222302358bea");
        let other = Some("9914d06b-13b6-4871-9c6c-459adf893569");
        let present = Seen::Listed { ours: Some(true) };
        let missing = Seen::Listed { ours: Some(false) };
        let unknown = Seen::Listed { ours: None };
        assert_eq!(roster.seen(&here, ours), missing, "nobody is connected");
        assert_eq!(roster.seen(&here, None), unknown, "the tile has no bridge");
        let observer = |id: Option<&str>| ClientInfo {
            host: "laptop".into(),
            since: 1,
            client_id: id.map(str::to_string),
            observer: true,
        };
        roster.local[0].clients = vec![observer(ours), observer(other)];
        assert_eq!(roster.seen(&here, ours), present, "an observer counts");
        roster.local[0].clients.remove(0);
        assert_eq!(roster.seen(&here, ours), missing, "the other connection has the same hostname");
        assert_eq!(roster.seen(&here, other), present);
        let mut binding = crate::binding::Binding::new(here.clone());
        let at = Instant::now();
        for n in 0..crate::binding::MISSES {
            let poll = at + Duration::from_secs(u64::from(n));
            let act = binding.observe(crate::binding::Phase::Live, roster.seen(&here, ours), poll, poll);
            let expected = if n + 1 == crate::binding::MISSES {
                crate::binding::Act::Reconnect
            } else {
                crate::binding::Act::Keep
            };
            assert_eq!(act, expected);
        }
        roster.local[0].clients.push(observer(None));
        assert_eq!(roster.seen(&here, ours), unknown, "an unidentified connection could be ours");
        assert_eq!(roster.seen(&here, other), present, "a positive match is still evidence");
        roster.local.clear();
        assert_eq!(roster.seen(&here, ours), Seen::Absent);
        roster.local_listed = false;
        assert_eq!(roster.seen(&here, ours), Seen::Unknown, "a list that failed says nothing");

        assert_eq!(roster.seen(&far, ours), Seen::Unknown);
        roster.targets.insert("far".into(), vec!["new".into()]);
        assert_eq!(roster.seen(&far, ours), Seen::Unknown, "start capability is not a listing");
        roster.targets.clear();
        roster.maintain.insert("far".into(), Maintain { status: Some(vec!["status".into()]), ..Maintain::default() });
        assert_eq!(roster.seen(&far, ours), Seen::Unknown, "maintenance capability is not a listing");
        roster.maintain.clear();
        roster.remote.push(remote_row("another", false, false, false));
        assert_eq!(roster.seen(&far, ours), Seen::Unknown, "another agent is not a complete listing");
        roster.complete_hosts.insert("elsewhere".into());
        assert_eq!(roster.seen(&far, ours), Seen::Unknown, "the marker must name the agent's host");
        roster.complete_hosts.insert("far".into());
        assert_eq!(roster.seen(&far, ours), Seen::Absent, "a complete listing that omits the agent");
        roster.remote = vec![remote_row("r1", false, false, false)];
        assert_eq!(roster.seen(&far, ours), unknown, "a host marker does not list the agent's connections");
        let mut binding = crate::binding::Binding::new(far.clone());
        for n in 0..crate::binding::MISSES {
            let poll = at + Duration::from_secs(u64::from(n));
            assert_eq!(
                binding.observe(crate::binding::Phase::Live, roster.seen(&far, ours), poll, poll),
                crate::binding::Act::Keep,
            );
        }
        let remote = &mut roster.remote[0].live;
        remote.client.as_mut().unwrap().client_id = other.map(str::to_string);
        remote.clients = vec![observer(other)];
        assert_eq!(roster.seen(&far, ours), unknown, "a row outside a poll cannot rule out a client");
        assert_eq!(roster.seen(&far, other), present, "the controller is also a connection");
    }

    #[test]
    fn a_session_is_busy_when_a_turn_runs_or_a_job_is_active_wherever_it_lives_and_is_shown() {
        use AgentState::{Idle, NeedsYou, Running};
        // (name, record running, tile running (a turn or active jobs), waiting, locked, state)
        let cases = [
            ("turn", true, true, false, false, Running),
            ("jobs", false, true, false, false, Running),
            ("waiting", false, false, true, false, NeedsYou),
            ("locked", false, false, false, true, NeedsYou),
            ("none", false, false, false, false, Idle),
        ];
        for remote in [false, true] {
            for tiled in [false, true] {
                for (name, record, tile, waiting, locked, want) in cases {
                    // A row listed only has what its record says: an agent with active jobs reports `running`.
                    let record = record || (!tiled && tile);
                    let mut roster = Roster::default();
                    if remote {
                        roster.remote.push(remote_row("x", record, waiting, locked));
                    } else {
                        let mut a = local("x", None, waiting, record);
                        a.locked = locked;
                        roster.local.push(a);
                    }
                    let mut shown = HashMap::new();
                    if tiled {
                        // A local tile is keyed by its agent's id, a remote one by the row that opened it.
                        let key = roster.remote.first().map_or_else(|| "x".to_string(), row_key);
                        shown.insert(
                            key,
                            Shown {
                                running: tile,
                                waiting: false,
                                waiting_since: None,
                                cost: 0.0,
                                title: None,
                                fresh: false,
                            },
                        );
                    }
                    let got = rows(&roster, |_| AgentStatus::default(), &shown, "/home/me", 0);
                    assert_eq!(got[0].state, want, "remote={remote} tiled={tiled} {name}");
                }
            }
        }
    }

    #[test]
    fn a_remote_row_is_listed_by_its_host_and_id_with_its_own_waiting() {
        let r = remote_row("r1", false, true, false);
        assert_eq!(remote_key(&r), ("far".to_string(), "r1".to_string()));
        let roster = Roster { remote: vec![r], ..Roster::default() };
        let got = rows(&roster, |_| AgentStatus::default(), &HashMap::new(), "/home/me", 0);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].key.as_str(), got[0].host.as_str(), got[0].attached.as_str()), ("far/r1", "far", "laptop"));
        assert_eq!((got[0].state, got[0].title.as_str()), (AgentState::NeedsYou, "Deploy"));
        assert!(!got[0].fresh, "a named agent is not waiting for a first message");

        let mut untitled = roster.remote[0].clone();
        untitled.title = None;
        let roster = Roster { remote: vec![untitled], ..Roster::default() };
        let tile = |title: Option<&str>, fresh| Shown {
            running: false,
            waiting: false,
            waiting_since: None,
            cost: 0.0,
            title: title.map(String::from),
            fresh,
        };
        let listed =
            |shown: HashMap<String, Shown>| rows(&roster, |_| AgentStatus::default(), &shown, "/home/me", 0).remove(0);
        let row = listed(HashMap::new());
        assert!(!row.fresh, "a source's untitled row may have a conversation: it is not called fresh");
        let row = listed(HashMap::from([("far/r1".to_string(), tile(None, true))]));
        assert!(row.fresh, "a tile that read an empty conversation says the agent waits for its first message");
        let row = listed(HashMap::from([("far/r1".to_string(), tile(None, false))]));
        assert!(!row.fresh, "a tile still reading is no evidence");
        let row = listed(HashMap::from([("far/r1".to_string(), tile(Some("hello there"), false))]));
        assert_eq!((row.fresh, row.title.as_str()), (false, "hello there"), "the tile's title names the row");
    }
}
