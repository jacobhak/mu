//! Simulated mu commands operate only on this workspace's in-memory projects.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::events::{
    ActionInput, ActionSpec, AgentEvent, Answer, AskOption, AskQuestion, Command, GitInfo, JobKind, QueueState,
    ReviewRequest, StatusSnapshot, SubagentState, SubagentStatus, Timing, decision_line,
};
use mu_base::message::{UserInput, now_ms};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, Grant, PermissionMode};
use mu_base::prlink::{LinkSource, PrLink, PrTarget};
use mu_base::tool::{BashMeta, FileMeta, ToolMeta, ToolOutput};
use mu_base::wire::{
    AgentLine, ClientLine, MIN_WIRE, Role, SNAPSHOT_PAGE, SnapshotPage, WIRE, WireCommand, WireEvent, compact_tools,
    event_line, from_line, to_line,
};
use mu_front::host::models::{MODEL_ROWS, SET_MODEL_EXCLUDED, SetModelExcluded};
use serde::Deserialize as _;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use super::host_settings::{Answered, Settings};
use super::{context_inspection, schedule, upload, work_inspection};

#[path = "plans.rs"]
mod plans;
#[path = "scroll_bench.rs"]
mod scroll_bench;
#[path = "session_move.rs"]
mod session_move;
#[path = "terminal.rs"]
mod terminal;

const HOME: &str = "/home/demo";
const INITIAL_SHA: &str = "b31c9de42b7a";
const LATEST_SHA: &str = "d94fc08a12e5";
const LATEST_TAG: &str = "mu-20261221-d94fc08a12e59b7c6413d282e56a9e9132b04f6c";
/// Above the base64 of the largest upload.
const MAX_LINE: usize = 8 << 20;
const MODELS: [(&str, &str); 2] = [("Sample", "demo/standard"), ("Sample Mini", "demo/mini")];
/// Further models the host lists, so a picker meets a catalogue longer than a screen.
const LAB_MODELS: usize = 58;

fn model_at(i: usize) -> (String, String) {
    match MODELS.get(i) {
        Some((name, id)) => ((*name).into(), (*id).into()),
        None => (format!("Lab {}", i - MODELS.len() + 1), format!("lab/model-{:02}", i - MODELS.len() + 1)),
    }
}

fn model_index(id: &str) -> Option<usize> {
    (0..MODELS.len() + LAB_MODELS).find(|i| model_at(*i).1 == id)
}
const NOTES: &str = "/home/demo/code/notes-ios";
const ORDERS: &str = "/home/demo/code/orders-api";
const DASH: &str = "/home/demo/code/dash-web";
const TOOLBOX: &str = "/home/demo/code/toolbox";
/// Time between the steps of a scripted turn; none in tests.
fn pace() -> Duration {
    static PACE: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *PACE.get_or_init(|| {
        if let Some(ms) = std::env::var("MU_DEMO_PACE_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            return Duration::from_millis(ms);
        }
        if cfg!(test) || std::env::var_os("XCTestConfigurationFilePath").is_some() {
            return Duration::ZERO;
        }
        Duration::from_millis(420)
    })
}

/// One demo host's state, shared by every connection to it.
#[derive(Clone)]
pub(super) struct Workspace(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    settings: Mutex<Settings>,
    tick: watch::Sender<u64>,
    push: Mutex<Broker>,
}

impl Workspace {
    /// The same host without its seeded sessions.
    pub(super) fn empty() -> Self {
        let workspace = Self::default();
        {
            let mut st = workspace.0.state.lock().unwrap_or_else(|e| e.into_inner());
            st.sessions.clear();
            st.ended.clear();
        }
        workspace
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(State::seeded()),
            settings: Mutex::default(),
            tick: watch::channel(0).0,
            push: Mutex::default(),
        }))
    }
}

/// Notification events the simulated broker resolves, for the simulator's tap journeys.
pub(super) const PUSH_EVENT_ORDERS: &str = "6c3a1e2b-0f4d-4a57-9b1e-3d2f7a8c5e10";
pub(super) const PUSH_EVENT_NOTES: &str = "7d4b2f3c-1a5e-4b68-8c2f-4e308b9d6f21";
/// Resolves only on its second ask, as a host that was briefly unreachable would.
pub(super) const PUSH_EVENT_FLAKY: &str = "8e5c3a4d-2b6f-4c79-9d30-5f419cae7032";
/// Names a session no agent is running.
pub(super) const PUSH_EVENT_GONE: &str = "9f6d4b5e-3c70-4d8a-8e41-60520dbf8143";

/// The in-memory push broker of the sample host: registrations, and which of them were revoked.
#[derive(Default)]
struct Broker {
    tokens: BTreeMap<String, String>,
    revoked: BTreeSet<String>,
    flaky_asked: bool,
}

impl Broker {
    fn handle(&mut self, request: &Value) -> Result<Value> {
        let text = |key: &str| request.get(key).and_then(Value::as_str).map(str::to_owned);
        let registration = text("registration").context("missing registration")?;
        match request.get("op").and_then(Value::as_str) {
            Some("enroll") => {
                let token = text("token").context("missing token")?;
                ensure!(!self.revoked.contains(&registration), "registration was revoked");
                self.tokens.insert(registration, token);
                Ok(json!({}))
            }
            Some("refresh") => {
                let token = text("token").context("missing token")?;
                let slot = self.tokens.get_mut(&registration).context("unknown registration")?;
                *slot = token;
                Ok(json!({}))
            }
            Some("remove") => {
                self.tokens.remove(&registration);
                self.revoked.insert(registration);
                Ok(json!({}))
            }
            Some("resolve") => {
                ensure!(self.tokens.contains_key(&registration), "unknown registration");
                let event = text("event").context("missing event")?;
                let session = match event.as_str() {
                    PUSH_EVENT_ORDERS => "orders-pagination",
                    PUSH_EVENT_NOTES => "notes-sync",
                    PUSH_EVENT_GONE => "finished-long-ago",
                    PUSH_EVENT_FLAKY => {
                        ensure!(std::mem::replace(&mut self.flaky_asked, true), "broker unreachable");
                        "orders-pagination"
                    }
                    _ => bail!("unknown event"),
                };
                Ok(json!({"source": "", "session": session}))
            }
            _ => bail!("unknown op"),
        }
    }
}

#[derive(Debug)]
struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the client went away")
    }
}

impl std::error::Error for Gone {}

struct Out(mpsc::Sender<String>);

impl Out {
    async fn line(&self, line: impl AsRef<str>) -> Result<()> {
        self.0.send(format!("{}\n", line.as_ref())).await.map_err(|_| Gone.into())
    }
}

struct Lines {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
}

impl Lines {
    async fn next(&mut self) -> Result<Option<String>> {
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Ok(Some(String::from_utf8_lossy(&line).trim_end().to_owned()));
            }
            ensure!(self.buf.len() <= MAX_LINE, "client line is too long");
            match self.rx.recv().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => return Ok(None),
            }
        }
    }
}

// ---------------------------------------------------------------- commands

enum Cmd {
    List { watch: bool, prs: bool },
    Host,
    Attach(String),
    Start(Option<String>),
    Act(&'static str, String),
    Restart(String),
    RestartStale,
    CheckUpdate,
    InstallUpdate,
    InstallRuntime(String),
    Push,
}

enum Tok {
    Word(String),
    And,
}

/// Splits what `ssh::quote` and `ssh::cd` write: bare words, single-quoted text, `'\''` and a standalone `&&`.
fn tokens(command: &str) -> Result<Vec<Tok>> {
    let (mut out, mut cur, mut open) = (Vec::new(), String::new(), false);
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                open = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => bail!("unterminated quote"),
                    }
                }
            }
            '\\' if chars.peek() == Some(&'\'') => {
                chars.next();
                cur.push('\'');
                open = true;
            }
            '&' => {
                ensure!(
                    !open && chars.next() == Some('&') && chars.peek().is_none_or(|c| c.is_whitespace()),
                    "unsupported syntax"
                );
                out.push(Tok::And);
            }
            c if c.is_whitespace() => {
                if open {
                    out.push(Tok::Word(std::mem::take(&mut cur)));
                    open = false;
                }
            }
            c if c.is_ascii_alphanumeric() || "-_./:=@~,+%".contains(c) => {
                cur.push(c);
                open = true;
            }
            c => bail!("unsupported character {c:?}"),
        }
    }
    if open {
        out.push(Tok::Word(cur));
    }
    Ok(out)
}

/// The directory a `cd` prefix names and the command after it.
fn parse(command: &str) -> Result<(Option<String>, Cmd)> {
    let (command, prs) = if let Some(command) = command.strip_prefix("env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 ") {
        (command, true)
    } else {
        (command.strip_prefix("env MU_MOBILE_ACTIVITY=1 ").unwrap_or(command), false)
    };
    let toks = tokens(command)?;
    let mut words: Vec<&str> = Vec::new();
    let mut cwd = None;
    let mut rest = &toks[..];
    if let Some(at) = toks.iter().position(|t| matches!(t, Tok::And)) {
        let head: Vec<&str> =
            toks[..at].iter().filter_map(|t| if let Tok::Word(w) = t { Some(w.as_str()) } else { None }).collect();
        let dir = match head.as_slice() {
            ["cd", "--", dir] => dir.to_string(),
            ["cd", "~"] => HOME.to_string(),
            ["cd", dir] if dir.starts_with("~/") => format!("{HOME}/{}", &dir[2..]),
            _ => bail!("unsupported command"),
        };
        ensure!(dir.starts_with('/') && !dir.split('/').any(|p| p == ".."), "unsupported directory");
        cwd = Some(dir.trim_end_matches('/').to_owned()).filter(|d| !d.is_empty());
        rest = &toks[at + 1..];
    }
    for t in rest {
        match t {
            Tok::Word(w) => words.push(w),
            Tok::And => bail!("unsupported command"),
        }
    }
    let ["mu", "--profile", "demo", args @ ..] = words.as_slice() else {
        bail!("only `mu --profile 'demo'` commands are available")
    };
    let cmd = match args {
        ["agent", "list", "--json", "--mobile"] => Cmd::List { watch: false, prs },
        ["agent", "list", "--json", "--mobile", "--watch-states"] => Cmd::List { watch: true, prs },
        ["host", "--stdio"] => Cmd::Host,
        ["attach", "--stdio", id] => Cmd::Attach((*id).into()),
        ["agent", "--detach", "--mobile", "--owner", "ios"] => Cmd::Start(None),
        ["agent", "--detach", "--mobile", "--owner", "ios", "--resume", path] => Cmd::Start(Some((*path).into())),
        ["agent", "stop", id] => Cmd::Act("stop", (*id).into()),
        ["agent", "cancel", id] => Cmd::Act("cancel", (*id).into()),
        ["agent", "restart", id, "--json", "--wait", n] if n.parse::<u32>().is_ok() => Cmd::Restart((*id).into()),
        ["agent", "restart", "--stale", "--wait", n, "--json"] if n.parse::<u32>().is_ok() => Cmd::RestartStale,
        ["update", "--check", "--json"] => Cmd::CheckUpdate,
        ["update"] => Cmd::InstallUpdate,
        ["update", "--runtime", name @ ("claude" | "codex" | "antigravity")] => Cmd::InstallRuntime((*name).into()),
        ["push"] => Cmd::Push,
        _ => bail!("unsupported command"),
    };
    Ok((cwd, cmd))
}

// ---------------------------------------------------------------- state

type Files = BTreeMap<String, File>;

struct File {
    /// The committed text; `None` for a file the agent created.
    base: Option<String>,
    text: String,
}

struct State {
    sessions: Vec<Session>,
    plans: plans::Sample,
    context: context_inspection::Sample,
    fork_sources: HashMap<String, Vec<Entry>>,
    ended: Vec<Ended>,
    files: Files,
    moves: session_move::Transfer,
    started: u32,
    build_sha: &'static str,
    updated_runtimes: HashSet<String>,
}

struct Ended {
    path: String,
    title: String,
    first_prompt: String,
    cwd: String,
    modified: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Topic {
    Sync,
    Orders,
    Dashboard,
    Docs,
    Open,
}

#[derive(Default)]
struct Facts {
    decision: Option<String>,
    tests: Option<bool>,
    notes: Vec<String>,
}

#[derive(Clone)]
struct Entry {
    line: String,
    /// The request this line offers; replayed only while it is pending.
    request: Option<u64>,
}

#[derive(Clone, Copy)]
enum Next {
    Strategy,
    Tests,
    Plan,
    ParkedPlan,
    Checklist,
    Terminal,
}

struct Pending {
    id: u64,
    next: Next,
    summary: String,
    approval: bool,
}

enum Reply {
    Pick(String, Option<String>),
    Free(String),
    Allow(bool),
    Cancel,
}

enum Work {
    Prompt(UserInput, u64),
    Steer(UserInput, u64),
    Resume(Next, Reply),
}

struct Controller {
    client: String,
    host: String,
    since: i64,
    conn: u64,
}

struct Session {
    id: String,
    title: String,
    cwd: String,
    branch: String,
    path: String,
    started: i64,
    modified: i64,
    process: u32,
    process_id: uuid::Uuid,
    build_sha: &'static str,
    topic: Topic,
    facts: Facts,
    model: usize,
    mode: Option<String>,
    thinking: String,
    permissions: PermissionMode,
    context_max: bool,
    log: Vec<Entry>,
    pending: Vec<Pending>,
    queue: VecDeque<Work>,
    queue_serial: u64,
    running: bool,
    turn_started_ms: Option<i64>,
    runner: bool,
    abort: bool,
    next_request: u64,
    controller: Option<Controller>,
    conn_seq: u64,
    receipted: HashSet<(String, u64)>,
    jobs: Vec<SubagentStatus>,
    tails: BTreeMap<String, String>,
    schedule: schedule::Schedule,
    work_inspection: work_inspection::WorkInspection,
    terminal: Option<terminal::Run>,
    todo: Value,
    replies: u64,
    tokens_in: u64,
    tokens_out: u64,
    cost: f64,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn ago(minutes: u64) -> SystemTime {
    SystemTime::now() - Duration::from_secs(minutes * 60)
}

fn clip(s: &str, n: usize) -> String {
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.chars().count() <= n { line.to_owned() } else { format!("{}…", line.chars().take(n).collect::<String>()) }
}

fn ev(e: AgentEvent) -> String {
    event_line(WireEvent::Event(e))
}

fn rel<'a>(cwd: &str, path: &'a str) -> &'a str {
    path.strip_prefix(cwd).map_or(path, |r| r.trim_start_matches('/'))
}

impl Session {
    fn new(id: &str, title: &str, cwd: &str, branch: &str, minutes: i64, topic: Topic) -> Self {
        let started = now() - minutes * 60;
        Self {
            id: id.into(),
            title: title.into(),
            cwd: cwd.into(),
            branch: branch.into(),
            path: format!("{HOME}/.mu/sessions/2026-12-16T09-00-00_{id}.jsonl"),
            started,
            modified: started,
            process: 1,
            process_id: uuid::Uuid::new_v4(),
            build_sha: INITIAL_SHA,
            topic,
            facts: Facts::default(),
            model: 0,
            mode: None,
            thinking: "medium".into(),
            permissions: PermissionMode::default(),
            context_max: false,
            log: Vec::new(),
            pending: Vec::new(),
            queue: VecDeque::new(),
            queue_serial: 0,
            running: false,
            turn_started_ms: None,
            runner: false,
            abort: false,
            next_request: 100,
            controller: None,
            conn_seq: 0,
            receipted: HashSet::new(),
            jobs: Vec::new(),
            tails: BTreeMap::new(),
            schedule: Default::default(),
            work_inspection: Default::default(),
            terminal: None,
            todo: json!([]),
            replies: 0,
            tokens_in: 0,
            tokens_out: 0,
            cost: 0.0,
        }
    }

    fn token(&self) -> String {
        format!("demo-{}-{}", self.process_id, self.process)
    }

    fn push_event(&mut self, e: AgentEvent) {
        self.log.push(Entry { line: ev(e), request: None });
    }

    fn notice(&mut self, text: &str) {
        self.push_event(AgentEvent::Notice(text.into()));
    }

    fn rewind_points(&self) -> Vec<(mu_base::events::RewindPoint, usize, Option<UserInput>)> {
        use mu_base::events::RewindPoint;

        let mut points = Vec::new();
        let mut text = String::new();
        for (i, entry) in self.log.iter().enumerate() {
            match from_line::<AgentLine>(&entry.line) {
                Ok(AgentLine::Event(WireEvent::Event(AgentEvent::UserPrompt { text: prompt, images, command }))) => {
                    let point = RewindPoint { id: format!("prompt-{i}"), text: prompt.clone(), reply: false };
                    points.push((point, i, Some(UserInput { text: prompt, images, command, ..Default::default() })));
                    text.clear();
                }
                Ok(AgentLine::Event(WireEvent::Event(AgentEvent::Text(chunk)))) => text.push_str(&chunk),
                Ok(AgentLine::Event(WireEvent::Event(AgentEvent::ToolStart { .. }))) => text.clear(),
                Ok(AgentLine::Event(WireEvent::Event(AgentEvent::TurnEnd { aborted }))) => {
                    if !aborted && !text.trim().is_empty() {
                        let point =
                            RewindPoint { id: format!("reply-{i}"), text: std::mem::take(&mut text), reply: true };
                        points.push((point, i + 1, None));
                    }
                    text.clear();
                }
                _ => {}
            }
        }
        if points.last().is_some_and(|(point, ..)| point.reply) {
            points.pop();
        }
        points
    }

    fn rewind(&mut self, id: &str) -> Option<(SnapshotPage, Option<UserInput>)> {
        let (_, end, draft) = self.rewind_points().into_iter().find(|(point, ..)| point.id == id)?;
        self.log.truncate(end);
        self.jobs.clear();
        self.tails.clear();
        self.todo = json!([]);
        let events = self
            .log
            .iter()
            .filter_map(|entry| match from_line::<AgentLine>(&entry.line).ok()? {
                AgentLine::Event(WireEvent::Event(event)) => Some(event),
                _ => None,
            })
            .collect();
        Some((SnapshotPage { blocks: vec![events], earlier: None, preview: None }, draft))
    }

    fn take_id(&mut self) -> u64 {
        self.next_request += 1;
        self.next_request
    }

    fn pr_links(&self) -> Vec<PrLink> {
        let link = |number, source, linked_at: &str| {
            let target = PrTarget { host: "github.com".into(), owner: "acme".into(), name: "orders".into(), number };
            target.link(source, linked_at.into())
        };
        match self.id.as_str() {
            "orders-pagination" => vec![link(318, LinkSource::Created, "2026-12-18T09:12:00.000Z")],
            "release-docs" => vec![
                link(318, LinkSource::Tool, "2026-12-18T10:00:00.000Z"),
                link(305, LinkSource::Created, "2026-12-19T14:00:00.000Z"),
            ],
            _ => Vec::new(),
        }
    }

    fn status(&self, files: &Files) -> StatusSnapshot {
        let (name, id) = model_at(self.model);
        let prefix = format!("{}/", self.cwd);
        let touched = files.iter().filter(|(p, f)| p.starts_with(&prefix) && f.text_differs());
        let dirty = touched.clone().filter(|(_, f)| f.base.is_some()).count() as u32;
        let untracked = touched.filter(|(_, f)| f.base.is_none()).count() as u32;
        StatusSnapshot {
            model_id: id,
            model_name: name,
            mode: self.mode.clone(),
            reasoning: true,
            thinking: self.thinking.clone(),
            permissions: self.permissions,
            title: Some(self.title.clone()).filter(|t| !t.is_empty()),
            session_path: Some(self.path.clone()),
            local_dir: Some(format!("{HOME}/.mu/local/{}", self.id)),
            context_tokens: Some(self.tokens_in.min(150_000)),
            context_window: self.context_window(),
            cost: self.cost,
            tokens_in: self.tokens_in,
            tokens_out: self.tokens_out,
            git: Some(GitInfo { branch: Some(self.branch.clone()), staged: 0, dirty, untracked, ahead: 0, behind: 0 }),
            pr_links: self.pr_links(),
            ..Default::default()
        }
    }

    fn context_window(&self) -> u32 {
        if self.context_max { 1_000_000 } else { 200_000 }
    }

    /// The lines that describe the agent's current state, by key: a connection resends the ones that changed.
    fn state_lines(&self, files: &Files) -> Vec<(String, String)> {
        let mut v = vec![("status".to_owned(), ev(AgentEvent::Status(self.status(files))))];
        v.push(("jobs".into(), ev(AgentEvent::Jobs(self.jobs.clone()))));
        v.push(("todo".into(), ev(AgentEvent::Todo(self.todo.clone()))));
        for (name, tail) in &self.tails {
            v.push((format!("out:{name}"), ev(AgentEvent::JobOutput { id: name.clone(), tail: tail.clone() })));
        }
        let mut queued = QueueState::default();
        for work in &self.queue {
            match work {
                Work::Prompt(t, _) => queued.follow_up.push(t.clone()),
                Work::Steer(t, _) => queued.steer.push(t.clone()),
                Work::Resume(..) => {}
            }
        }
        v.push(("queue".into(), ev(AgentEvent::Queue(queued))));
        v
    }

    fn cancel(&mut self) {
        terminal::interrupt(self);
        let ids: Vec<u64> = self.pending.iter().map(|p| p.id).collect();
        if ids.is_empty() && self.running && self.runner {
            self.abort = true;
        }
        for id in ids {
            self.resolve(id, Reply::Cancel, "demo", "cancelled".into());
        }
    }

    /// Records the answer to request `id`; the turn goes on from where it stopped.
    fn resolve(&mut self, id: u64, reply: Reply, by: &str, answer: String) -> bool {
        let Some(at) = self.pending.iter().position(|p| p.id == id) else { return false };
        let p = self.pending.remove(at);
        let answered = WireEvent::Answered { id, approval: p.approval, summary: p.summary, host: by.into(), answer };
        self.log.push(Entry { line: event_line(answered), request: None });
        self.queue.push_front(Work::Resume(p.next, reply));
        true
    }

    fn command(&mut self, cmd: Command) {
        self.queue_serial += 1;
        let serial = self.queue_serial;
        match cmd {
            Command::Prompt(i) | Command::FollowUp(i) => self.queue.push_back(Work::Prompt(i, serial)),
            Command::Steer(i) => {
                let at = self.queue.iter().position(|w| matches!(w, Work::Prompt(..))).unwrap_or(self.queue.len());
                self.queue.insert(at, Work::Steer(i, serial));
            }
            Command::Interrupt(i) => {
                self.cancel();
                self.queue.push_front(Work::Prompt(i, serial));
            }
            Command::Cancel | Command::Withdraw => self.cancel(),
            Command::Mode { name, prompt } => {
                if self.mode.as_deref() == Some(name.as_str()) && prompt.is_none() {
                    self.mode = None;
                } else {
                    self.mode = Some(name);
                    if let Some(p) = prompt {
                        self.queue.push_back(Work::Prompt(p.into(), serial));
                    }
                }
            }
            Command::ExitMode => self.mode = None,
            Command::SetModel(id) => match model_index(&id) {
                Some(i) => self.model = i,
                None => self.notice("That model is not part of the demo workspace."),
            },
            Command::SetThinking(level) => self.thinking = level.as_str().into(),
            Command::SetPermissionMode(mode) => {
                self.permissions = mode;
                self.push_event(AgentEvent::PermissionMode(mode));
                self.notice(&format!("permissions: {}", mode.as_str()));
            }
            Command::Rename(title) => self.title = title,
            Command::Bash { cmd, include } => {
                let output = if include { "include output" } else { "keep output out" };
                self.notice(&format!("Sample shell · {output}: {cmd}"));
            }
            Command::KillJobs(which) => {
                for job in self.jobs.iter_mut().filter(|j| j.state.is_active()) {
                    if which.as_ref().is_none_or(|w| *w == job.name) {
                        job.state = SubagentState::Failed;
                        job.ended = Some(SystemTime::now());
                        job.note = Some("killed".into());
                        job.ports.clear();
                        self.tails.remove(&job.name);
                    }
                }
            }
            Command::PopQueue => {
                let at = self
                    .queue
                    .iter()
                    .rposition(|w| matches!(w, Work::Steer(..)))
                    .or_else(|| self.queue.iter().rposition(|w| matches!(w, Work::Prompt(..))));
                if let Some(at) = at {
                    self.queue.remove(at);
                }
            }
            Command::SetCwd(path) => {
                let new = if path.is_absolute() { path } else { PathBuf::from(&self.cwd).join(path) };
                self.cwd = new.to_string_lossy().into_owned();
                self.push_event(AgentEvent::Cwd(new));
            }
            Command::RefreshStatus => self.notice("Status refreshed"),
            Command::ReloadConfig => self.notice("Configuration reloaded"),
            Command::SetContextLimit(max) => {
                self.context_max = max;
                let (window, id) = (self.context_window(), model_at(self.model).1);
                let limit = if max { "max" } else { "reset" };
                // Match the agent's default reserve for large windows.
                let threshold = window / 100 * 85;
                self.notice(&format!("Context limit for {id}: {limit} · {window} tokens · compact at {threshold}"));
            }
            Command::Compact(focus) => {
                self.push_event(AgentEvent::Compacting);
                self.notice(&format!("Context compacted{}", focus.map(|f| format!(": {f}")).unwrap_or_default()));
                self.push_event(AgentEvent::Compacted { before: self.tokens_in, after: self.tokens_in / 2 });
                self.tokens_in /= 2;
            }
            _ => self.notice("That command is not part of the demo workspace."),
        }
    }
}

impl File {
    fn text_differs(&self) -> bool {
        self.base.as_deref() != Some(self.text.as_str())
    }
}

impl State {
    fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    fn session_mut(&mut self, id: &str) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    fn put(&mut self, cwd: &str, rel: &str, text: &str) {
        self.files.insert(format!("{cwd}/{rel}"), File { base: Some(text.into()), text: text.into() });
    }

    /// A new, empty session; a directory without files gets a README so that it can be browsed.
    fn spawn(&mut self, cwd: &str) -> String {
        self.started += 1;
        let id = format!("new-{}", self.started);
        let known = self.files.keys().any(|p| p.starts_with(&format!("{cwd}/")));
        if !known && cwd != HOME {
            let name = cwd.rsplit('/').next().unwrap_or("project");
            self.put(cwd, "README.md", &format!("# {name}\n"));
        }
        let mut s = Session::new(&id, "", cwd, "main", 0, Topic::Open);
        s.build_sha = self.build_sha;
        self.sessions.push(s);
        id
    }

    fn revive(&mut self, path: &str) -> Result<String> {
        let id = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".jsonl");
        let id = id.rsplit_once('_').map_or(id, |(_, id)| id).to_owned();
        if self.session(&id).is_some() {
            return Ok(id);
        }
        let at = self.ended.iter().position(|e| e.path == path).context("no such session file")?;
        let e = self.ended.remove(at);
        let mut s = Session::new(&id, &e.title, &e.cwd, "main", 0, Topic::Open);
        s.path = e.path;
        s.build_sha = self.build_sha;
        if let Some(log) = self.fork_sources.remove(&s.path) {
            s.log = log;
            self.sessions.push(s);
            return Ok(id);
        }
        let steps = vec![
            Step::Prompt(e.first_prompt.into()),
            Step::Start,
            Step::Text(format!(
                "{} Picking up where we stopped: the work is committed and nothing is pending.",
                e.title
            )),
            Step::End { aborted: false },
        ];
        for step in steps {
            apply(&mut s, &mut self.files, step);
        }
        self.sessions.push(s);
        Ok(id)
    }

    fn seeded() -> Self {
        let mut st = Self {
            sessions: Vec::new(),
            plans: Default::default(),
            context: Default::default(),
            fork_sources: HashMap::new(),
            ended: Vec::new(),
            files: Files::new(),
            moves: Default::default(),
            started: 0,
            build_sha: INITIAL_SHA,
            updated_runtimes: HashSet::new(),
        };
        for (cwd, rel, text) in project_files() {
            st.put(cwd, rel, text);
        }
        for (mut s, steps) in [
            sync_session(),
            orders_session(),
            dash_session(),
            docs_session(),
            history_session(),
            jobs_session(),
            work_inspection_session(),
        ] {
            for step in steps {
                apply(&mut s, &mut st.files, step);
            }
            st.sessions.push(s);
        }
        if scroll_bench::enabled() {
            let (mut s, steps) = scroll_bench::session();
            for step in steps {
                apply(&mut s, &mut st.files, step);
            }
            st.sessions.push(s);
        }
        let ended = |dir: &str, hours: i64, id: &str, title: &str, prompt: &str| Ended {
            path: format!("{HOME}/.mu/sessions/2026-12-1{}T10-00-00_{id}.jsonl", 6 - hours.min(5)),
            title: title.into(),
            first_prompt: prompt.into(),
            cwd: dir.into(),
            modified: now() - hours * 3600,
        };
        st.ended = vec![
            ended(
                NOTES,
                30,
                "a41c9e",
                "Rename Note.modified to updatedAt",
                "Rename Note.modified to updatedAt everywhere.",
            ),
            ended(
                NOTES,
                75,
                "b72d03",
                "Fix crash when deleting the last note",
                "The app crashes when I delete the last note.",
            ),
            ended(ORDERS, 52, "c19f7a", "Add request-id middleware", "Add a request-id middleware and log it."),
            ended(DASH, 28, "d03e58", "Fix chart tooltip clipping on iPad", "Chart tooltips get clipped on iPad."),
            ended(TOOLBOX, 100, "e66b14", "Bump dependencies", "Bump the dependencies and fix what breaks."),
        ];
        st.ended.extend(archive_fixture());
        st
    }
}

fn archive_fixture() -> impl Iterator<Item = Ended> {
    let entry = |id: &str, title: &str, modified| Ended {
        path: format!("{HOME}/.mu/sessions/archive/2026-09-01T10-00-00_{id}.jsonl"),
        title: title.into(),
        first_prompt: title.into(),
        cwd: format!("{HOME}/work/ArchiveLab"),
        modified,
    };
    let base = now() - 90 * 24 * 3600;
    (1..=104)
        .map(move |n| entry(&format!("archive-check-{n:03}"), &format!("Ledger check {n}"), base + n))
        .chain(std::iter::once(entry("archive-ledger-v1", "Reconcile the archived ledger", base)))
}

fn archive_reply(st: &State, args: &Value) -> Result<Value, String> {
    use mu_front::host::sessions::archive_page;

    let args = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
    let rows: BTreeMap<_, _> = st
        .ended
        .iter()
        .map(|r| (r.path.as_str(), (r.modified, &r.title, &r.cwd)))
        .chain(st.sessions.iter().map(|r| (r.path.as_str(), (r.started, &r.title, &r.cwd))))
        .collect();
    let candidates = rows
        .iter()
        .map(|(&path, &(modified, _, _))| (UNIX_EPOCH + Duration::from_secs(modified as u64), path.to_owned()))
        .collect();
    let page =
        archive_page(args, candidates, |path| rows.get(path).map(|&(_, title, cwd)| (title.clone(), cwd.clone())))?;
    serde_json::to_value(page).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- scripted turns

enum Step {
    Prompt(UserInput),
    Start,
    Text(String),
    TextDelta(String),
    BlockEnd,
    Thinking(String),
    Tool { name: &'static str, args: Value, out: String, error: bool },
    Present,
    Read(&'static str),
    Write { path: &'static str, text: String },
    Replace { path: &'static str, from: &'static str, to: String },
    Ask { next: Next, summary: String, question: AskQuestion },
    AskMany { next: Next, summary: String, questions: Vec<AskQuestion> },
    Approve { next: Next, request: ApprovalRequest },
    Review { next: Next, request: ReviewRequest },
    Terminal,
    Job(SubagentStatus),
    Tail(String, String),
    Todo(Value),
    Usage { input: u64, output: u64 },
    Decide(String),
    Notes(String),
    Tested(bool),
    End { aborted: bool },
}

fn tool(name: &'static str, args: Value, out: &str) -> Step {
    Step::Tool { name, args, out: out.into(), error: false }
}

fn apply(s: &mut Session, files: &mut Files, step: Step) {
    match step {
        Step::Prompt(input) => {
            if s.title.is_empty() {
                s.title = clip(&input.text, 60);
            }
            s.push_event(AgentEvent::prompt_of(&input));
        }
        Step::Start => {
            s.running = true;
            s.push_event(AgentEvent::TurnStart);
            let started_ms = now_ms() - 90_000;
            s.turn_started_ms = Some(started_ms);
            s.push_event(AgentEvent::Timing(Timing::Turn { started_ms, duration_ms: None }));
        }
        Step::Text(text) => {
            for chunk in chunks(&text) {
                s.push_event(AgentEvent::Text(chunk));
            }
            s.push_event(AgentEvent::BlockEnd);
        }
        Step::TextDelta(chunk) => s.push_event(AgentEvent::Text(chunk)),
        Step::BlockEnd => s.push_event(AgentEvent::BlockEnd),
        Step::Thinking(text) => s.push_event(AgentEvent::Thinking(text)),
        Step::Tool { name, args, out, error } => run_tool(s, name, args, out, error),
        Step::Read(path) => {
            let text = files[&format!("{}/{path}", s.cwd)].text.clone();
            run_tool(s, "read", json!({"path": path}), text, false);
        }
        Step::Write { path, text } => {
            let abs = format!("{}/{path}", s.cwd);
            let name = if files.contains_key(&abs) { "edit" } else { "write" };
            let diff = unified(files.get(&abs).map_or("", |f| f.text.as_str()), &text).0;
            match files.get_mut(&abs) {
                Some(f) => f.text = text,
                None => {
                    files.insert(abs, File { base: None, text });
                }
            }
            run_tool(s, name, json!({"path": path}), diff, false);
        }
        Step::Replace { path, from, to } => {
            let mut diff = String::new();
            if let Some(f) = files.get_mut(&format!("{}/{path}", s.cwd)) {
                let next = f.text.replacen(from, &to, 1);
                diff = unified(&f.text, &next).0;
                f.text = next;
            }
            run_tool(s, "edit", json!({"path": path}), diff, false);
        }
        Step::Present => {
            let id = format!("call-{}", s.log.len());
            s.push_event(AgentEvent::ToolStart {
                id: id.clone(),
                name: "present".into(),
                args: json!({}),
                builtin: true,
            });
            let mut output = ToolOutput::ok("Three items shown to the user");
            output.details = Some(super::presentations::record().details());
            s.push_event(AgentEvent::ToolEnd { id: id.clone(), name: "present".into(), output });
            s.push_event(AgentEvent::Timing(Timing::Tool { id, started_ms: now_ms() - 1500, duration_ms: Some(1500) }));
        }
        Step::Ask { next, summary, question } => {
            let id = s.take_id();
            let line = event_line(WireEvent::Ask { id, questions: vec![question] });
            s.log.push(Entry { line, request: Some(id) });
            s.pending.push(Pending { id, next, summary, approval: false });
        }
        Step::AskMany { next, summary, questions } => {
            let id = s.take_id();
            let line = event_line(WireEvent::Ask { id, questions });
            s.log.push(Entry { line, request: Some(id) });
            s.pending.push(Pending { id, next, summary, approval: false });
        }
        Step::Approve { next, request } => {
            let (id, summary) = (s.take_id(), request.title.clone());
            s.log.push(Entry { line: event_line(WireEvent::Approve { id, request }), request: Some(id) });
            s.pending.push(Pending { id, next, summary, approval: true });
        }
        Step::Review { next, request } => {
            let (id, summary) = (s.take_id(), request.title.clone());
            s.log.push(Entry { line: event_line(WireEvent::Review { id, request }), request: Some(id) });
            s.pending.push(Pending { id, next, summary, approval: false });
        }
        Step::Terminal => terminal::start(s),
        Step::Job(job) => {
            s.jobs.retain(|j| j.name != job.name);
            s.jobs.push(job);
        }
        Step::Tail(name, tail) => {
            s.tails.insert(name, tail);
        }
        Step::Todo(todo) => {
            s.todo = todo.clone();
            s.push_event(AgentEvent::Todo(todo));
        }
        Step::Usage { input, output } => {
            s.replies += 1;
            s.tokens_in += input;
            s.tokens_out += output;
            let price = [(3.0, 15.0), (1.0, 5.0)][s.model.min(1)];
            s.cost += (input as f64 * price.0 + output as f64 * price.1) / 1e6;
        }
        Step::Decide(d) => s.facts.decision = Some(d),
        Step::Notes(note) => s.facts.notes.push(note),
        Step::Tested(ok) => s.facts.tests = Some(ok),
        Step::End { aborted } => {
            s.running = false;
            if let Some(started_ms) = s.turn_started_ms.take() {
                let duration_ms = Some((now_ms() - started_ms).max(0) as u64);
                s.push_event(AgentEvent::Timing(Timing::Turn { started_ms, duration_ms }));
            }
            s.push_event(AgentEvent::TurnEnd { aborted });
        }
    }
}

fn run_tool(s: &mut Session, name: &str, args: Value, text: String, is_error: bool) {
    let id = format!("call-{}", s.log.len());
    let meta = match name {
        "bash" if args["async"] == true => {
            Some(ToolMeta::Bash(BashMeta { background: Some("bg_3".into()), ..Default::default() }))
        }
        "read" | "write" | "edit" => Some(ToolMeta::File(FileMeta {
            path: args["path"].as_str().unwrap_or_default().into(),
            lines: (name == "read").then(|| text.lines().count()),
            ..Default::default()
        })),
        _ => None,
    };
    s.push_event(AgentEvent::ToolStart { id: id.clone(), name: name.into(), args, builtin: true });
    let output = ToolOutput { is_error, meta, ..ToolOutput::ok(text) };
    s.push_event(AgentEvent::ToolEnd { id: id.clone(), name: name.into(), output });
    s.push_event(AgentEvent::Timing(Timing::Tool { id, started_ms: now_ms() - 4200, duration_ms: Some(4200) }));
}

/// Text in pieces of a few words, as a model streams it.
fn chunks(text: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    for word in text.split_inclusive(' ') {
        if out.last().is_some_and(|c| c.len() > 32) {
            out.push(String::new());
        }
        if let Some(c) = out.last_mut() {
            c.push_str(word);
        }
    }
    out
}

impl Step {
    /// How long the step takes, in sixths of the pace.
    fn weight(&self) -> u32 {
        match self {
            Step::Text(_) => 3,
            Step::Prompt(_)
            | Step::TextDelta(_)
            | Step::BlockEnd
            | Step::Usage { .. }
            | Step::Tail(..)
            | Step::Todo(_)
            | Step::Decide(_)
            | Step::Tested(_)
            | Step::Notes(_) => 1,
            _ => 6,
        }
    }
}

fn plan(s: &Session, files: &Files, work: Work) -> Vec<Step> {
    match work {
        Work::Prompt(input, _) | Work::Steer(input, _) => {
            let waiting = !s.pending.is_empty();
            let body = if input.text == SHELL_SAMPLE {
                let full_paste = input.pasted.as_slice() == std::slice::from_ref(&(0..SHELL_SAMPLE.len()));
                let message = if full_paste {
                    "The pasted example arrived as a message."
                } else {
                    "The example arrived without paste information."
                };
                vec![Step::Text(message.into())]
            } else {
                answer(s, files, &input.text, waiting)
            };
            let mut v = vec![Step::Prompt(input)];
            if !waiting {
                v.push(Step::Start);
            }
            let open = matches!(
                body.last(),
                Some(
                    Step::Ask { .. }
                        | Step::AskMany { .. }
                        | Step::Approve { .. }
                        | Step::Review { .. }
                        | Step::Terminal
                )
            );
            v.extend(body);
            if !waiting && !open {
                v.push(Step::End { aborted: false });
            }
            v
        }
        Work::Resume(_, Reply::Cancel) => {
            vec![
                Step::Text("Stopped here. Nothing more was changed; ask again whenever you want to continue.".into()),
                Step::End { aborted: false },
            ]
        }
        Work::Resume(Next::Strategy, reply) => strategy_steps(reply),
        Work::Resume(Next::Tests, reply) => tests_steps(s, reply),
        Work::Resume(Next::Plan, reply) => plan_steps(s, reply),
        Work::Resume(Next::ParkedPlan, _) => Vec::new(),
        Work::Resume(Next::Terminal, reply) => terminal::finished(reply),
        Work::Resume(Next::Checklist, reply) => {
            let answers = match reply {
                Reply::Free(text) => text,
                _ => String::new(),
            };
            vec![Step::Text(format!("Release checklist recorded: {answers}.")), Step::End { aborted: false }]
        }
    }
}

fn has(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

/// A reply from what the session knows; the prompt picks the subject, not the order of the conversation.
fn answer(s: &Session, files: &Files, prompt: &str, waiting: bool) -> Vec<Step> {
    let t = prompt.to_lowercase();
    let say = |text: String| vec![Step::Text(text)];
    if t == "stream bench" {
        return scroll_bench::stream_steps();
    }
    if t == "show a release note example" {
        return say(RICH_SAMPLE.into());
    }
    if t == "show a literal shell example" {
        return say(SHELL_SAMPLE.into());
    }
    if s.topic == Topic::Docs && t.trim() == "render latency artifacts" {
        let mut steps = vec![
            tool("grep", json!({"pattern":"p95"}), "bench.log:51"),
            tool("bash", json!({"command":"wc -l bench.log"}), "6 bench.log"),
        ];
        steps.extend(super::presentations::chart_calls().into_iter().map(|args| tool("chart", args, "Chart shown")));
        steps.push(Step::Present);
        return steps;
    }
    if terminal::wants(&t) && !waiting {
        return vec![
            Step::Text("I'll run the installer in a terminal; it asks before it changes anything.".into()),
            Step::Terminal,
        ];
    }
    let changed = changes(files, &s.cwd);
    if has(&t, &["usage", "cost", "token", "spend", "spent"]) {
        return say(format!(
            "This session has {} replies: {} tokens in, {} out, about ${:.2} so far.",
            s.replies, s.tokens_in, s.tokens_out, s.cost
        ));
    }
    if has(&t, &["job", "server", "background", "port"]) {
        let rows: Vec<String> = s
            .jobs
            .iter()
            .map(|j| match (j.state.is_active(), j.ports.first()) {
                (true, Some(p)) => format!("{} is running on port {p}", j.name),
                (true, None) => format!("{} is running", j.name),
                _ => format!("{} finished ({})", j.name, j.note.as_deref().unwrap_or("done")),
            })
            .collect();
        return say(if rows.is_empty() {
            "No background jobs in this session.".into()
        } else {
            format!("{}.", rows.join("; "))
        });
    }
    if has(&t, &["test", "verify", "check", "run "]) {
        let Some(cmd) = test_command(s.topic) else {
            return say("This sample has no test command. Try the pagination agent to review a test run.".into());
        };
        return match s.facts.tests {
            Some(ok) => say(format!("`{cmd}` already ran: {}.", if ok { "all green" } else { "one failure" })),
            None if waiting => say("I'm waiting on your answer above before running anything else.".into()),
            None => vec![
                Step::Text("I'll run the tests; that needs your approval.".into()),
                Step::Approve { next: Next::Tests, request: tests_request(&s.cwd, cmd) },
            ],
        };
    }
    if has(&t, &["diff", "change", "modified", "edited", "what did you"]) {
        return say(changes_line(&changed));
    }
    if t.contains("code sample") {
        return say(CODE_SAMPLE.into());
    }
    if has(&t, &["file", "show", "open", "read", "look"]) {
        let named = files.keys().find(|p| {
            p.strip_prefix(&format!("{}/", s.cwd))
                .is_some_and(|r| t.contains(&r.rsplit('/').next().unwrap_or(r).to_lowercase()))
        });
        let pick =
            named.or_else(|| files.keys().find(|p| changed.iter().any(|c| format!("{}/{}", s.cwd, c.path) == **p)));
        let Some(path) = pick.or_else(|| files.keys().find(|p| p.starts_with(&format!("{}/", s.cwd)))) else {
            return say("There are no files in this directory yet.".into());
        };
        let head: Vec<&str> = files[path].text.lines().take(12).collect();
        let name = rel(&s.cwd, path).to_owned();
        return vec![
            tool("read", json!({"path": name}), &head.join("\n")),
            Step::Text(format!("That's the top of {name}; the file has {} lines.", files[path].text.lines().count())),
        ];
    }
    if s.topic == Topic::Sync && s.facts.decision.is_none() && has(&t, &["conflict", "sync", "resolve", "strategy"]) {
        return if waiting {
            say("The question about conflict handling is still open above; answer it and I'll write the code.".into())
        } else {
            vec![Step::Text("The decision is still open.".into()), strategy_ask()]
        };
    }
    if s.topic == Topic::Dashboard && s.facts.decision.is_none() && has(&t, &["plan", "dark", "theme"]) {
        return if waiting {
            say("The plan is still waiting for your review above.".into())
        } else {
            vec![Step::Text("Here is the plan again.".into()), plan_review(&s.facts.notes)]
        };
    }
    if s.topic == Topic::Docs && has(&t, &["checklist", "questions"]) {
        return if waiting {
            say("The release checklist is still open above.".into())
        } else {
            vec![Step::Text("Three things decide how I cut this release.".into()), checklist_ask()]
        };
    }
    if has(&t, &["status", "progress", "summar", "where", "state", "going"]) {
        return say(format!("{} {}", status_text(s), changes_line(&changed)));
    }
    if has(&t, &["help", "what can"]) {
        return say("Ask me about the status, the diff, the tests, background jobs, usage, or a file. Questions and approvals can be answered in any order.".into());
    }
    say(format!(
        "Noted: “{}”. In this demo workspace I answer from the session's recorded state; try the status, the diff, tests, jobs or usage.",
        clip(prompt, 80)
    ))
}

fn status_text(s: &Session) -> String {
    match (s.topic, &s.facts.decision, s.facts.tests) {
        (Topic::Sync, None, _) => {
            "Conflicts are detected on push; I'm waiting on your decision about how they resolve.".into()
        }
        (Topic::Sync, Some(d), _) => format!("Conflict handling is implemented as “{d}”."),
        (Topic::Orders, _, Some(true)) => "Pagination is in and its tests pass.".into(),
        (Topic::Orders, _, Some(false)) => "Pagination is in but a test fails.".into(),
        (Topic::Orders, _, None) => "Pagination is written; its tests have not run yet.".into(),
        (Topic::Dashboard, None, _) => "The dark mode plan is waiting for your review; no files are touched.".into(),
        (Topic::Dashboard, Some(d), _) => format!("The dark mode plan was {d}."),
        (Topic::Docs, ..) => "RELEASING.md is written and linked from the README.".into(),
        (Topic::Open, ..) => "Nothing has been done in this session yet.".into(),
    }
}

fn changes_line(changed: &[Change]) -> String {
    if changed.is_empty() {
        return "No files have changed yet.".into();
    }
    let (plus, minus) = changed.iter().fold((0, 0), |a, c| (a.0 + c.plus, a.1 + c.minus));
    let names: Vec<&str> = changed.iter().map(|c| c.path.as_str()).collect();
    format!(
        "{} file{} changed (+{plus} −{minus}): {}.",
        changed.len(),
        if changed.len() == 1 { "" } else { "s" },
        names.join(", ")
    )
}

fn test_command(topic: Topic) -> Option<&'static str> {
    match topic {
        Topic::Sync => Some("swift test --filter SyncTests"),
        Topic::Orders => Some("cargo test --test pagination"),
        Topic::Dashboard => Some("npm test -- --run"),
        Topic::Docs => Some("shellcheck scripts/release.sh"),
        Topic::Open => None,
    }
}

fn tests_request(cwd: &str, cmd: &str) -> ApprovalRequest {
    ApprovalRequest {
        tool: "bash".into(),
        call_id: "call-tests".into(),
        title: format!("bash: {cmd}"),
        reason: format!("Run the project's tests in {cwd}. In the demo workspace the result is scripted."),
        body: cmd.into(),
        from: None,
        grant: Some(Grant { tool: "bash".into(), patterns: vec![cmd.into()], wider: Vec::new() }),
        models: Vec::new(),
        secret: None,
    }
}

fn tests_steps(s: &Session, reply: Reply) -> Vec<Step> {
    let Reply::Allow(true) = reply else {
        return vec![
            Step::Text("Understood, I won't run it. The change is in place but unverified.".into()),
            Step::End { aborted: false },
        ];
    };
    let cmd = test_command(s.topic).unwrap_or("true");
    let (out, pass) = match (s.topic, s.facts.decision.is_some()) {
        (Topic::Sync, false) => (
            "Test Suite 'SyncTests' failed.\nSyncEngineTests.testFlushPushesQueuedNotes: error: no conflict strategy chosen yet\n     Executed 6 tests, with 1 failure in 0.381 seconds",
            false,
        ),
        (Topic::Sync, true) => {
            ("Test Suite 'SyncTests' passed.\n     Executed 7 tests, with 0 failures in 0.412 seconds", true)
        }
        (Topic::Orders, _) => (
            "running 2 tests\ntest first_page_is_newest_first_and_points_at_the_next ... ok\ntest last_page_has_no_cursor ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored",
            true,
        ),
        (Topic::Dashboard, _) => {
            (" ✓ src/theme.test.ts (3 tests)\n Test Files  1 passed (1)\n      Tests  3 passed (3)", true)
        }
        _ => ("no issues found", true),
    };
    let mut v = vec![
        Step::Tool { name: "bash", args: json!({"command": cmd}), out: out.into(), error: !pass },
        Step::Tested(pass),
        Step::Usage { input: 6200, output: 420 },
    ];
    if !pass {
        v.push(Step::Text(
            "One failure, expected until the conflict strategy is chosen: the engine has no resolver to call yet."
                .into(),
        ));
    } else if s.topic == Topic::Orders {
        v.push(Step::Replace {
            path: "README.md",
            from: "- `GET /orders` — list orders, newest first",
            to: "- `GET /orders?after=<id>&limit=<n>` — one page of orders, newest first; `next` is the `after` value for the following page (25 per page, at most 100)".into(),
        });
        v.push(Step::Text("Both tests pass. I documented the new parameters in the README.".into()));
    } else {
        v.push(Step::Text("All green.".into()));
    }
    v.push(Step::End { aborted: false });
    v
}

// ---------------------------------------------------------------- the question: conflict handling

const STRATEGIES: [(&str, &str, &str); 3] = [
    ("Last writer wins", "LastWriterWins", "Discard the older edit."),
    ("Keep both copies", "KeepBoth", "Save the local edit as a separate note."),
    ("Merge by paragraph", "ParagraphMerge", "Append new paragraphs to the server copy."),
];

fn checklist_ask() -> Step {
    let question =
        |header: &str, context: Option<&str>, text: &str, multi: bool, skippable: bool, options: &[(&str, &str)]| {
            AskQuestion {
                question: text.into(),
                header: Some(header.into()),
                context: context.map(str::to_owned),
                options: options
                    .iter()
                    .map(|(label, why)| AskOption {
                        label: (*label).into(),
                        description: Some((*why).into()),
                        preview: None,
                        kind: None,
                        artifact: None,
                    })
                    .collect(),
                multi,
                recommended: None,
                confirm: false,
                skippable,
            }
        };
    Step::AskMany {
        next: Next::Checklist,
        summary: "Release checklist".into(),
        questions: vec![
            question(
                "Channel",
                Some("Review the [release notes](https://example.com/releases) before picking a rollout ring."),
                "Which channel does this release go to?",
                false,
                false,
                &[("Stable", "Everyone gets it."), ("Beta", "Opt-in testers only.")],
            ),
            question(
                "Checks",
                Some("Required gates run in CI before the tag is published."),
                "Which checks must pass first?",
                true,
                false,
                &[
                    ("Unit tests", "The fast suite."),
                    ("Shellcheck", "Lint every script."),
                    ("Docs build", "Render the release notes."),
                ],
            ),
            question(
                "Sign-off",
                Some("Leave a reviewer name if the release notes need a second pair of eyes."),
                "Who signs off the release notes?",
                false,
                true,
                &[],
            ),
        ],
    }
}

fn strategy_ask() -> Step {
    let option = |(label, _, why): &(&str, &str, &str)| AskOption {
        label: (*label).into(),
        description: Some((*why).into()),
        preview: None,
        kind: None,
        artifact: None,
    };
    Step::Ask {
        next: Next::Strategy,
        summary: "Conflict handling".into(),
        question: AskQuestion {
            question: "Two devices edited the same note offline. What should sync keep?".into(),
            header: Some("Conflict handling".into()),
            context: None,
            options: STRATEGIES.iter().map(option).collect(),
            multi: false,
            recommended: Some(2),
            confirm: false,
            skippable: true,
        },
    }
}

fn strategy_steps(reply: Reply) -> Vec<Step> {
    let (typed, note) = match reply {
        Reply::Pick(label, note) => (label, note),
        Reply::Free(text) => (text.clone(), Some(text)),
        _ => (String::new(), None),
    };
    let lower = typed.to_lowercase();
    let at = if has(&lower, &["last", "newest", "wins"]) {
        0
    } else if has(&lower, &["both", "copy", "copies", "keep"]) {
        1
    } else {
        2
    };
    let (label, name, _) = STRATEGIES[at];
    let (code, test) = match at {
        0 => (
            "    public func resolve(_ local: Note, _ remote: Note) -> [Note] {\n        [local.modified >= remote.modified ? local : remote]\n    }",
            "    func testNewerEditWins() {\n        let older = Note.sample\n        var newer = older\n        newer.body = \"edited later\"\n        newer.modified = older.modified.addingTimeInterval(60)\n        XCTAssertEqual(LastWriterWins().resolve(older, newer), [newer])\n    }",
        ),
        1 => (
            "    public func resolve(_ local: Note, _ remote: Note) -> [Note] {\n        let copy = Note(id: UUID(), title: local.title + \" (conflicted copy)\", body: local.body, modified: local.modified, version: 0)\n        return [remote, copy]\n    }",
            "    func testBothVersionsSurvive() {\n        var edited = Note.sample\n        edited.body = \"edited offline\"\n        let result = KeepBoth().resolve(edited, Note.sample)\n        XCTAssertEqual(result.count, 2)\n        XCTAssertTrue(result[1].title.hasSuffix(\"(conflicted copy)\"))\n    }",
        ),
        _ => (
            "    public func resolve(_ local: Note, _ remote: Note) -> [Note] {\n        var merged = remote\n        let known = Set(remote.body.components(separatedBy: \"\\n\\n\"))\n        let added = local.body.components(separatedBy: \"\\n\\n\").filter { !known.contains($0) }\n        merged.body = ([remote.body] + added).joined(separator: \"\\n\\n\")\n        merged.modified = max(local.modified, remote.modified)\n        return [merged]\n    }",
            "    func testParagraphsFromBothSidesAreKept() {\n        var local = Note.sample\n        local.body = \"shared\\n\\nonly here\"\n        var remote = Note.sample\n        remote.body = \"shared\\n\\nonly there\"\n        let merged = ParagraphMerge().resolve(local, remote)\n        XCTAssertEqual(merged.map(\\.body), [\"shared\\n\\nonly there\\n\\nonly here\"])\n    }",
        ),
    };
    let mut intro = format!("Going with “{label}”.");
    if let Some(n) = note.filter(|n| *n != typed) {
        intro.push_str(&format!(" Noted: {n}."));
    }
    vec![
        Step::Text(intro),
        Step::Write {
            path: "Sources/Sync/ConflictResolver.swift",
            text: format!(
                "{RESOLVER_PROTOCOL}\npublic struct {name}: ConflictResolver {{\n    public init() {{}}\n\n{code}\n}}\n"
            ),
        },
        Step::Replace {
            path: "Tests/SyncTests/SyncEngineTests.swift",
            from: "SyncEngine(server: server)",
            to: format!("SyncEngine(server: server, resolver: {name}())"),
        },
        Step::Write {
            path: "Tests/SyncTests/ConflictResolverTests.swift",
            text: format!(
                "import XCTest\n@testable import Sync\n\nfinal class ConflictResolverTests: XCTestCase {{\n{test}\n}}\n"
            ),
        },
        Step::Usage { input: 9800, output: 1400 },
        Step::Decide(label.into()),
        Step::Text(format!(
            "`{name}` is wired into the engine and covered by a test. Say “run the tests” when you want them run."
        )),
        Step::End { aborted: false },
    ]
}

// ---------------------------------------------------------------- the plan review

fn plan_review(notes: &[String]) -> Step {
    let mut content = String::from(
        "# Dark mode for the dashboard\n\n## Approach\n1. Move the colours in `src/theme.css` to custom properties and add a dark palette.\n2. Add a `useTheme` hook that follows the system setting and remembers an override.\n3. Add a toggle to the header.\n\n## Not included\n- Per-chart palettes (tracked separately).\n\n## Verification\n- Screenshot both themes at 390 and 1280 px.\n",
    );
    if !notes.is_empty() {
        content.push_str("\n## Your notes\n");
        for n in notes {
            content.push_str(&format!("- {n}\n"));
        }
    }
    let action = |id: &str, label: &str, input, approves| ActionSpec {
        id: id.into(),
        label: label.into(),
        disabled: false,
        input,
        keeps_context: true,
        approves,
    };
    Step::Review {
        next: Next::Plan,
        request: ReviewRequest {
            header: "Plan review".into(),
            title: "Dark mode".into(),
            uri: None,
            file: None,
            content,
            note: Some("Nothing is changed until you approve.".into()),
            actions: vec![
                action("approve", "Approve and implement", ActionInput::None, true),
                action("revise", "Revise the plan", ActionInput::Required, false),
                action("park", "Save for later", ActionInput::None, false),
            ],
            default: 0,
            models: false,
            cancel_turn: false,
            cancel_notice: String::new(),
        },
    }
}

fn plan_steps(s: &Session, reply: Reply) -> Vec<Step> {
    match reply {
        Reply::Pick(id, note) if id == "approve" => {
            let _ = note;
            vec![
                Step::Text("Approved. Starting with the palette.".into()),
                Step::Replace {
                    path: "src/theme.css",
                    from: ":root {\n  --bg: #ffffff;\n  --fg: #1c1c1e;\n  --accent: #0a84ff;\n}",
                    to: ":root {\n  --bg: #ffffff;\n  --fg: #1c1c1e;\n  --accent: #0a84ff;\n}\n\n:root[data-theme=\"dark\"] {\n  --bg: #0b0b0c;\n  --fg: #f2f2f7;\n  --accent: #64b5ff;\n}".into(),
                },
                Step::Write {
                    path: "src/useTheme.ts",
                    text: "import { useEffect, useState } from \"react\";\n\ntype Theme = \"light\" | \"dark\";\n\nconst system = (): Theme =>\n  window.matchMedia(\"(prefers-color-scheme: dark)\").matches ? \"dark\" : \"light\";\n\nexport function useTheme(): [Theme, () => void] {\n  const [theme, setTheme] = useState<Theme>(\n    () => (localStorage.getItem(\"theme\") as Theme | null) ?? system(),\n  );\n  useEffect(() => localStorage.setItem(\"theme\", theme), [theme]);\n  return [theme, () => setTheme(theme === \"dark\" ? \"light\" : \"dark\")];\n}\n".into(),
                },
                Step::Replace { path: "src/App.tsx", from: "import { Charts } from \"./Charts\";\n", to: "import { Charts } from \"./Charts\";\nimport { useTheme } from \"./useTheme\";\n".into() },
                Step::Replace { path: "src/App.tsx", from: "export function App() {\n  return (\n    <main>\n      <Header />", to: "export function App() {\n  const [theme, toggle] = useTheme();\n  return (\n    <main data-theme={theme}>\n      <Header onToggleTheme={toggle} />".into() },
                Step::Usage { input: 11200, output: 1700 },
                Step::Decide("approved".into()),
                Step::Text("Dark palette, `useTheme` hook and header toggle are in. Say “run the tests” to check them.".into()),
                Step::End { aborted: false },
            ]
        }
        Reply::Pick(id, note) if id == "revise" => {
            let note = note.unwrap_or_default();
            let mut notes = s.facts.notes.clone();
            notes.push(note.clone());
            vec![
                Step::Text(format!("Folding in your note: “{note}”. Here is the revised plan.")),
                Step::Notes(note),
                plan_review(&notes),
            ]
        }
        _ => vec![
            Step::Decide("saved for later".into()),
            Step::Text("Saved for later. I haven't touched any files.".into()),
            Step::End { aborted: false },
        ],
    }
}

// ---------------------------------------------------------------- projects

struct Change {
    path: String,
    plus: usize,
    minus: usize,
    diff: String,
}

fn changes(files: &Files, cwd: &str) -> Vec<Change> {
    let prefix = format!("{}/", cwd.trim_end_matches('/'));
    files
        .iter()
        .filter(|(p, f)| p.starts_with(&prefix) && f.text_differs())
        .map(|(p, f)| {
            let (mut diff, plus, minus) = unified(f.base.as_deref().unwrap_or(""), &f.text);
            if f.base.is_none() {
                diff.insert_str(0, "new file mode 100644\n");
            }
            Change { path: p[prefix.len()..].to_owned(), plus, minus, diff }
        })
        .collect()
}

/// A unified diff of line changes with three lines of context, and the added and removed line counts.
fn unified(old: &str, new: &str) -> (String, usize, usize) {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let (n, m) = (a.len(), b.len());
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if a[i] == b[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            ops.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i == n || (j < m && lcs[i][j + 1] > lcs[i + 1][j]) {
            ops.push(('+', b[j]));
            j += 1;
        } else {
            ops.push(('-', a[i]));
            i += 1;
        }
    }
    let mut at = Vec::with_capacity(ops.len());
    let (mut o, mut w) = (0, 0);
    for (k, _) in &ops {
        at.push((o, w));
        if *k != '+' {
            o += 1;
        }
        if *k != '-' {
            w += 1;
        }
    }
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (c, _) in ops.iter().enumerate().filter(|(_, (k, _))| *k != ' ') {
        let (lo, hi) = (c.saturating_sub(3), (c + 4).min(ops.len()));
        match ranges.last_mut() {
            Some(r) if lo <= r.1 => r.1 = hi,
            _ => ranges.push((lo, hi)),
        }
    }
    let mut out = String::new();
    for (lo, hi) in ranges {
        let slice = &ops[lo..hi];
        let old_len = slice.iter().filter(|(k, _)| *k != '+').count();
        let new_len = slice.iter().filter(|(k, _)| *k != '-').count();
        let (os, ns) = at[lo];
        let start = |s: usize, len: usize| if len == 0 { s } else { s + 1 };
        out.push_str(&format!("@@ -{},{old_len} +{},{new_len} @@\n", start(os, old_len), start(ns, new_len)));
        for (k, t) in slice {
            out.push(*k);
            out.push_str(t);
            out.push('\n');
        }
    }
    let count = |c| ops.iter().filter(|(k, _)| *k == c).count();
    (out, count('+'), count('-'))
}

fn project_files() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            NOTES,
            "README.md",
            "# Notes\n\nOffline-first notes for iPhone.\n\n## Sync\n\nEdits are queued while offline and pushed when the network returns.\n",
        ),
        (
            NOTES,
            "Package.swift",
            "// swift-tools-version: 5.9\nimport PackageDescription\n\nlet package = Package(\n    name: \"Notes\",\n    targets: [\n        .target(name: \"Sync\"),\n        .testTarget(name: \"SyncTests\", dependencies: [\"Sync\"]),\n    ]\n)\n",
        ),
        (
            NOTES,
            "Sources/Sync/Note.swift",
            "import Foundation\n\npublic struct Note: Equatable, Identifiable {\n    public let id: UUID\n    public var title: String\n    public var body: String\n    public var modified: Date\n    public var version: Int\n}\n",
        ),
        (
            NOTES,
            "Sources/Sync/NoteServer.swift",
            "public enum NoteServerError: Error {\n    case versionMismatch(remote: Note)\n}\n\npublic protocol NoteServer {\n    func put(_ note: Note) async throws\n}\n",
        ),
        (NOTES, "Sources/Sync/SyncEngine.swift", SYNC_ENGINE),
        (
            NOTES,
            "Tests/SyncTests/SyncEngineTests.swift",
            "import XCTest\n@testable import Sync\n\nfinal class SyncEngineTests: XCTestCase {\n    func testFlushPushesQueuedNotes() async throws {\n        let server = FakeServer()\n        let engine = SyncEngine(server: server)\n        engine.enqueue(Note.sample)\n        try await engine.flush()\n        XCTAssertEqual(server.stored, [Note.sample])\n    }\n}\n",
        ),
        (
            ORDERS,
            "Cargo.toml",
            "[package]\nname = \"orders-api\"\nversion = \"0.4.0\"\nedition = \"2024\"\n\n[dependencies]\naxum = \"0.8\"\nserde = { version = \"1\", features = [\"derive\"] }\ntokio = { version = \"1\", features = [\"full\"] }\n",
        ),
        (
            ORDERS,
            "README.md",
            "# orders-api\n\nSmall orders service.\n\n## Endpoints\n\n- `GET /orders` — list orders, newest first\n- `GET /orders/:id` — one order\n",
        ),
        (ORDERS, "src/main.rs", ORDERS_MAIN),
        (ORDERS, "src/orders.rs", ORDERS_LIB),
        (
            DASH,
            "package.json",
            "{\n  \"name\": \"dash-web\",\n  \"scripts\": { \"dev\": \"vite\", \"test\": \"vitest\" }\n}\n",
        ),
        (DASH, "README.md", "# dash-web\n\nInternal metrics dashboard.\n"),
        (
            DASH,
            "src/App.tsx",
            "import { Header } from \"./Header\";\nimport { Charts } from \"./Charts\";\n\nexport function App() {\n  return (\n    <main>\n      <Header />\n      <Charts />\n    </main>\n  );\n}\n",
        ),
        (
            DASH,
            "src/theme.css",
            "@import \"./reset.css\";\n\n:root {\n  --bg: #ffffff;\n  --fg: #1c1c1e;\n  --accent: #0a84ff;\n}\n\nbody {\n  background: var(--bg);\n  color: var(--fg);\n}\n",
        ),
        (
            TOOLBOX,
            "README.md",
            "# toolbox\n\nSmall command-line helpers.\n\n## Contributing\n\nRun `scripts/check.sh` before opening a PR.\n",
        ),
        (
            TOOLBOX,
            "scripts/check.sh",
            "#!/bin/sh\nset -eu\n\ncargo fmt --check\ncargo clippy -- -D warnings\ncargo test\n",
        ),
        (
            TOOLBOX,
            "scripts/release.sh",
            "#!/bin/sh\nset -eu\n\nversion=\"$1\"\n./scripts/check.sh\ngit tag -s \"v$version\" -m \"toolbox $version\"\ngit push origin \"v$version\"\ngh release create \"v$version\" dist/*.tar.gz --generate-notes\n",
        ),
    ]
}

const SYNC_ENGINE: &str = "public final class SyncEngine {\n    private let server: NoteServer\n    private var queue: [Note] = []\n\n    public init(server: NoteServer) {\n        self.server = server\n    }\n\n    public func enqueue(_ note: Note) {\n        queue.append(note)\n    }\n\n    public func flush() async throws {\n        for note in queue {\n            try await server.put(note)\n        }\n        queue.removeAll()\n    }\n}\n";

const RESOLVER_PROTOCOL: &str = "public protocol ConflictResolver {\n    /// The notes to store when `local` and `remote` edit the same note.\n    func resolve(_ local: Note, _ remote: Note) -> [Note]\n}\n";

const ORDERS_MAIN: &str = "use axum::{Json, Router, extract::State, routing::get};\n\nmod orders;\n\nasync fn list_orders(State(db): State<Db>) -> Json<Vec<orders::Order>> {\n    Json(orders::list(&db.orders()))\n}\n";

const ORDERS_LIB: &str = "use serde::Serialize;\n\n#[derive(Clone, Serialize)]\npub struct Order {\n    pub id: u64,\n    pub customer: String,\n    pub total_cents: u64,\n}\n\n/// Every order, newest first.\npub fn list(all: &[Order]) -> Vec<Order> {\n    all.iter().rev().cloned().collect()\n}\n";

fn job(
    name: &str,
    task: &str,
    cwd: &str,
    state: SubagentState,
    ports: Vec<u16>,
    minutes: u64,
    note: Option<&str>,
) -> SubagentStatus {
    SubagentStatus {
        name: name.into(),
        agent: "bash".into(),
        tools: 0,
        last: task.into(),
        ended: (!state.is_active()).then(|| ago(minutes.saturating_sub(2))),
        state,
        kind: JobKind::Bash,
        cwd: PathBuf::from(cwd),
        task: task.into(),
        started: ago(minutes),
        delivered: false,
        note: note.map(Into::into),
        session: None,
        model: None,
        ports,
        call: Some(format!("call-{name}")),
        result_line: None,
    }
}

type Seed = (Session, Vec<Step>);

const SYNC_NOTE_JSON: &str = r#"{"id":42,"title":"Groceries","version":7,"updatedAt":"2026-12-16T09:14:03Z","author":{"id":"u-19","name":"Ada","devices":[{"id":"d1","kind":"iPhone","lastSeen":"2026-12-16T09:14:03Z"},{"id":"d2","kind":"iPad","lastSeen":"2026-12-16T08:50:41Z"}]},"body":"milk\neggs\nbread","tags":["home","weekly","food","errands","shared"],"links":[],"meta":{"pinned":false,"colour":"yellow","history":[{"v":5,"by":"d1"},{"v":6,"by":"d2"},{"v":7,"by":"d1"}]}}"#;

fn sync_test_log() -> String {
    let mut log = String::from("Building for debugging...\n");
    for n in 1..=24 {
        log.push_str(&format!("Test Case 'SyncEngineTests.testPush{n:02}' passed (0.00{} seconds)\n", n % 9));
    }
    log.push_str("Test Case 'SyncEngineTests.testConflictKeepsBoth' started.\n");
    log.push_str("Tests/SyncTests/SyncEngineTests.swift:48: error: -[SyncEngineTests testConflictKeepsBoth] : XCTAssertEqual failed: (\"2\") is not equal to (\"1\") - the second device's edit was lost\n");
    log.push_str("Test Case 'SyncEngineTests.testConflictKeepsBoth' failed (0.012 seconds)\n");
    log.push_str("Executed 25 tests, with 1 failure (0 unexpected) in 0.131 seconds\n");
    log
}

fn sync_session() -> Seed {
    let s = Session::new("notes-sync", "Fix offline sync conflicts", NOTES, "fix/sync-conflicts", 50, Topic::Sync);
    let steps = vec![
        Step::Prompt("Edits I make offline on two devices overwrite each other when both sync. Please fix it.".into()),
        Step::Start,
        Step::Text("Let me look at how queued edits are pushed.".into()),
        Step::Thinking("Weighing a resolver hook against a merge on push.".into()),
        Step::Read("Sources/Sync/SyncEngine.swift"),
        tool("grep", json!({"pattern": "versionMismatch"}), "Sources/Sync/NoteServer.swift:2:    case versionMismatch(remote: Note)"),
        tool("bash", json!({"command": "curl -s localhost:8080/notes/42"}), SYNC_NOTE_JSON),
        Step::Tool {
            name: "bash",
            args: json!({"command": "swift test --filter SyncEngineTests"}),
            out: sync_test_log(),
            error: true,
        },
        Step::Text("## What goes wrong\n\n`flush()` pushes each queued note and never looks at the answer, so the server's newer copy is overwritten and one edit disappears:\n\n- the server already reports `versionMismatch`\n- the engine just doesn't handle it\n\n```swift\ntry await server.put(note) // ignores the newer remote copy\n```\n\nI'll add a resolver hook and handle the mismatch on push.\n\n| How the edit was made | What the server holds at push time | What `SyncEngine` does with it today |\n| --- | --- | --- |\n| Tunnel commute on the phone | A newer copy saved from the tablet | **Overwrites** `remoteBody` |\n| Airplane mode on the tablet | The same copy the edit started from | Pushes the note, and nothing is lost |\n\nOnly the first row needs the resolver; an unchanged server copy can be pushed as it is.".into()),
        Step::Replace { path: "Sources/Sync/SyncEngine.swift", from: "    private let server: NoteServer\n", to: "    private let server: NoteServer\n    private let resolver: ConflictResolver\n".into() },
        Step::Replace { path: "Sources/Sync/SyncEngine.swift", from: "    public init(server: NoteServer) {\n        self.server = server\n", to: "    public init(server: NoteServer, resolver: ConflictResolver) {\n        self.server = server\n        self.resolver = resolver\n".into() },
        Step::Replace {
            path: "Sources/Sync/SyncEngine.swift",
            from: "            try await server.put(note)\n",
            to: "            do {\n                try await server.put(note)\n            } catch NoteServerError.versionMismatch(let remote) {\n                for resolved in resolver.resolve(note, remote) {\n                    try await server.put(resolved)\n                }\n            }\n".into(),
        },
        Step::Write { path: "Sources/Sync/ConflictResolver.swift", text: RESOLVER_PROTOCOL.into() },
        tool("bash", json!({"command": "swift build", "async": true}), "Started background job bg_3.\nWhen it finishes, mu automatically starts your next turn with its result."),
        tool("wait", json!({"ids": ["bg_3"], "timeout": 120}), "Build succeeded."),
        Step::Usage { input: 14200, output: 1900 },
        Step::Text("The engine now calls a `ConflictResolver` when the server reports a mismatch. Which strategy to use is a product decision, so I need your call before writing it.".into()),
        strategy_ask(),
    ];
    (s, steps)
}

fn orders_session() -> Seed {
    let mut s = Session::new(
        "orders-pagination",
        "Cursor pagination for /orders",
        ORDERS,
        "feature/orders-cursor",
        35,
        Topic::Orders,
    );
    s.model = 0;
    let steps = vec![
        Step::Job(job("dev-server", "cargo run", ORDERS, SubagentState::Running, vec![8080], 95, None)),
        Step::Job(job("release-build", "cargo build --release", ORDERS, SubagentState::Done, Vec::new(), 120, Some("exit 0"))),
        Step::Tail(
            "dev-server".into(),
            "Compiling orders-api v0.3.0\nFinished dev profile in 4.2s\nlistening on 0.0.0.0:8080\nGET /orders 200 3ms\nGET /orders 200 2ms\nGET /orders?limit=500 200 5ms".into(),
        ),
        Step::Prompt("Add cursor pagination to GET /orders, 25 per page by default.".into()),
        Step::Start,
        Step::Todo(orders_todo(0)),
        Step::Text("I'll read the current handler first.".into()),
        Step::Read("src/orders.rs"),
        Step::Text("`list` returns every order. I'll page by id: the cursor is the id of the last order on the page, which stays stable while new orders arrive.".into()),
        Step::Replace {
            path: "src/orders.rs",
            from: "/// Every order, newest first.\npub fn list(all: &[Order]) -> Vec<Order> {\n    all.iter().rev().cloned().collect()\n}",
            to: "/// One page of orders, newest first, and the cursor for the page after it.\npub fn list(all: &[Order], after: Option<u64>, limit: usize) -> (Vec<Order>, Option<u64>) {\n    let limit = limit.clamp(1, 100);\n    let mut page: Vec<Order> = all\n        .iter()\n        .rev()\n        .filter(|order| after.is_none_or(|cursor| order.id < cursor))\n        .take(limit + 1)\n        .cloned()\n        .collect();\n    let next = (page.len() > limit).then(|| page[limit - 1].id);\n    page.truncate(limit);\n    (page, next)\n}".into(),
        },
        Step::Replace { path: "src/main.rs", from: "use axum::{Json, Router, extract::State, routing::get};", to: "use axum::{Json, Router, extract::{Query, State}, routing::get};\nuse serde::{Deserialize, Serialize};".into() },
        Step::Replace {
            path: "src/main.rs",
            from: "async fn list_orders(State(db): State<Db>) -> Json<Vec<orders::Order>> {\n    Json(orders::list(&db.orders()))\n}",
            to: "#[derive(Deserialize)]\nstruct Paging {\n    after: Option<u64>,\n    limit: Option<usize>,\n}\n\n#[derive(Serialize)]\nstruct Page {\n    orders: Vec<orders::Order>,\n    next: Option<u64>,\n}\n\nasync fn list_orders(State(db): State<Db>, Query(paging): Query<Paging>) -> Json<Page> {\n    let (orders, next) = orders::list(&db.orders(), paging.after, paging.limit.unwrap_or(25));\n    Json(Page { orders, next })\n}".into(),
        },
        Step::Write {
            path: "tests/pagination.rs",
            text: "use orders_api::orders::{Order, list};\n\nfn orders(n: u64) -> Vec<Order> {\n    (1..=n).map(|id| Order { id, customer: format!(\"c{id}\"), total_cents: id * 100 }).collect()\n}\n\n#[test]\nfn first_page_is_newest_first_and_points_at_the_next() {\n    let (page, next) = list(&orders(60), None, 25);\n    assert_eq!(page.len(), 25);\n    assert_eq!(page[0].id, 60);\n    assert_eq!(next, Some(36));\n}\n\n#[test]\nfn last_page_has_no_cursor() {\n    let (page, next) = list(&orders(60), Some(11), 25);\n    assert_eq!(page.len(), 10);\n    assert_eq!(next, None);\n}\n".into(),
        },
        Step::Todo(orders_todo(2)),
        Step::Usage { input: 12600, output: 1500 },
        Step::Text("Pagination is written with two tests. I'd like to run them.".into()),
        Step::Approve { next: Next::Tests, request: tests_request(ORDERS, "cargo test --test pagination") },
    ];
    (s, steps)
}

fn orders_todo(done: usize) -> Value {
    let tasks = [
        "Read the orders handler",
        "Write cursor pagination",
        "Run the pagination tests",
        "Document the new query parameters",
    ];
    let status = |i: usize| match i.cmp(&done) {
        std::cmp::Ordering::Less => "completed",
        std::cmp::Ordering::Equal if i < 3 => "in_progress",
        _ => "pending",
    };
    let list: Vec<Value> = tasks.iter().enumerate().map(|(i, t)| json!({"content": t, "status": status(i)})).collect();
    json!([{"name": "Cursor pagination", "tasks": list}])
}

fn dash_session() -> Seed {
    let s =
        Session::new("dash-dark", "Plan dark mode for the dashboard", DASH, "feature/dark-mode", 20, Topic::Dashboard);
    let steps = vec![
        Step::Prompt("Plan dark mode for the dashboard. Don't start until I've seen the plan.".into()),
        Step::Start,
        Step::Text("I'll check how colours are defined today.".into()),
        tool("grep", json!({"pattern": "#fff"}), "src/theme.css:5:  --bg: #ffffff;"),
        Step::Usage { input: 5400, output: 620 },
        Step::Text("Colours already come from three custom properties, so a dark palette is mostly a second set of values. Here is the plan.".into()),
        plan_review(&[]),
    ];
    (s, steps)
}

fn docs_session() -> Seed {
    let mut s =
        Session::new("release-docs", "Document the release process", TOOLBOX, "docs/releasing", 180, Topic::Docs);
    s.modified = s.started + 2 * 3600;
    s.model = 1;
    let steps = vec![
        Step::Job(job("shellcheck", "shellcheck scripts/*.sh", TOOLBOX, SubagentState::Done, Vec::new(), 170, Some("exit 0"))),
        Step::Prompt("Write down how we cut a release, based on scripts/release.sh.".into()),
        Step::Start,
        Step::Read("scripts/release.sh"),
        Step::Text("The script runs the checks, tags, pushes the tag and creates the GitHub release. I'll document those steps and what to verify afterwards.".into()),
        Step::Write {
            path: "RELEASING.md",
            text: "# Releasing\n\nReleases are cut from `main` by a maintainer.\n\n## Steps\n\n1. Make sure `main` is green.\n2. Run `scripts/release.sh <version>`. It runs `scripts/check.sh`, creates a signed tag `v<version>`, pushes it and creates the GitHub release with generated notes.\n3. Check that the release page lists the tarballs from `dist/`.\n\n## If it fails\n\n- Before the tag is pushed, fix the problem and run the script again.\n- After the tag is pushed, do not move it: publish a new patch version.\n".into(),
        },
        Step::Replace { path: "README.md", from: "Run `scripts/check.sh` before opening a PR.\n", to: "Run `scripts/check.sh` before sending a change.\n\nReleases are cut by maintainers; see [RELEASING.md](RELEASING.md).\n".into() },
        Step::Usage { input: 7300, output: 980 },
        Step::Text("RELEASING.md is written and linked from the README. I did not change the script.\n\n[Orders #318](https://github.com/acme/orders/pull/318) is still in CI.".into()),
        Step::End { aborted: false },
    ];
    (s, steps)
}

const SHELL_SAMPLE: &str = "!printf café";
const RICH_SAMPLE: &str = "\
> [!IMPORTANT]
> Run the checks before you tag a release.

```diff scripts/check.sh
@@ -6 +6 @@
-cargo test
+cargo test --locked
```

Release checks in `a13cd42`.

`scripts/check.sh:6`";

const CODE_SAMPLE: &str = "First paragraph of the sample: café, naïve and 🎉 survive.\n\n- a list item\n- another list item\n\n```rust\n// Keep both copies 📝\nfn resolve(local: &Note, remote: &Note) -> Vec<Note> {\n    let title = \"conflicted copy\";\n    vec![remote.clone(), local.renamed(title, 2)]\n}\n```\n\n```bash\nif [ -z \"$VERSION\" ]; then echo \"usage\" >&2; fi # required\n```\n\nLast paragraph of the sample.";

const HISTORY_TOKEN: &str = "snapshot:history-audit:1";
const HISTORY_OLDER_TOKEN: &str = "snapshot:history-audit:2";
const HISTORY_TOOL_TOKEN: &str = "snapshot:history-audit:tool:status";
const AUDIT_PROMPT: &str = "Check whether the latest export contains every archived note.";

fn history_output() -> ToolOutput {
    ToolOutput::ok("Archived command output\n M export.csv")
}

fn history_page(refreshed: bool) -> SnapshotPage {
    let note = if refreshed { " The totals still match." } else { "" };
    let mut blocks: Vec<_> = (1..=14)
        .map(|n| {
            vec![
                AgentEvent::user_prompt(format!("Archived audit question {n}")),
                AgentEvent::Text(format!("Archived audit answer {n}: the export kept every archived note.{note}")),
                AgentEvent::BlockEnd,
            ]
        })
        .collect();
    let mut call = vec![
        AgentEvent::ToolStart {
            id: "status".into(),
            name: "bash".into(),
            args: json!({"command":"git status --short"}),
            builtin: true,
        },
        AgentEvent::ToolEnd { id: "status".into(), name: "bash".into(), output: history_output() },
    ];
    compact_tools(&mut call, |_, _| HISTORY_TOOL_TOKEN.into());
    if let Some(newest) = blocks.last_mut() {
        newest.splice(1..1, call);
    }
    blocks.push(vec![AgentEvent::user_prompt(AUDIT_PROMPT)]);
    SnapshotPage { blocks, earlier: Some(HISTORY_OLDER_TOKEN.into()), preview: None }
}

fn older_history_page() -> SnapshotPage {
    let blocks = (1..=8)
        .map(|n| {
            vec![
                AgentEvent::user_prompt(format!("Earlier ledger question {n}")),
                AgentEvent::Text(format!("Earlier ledger answer {n}: the ledger total matched the export.")),
                AgentEvent::BlockEnd,
            ]
        })
        .collect();
    SnapshotPage { blocks, earlier: None, preview: None }
}

fn history_session() -> Seed {
    let mut s = Session::new("history-audit", "Audit the archived exports", TOOLBOX, "audit/exports", 240, Topic::Open);
    let data = json!({
        "blocks": [[
            AgentEvent::ToolStart { id: "status".into(), name: "bash".into(), args: json!({"command":"wc -l archive.csv export.csv"}), builtin: true },
            AgentEvent::ToolEnd { id: "status".into(), name: "bash".into(), output: ToolOutput::ok("317 archive.csv\n317 export.csv") },
            AgentEvent::Timing(Timing::Tool { id: "status".into(), started_ms: now_ms() - 3200, duration_ms: Some(3200) }),
        ], [
            AgentEvent::Timing(Timing::Job { name: "ExportCheck".into(), started_ms: now_ms() - 45_000, duration_ms: 42_500 }),
            AgentEvent::Timing(Timing::Job { name: "bg_237".into(), started_ms: now_ms() - 100_000, duration_ms: 97_800 }),
        ], [
            AgentEvent::Error("error: You've hit your 5-hour limit · resets 3pm".into()),
        ], [
            AgentEvent::Timing(Timing::Turn { started_ms: now_ms() - 65_200, duration_ms: Some(65_200) }),
        ]],
        "earlier": HISTORY_TOKEN,
        "preview": format!("You: {AUDIT_PROMPT}"),
    });
    s.log.push(Entry { line: to_line(&AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data }), request: None });
    (s, Vec::new())
}

const JOB_DIAGNOSTIC: &str = "warning: unused variable: `pending`\n   --> crates/mu-agent/src/agent/queue.rs:412:17\n    |\n412 |         let pending: Vec<QueuedPrompt> = self.queue.drain(..).filter(|p| !p.steer && p.images.is_empty() && p.command.is_none()).collect::<Vec<_>>();\n    |             ^^^^^^^ help: if this is intentional, prefix it with an underscore: `_pending`\n\n";

fn jobs_session() -> Seed {
    let s =
        Session::new("background-checks", "Check the release in parallel", TOOLBOX, "release/checks", 260, Topic::Open);
    let mut steps = vec![
        Step::Prompt("Run the four release checks in the background. What should I review while they run?".into()),
        Step::Start,
        Step::Text("The four checks are running. You can review the release notes while they finish.".into()),
        Step::End { aborted: false },
    ];
    for (i, (task, first)) in [
        ("cargo test --workspace --locked --all-features", "Resolving test targets"),
        ("cargo clippy --workspace --locked --all-targets -- -D warnings", "Checking compiler flags"),
        (
            "xcodebuild test -scheme MuSpikeUITests -destination 'platform=iOS Simulator,name=iPad Pro 11-inch (M5)'",
            "Preparing iPad simulator",
        ),
        ("cargo build --release --locked --bin mu --features remote", "Reading release manifest"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("bg_{}", 41 + i);
        steps.push(Step::Job(job(&name, task, TOOLBOX, SubagentState::Running, Vec::new(), 4, None)));
        // A compiler diagnostic: indentation, a blank line and a line far wider than the phone.
        let diagnostic = if i == 3 { JOB_DIAGNOSTIC } else { "" };
        steps.push(Step::Tail(
            name,
            format!(
                "{first}\nLoading workspace\nChecking dependencies\nStarting workers\n{diagnostic}Processing targets"
            ),
        ));
    }
    (s, steps)
}

fn work_inspection_session() -> Seed {
    let mut s =
        Session::new("work-inspection", "Verify cache and compile checks", TOOLBOX, "checks/cache", 270, Topic::Open);
    s.cost = 1.31;
    let (mut child, long_child, job, output) = work_inspection::seed(&s.cwd);
    // `run_tool` names the call after the log length when it runs.
    child.call = Some(format!("call-{}", s.log.len()));
    let delegate = tool(
        "task",
        json!({"tasks": [{"name": child.name, "agent": child.agent, "task": child.task}], "async": true}),
        &format!("Started 1 background job(s): {} ({})", child.name, child.agent),
    );
    (
        s,
        vec![
            delegate,
            Step::Job(child),
            Step::Job(long_child),
            Step::Job(job),
            Step::Tail("compile-checks".into(), output),
        ],
    )
}

// ---------------------------------------------------------------- the host

enum Frame {
    Lines(Vec<String>),
    Lost(Option<String>),
    Exit,
}

impl Workspace {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.0.tick.send_modify(|n| *n += 1);
    }

    /// Serves one SSH exec `command`: `input` carries what the client sends, `output` receives lines (with their
    /// newline). Returns when the client closes its input or the command is done.
    pub(super) async fn serve(
        &self,
        command: &str,
        input: mpsc::Receiver<Vec<u8>>,
        output: mpsc::Sender<String>,
    ) -> Result<()> {
        let (cwd, cmd) = parse(command)?;
        let out = Out(output);
        let mut lines = Lines { rx: input, buf: Vec::new() };
        let done = match cmd {
            Cmd::List { watch, prs } => self.list(&out, watch, prs).await,
            Cmd::Host => self.host_stream(&mut lines, &out, cwd.as_deref().unwrap_or(HOME)).await,
            Cmd::Attach(id) => self.attach(&id, &mut lines, &out).await,
            Cmd::Start(resume) => self.start(cwd, resume, &out).await,
            Cmd::Act(verb, id) => self.act(verb, &id),
            Cmd::Restart(id) => self.restart(&id, &out).await,
            Cmd::RestartStale => {
                let ids: Vec<_> = {
                    let st = self.state();
                    st.sessions.iter().filter(|s| s.build_sha != st.build_sha).map(|s| s.id.clone()).collect()
                };
                for id in ids {
                    self.restart(&id, &out).await?;
                }
                Ok(())
            }
            Cmd::CheckUpdate => self.check_update(&out).await,
            Cmd::InstallUpdate => self.install_update(&out).await,
            Cmd::InstallRuntime(name) => self.install_runtime(&name, &out).await,
            Cmd::Push => self.push(&mut lines, &out).await,
        };
        match done {
            Err(e) if e.downcast_ref::<Gone>().is_some() => Ok(()),
            other => other,
        }
    }

    /// `mu push`: one request line in, one reply line out.
    async fn push(&self, lines: &mut Lines, out: &Out) -> Result<()> {
        let line = lines.next().await?.context("no request")?;
        let request: Value = serde_json::from_str(&line).context("the request is not JSON")?;
        let reply = self.0.push.lock().unwrap().handle(&request)?;
        out.line(reply.to_string()).await
    }

    async fn list(&self, out: &Out, watch: bool, prs: bool) -> Result<()> {
        let rows: Vec<Value> = self
            .state()
            .sessions
            .iter()
            .map(|s| {
                let mut row = json!({
                    "id": s.id, "title": s.title, "cwd": s.cwd, "modified": s.modified,
                    "state": if !s.pending.is_empty() {
                        "waiting"
                    } else if s.running {
                        "running"
                    } else if s.jobs.iter().any(|j| j.state.is_active()) {
                        "background"
                    } else {
                        "idle"
                    },
                });
                if !watch {
                    row["kind"] = json!("agent");
                    row["started"] = json!(s.started);
                    row["controller"] = json!(s.controller.as_ref().map_or("", |c| c.host.as_str()));
                    if prs {
                        let links: Vec<_> = s.pr_links().iter().map(crate::PrLinkRow::from).collect();
                        row["pr_links"] = json!(links);
                    }
                }
                row
            })
            .collect();
        let mut reply = json!({"agents":rows});
        if !watch {
            reply["sources"] = json!(false);
        }
        out.line(reply.to_string()).await
    }

    async fn start(&self, cwd: Option<String>, resume: Option<String>, out: &Out) -> Result<()> {
        let cwd = cwd.context("a new agent needs a directory")?;
        let id = {
            let mut st = self.state();
            match resume {
                Some(path) => st.revive(&path)?,
                None => st.spawn(&cwd),
            }
        };
        self.changed();
        out.line(json!({"id": id, "cwd": cwd}).to_string()).await
    }

    fn launch_local(&self, args: Value, cwd: &str, wire: u32) -> Result<Value, String> {
        use mu_front::host::sessions::NewLocalAgentArgs;

        let options = NewLocalAgentArgs::parse(args, wire)?.local;
        let model = options
            .model
            .map(|name| {
                (0..MODELS.len() + LAB_MODELS)
                    .find(|&at| model_at(at).1 == name)
                    .ok_or_else(|| format!("unknown model {name}"))
            })
            .transpose()?;
        let id = {
            let mut st = self.state();
            let id = st.spawn(cwd);
            let s = st.sessions.last_mut().expect("spawn appended a session");
            if let Some(model) = model {
                s.model = model;
            }
            if let Some(level) = options.thinking {
                s.thinking = level.as_str().into();
            }
            if let Some(mode) = options.permissions {
                s.permissions = mode;
            }
            id
        };
        self.changed();
        Ok(json!({"id": id, "cwd": cwd}))
    }

    fn act(&self, verb: &str, id: &str) -> Result<()> {
        {
            let mut st = self.state();
            if verb == "cancel" {
                st.session_mut(id).with_context(|| format!("no agent {id}"))?.cancel();
            } else {
                let at = st.sessions.iter().position(|s| s.id == id).with_context(|| format!("no agent {id}"))?;
                let s = st.sessions.remove(at);
                if !s.title.is_empty() {
                    let first_prompt = s.title.clone();
                    st.ended.push(Ended { path: s.path, title: s.title, first_prompt, cwd: s.cwd, modified: now() });
                }
            }
        }
        self.kick(id);
        self.changed();
        Ok(())
    }

    async fn restart(&self, id: &str, out: &Out) -> Result<()> {
        let status = {
            let mut st = self.state();
            let build_sha = st.build_sha;
            match st.session_mut(id) {
                None => ("missing", "no such agent"),
                Some(s) if !s.pending.is_empty() => ("skipped_waiting", "the agent waits for an answer"),
                Some(s) if s.runner => ("busy", "a turn is running"),
                Some(s) => {
                    s.process += 1;
                    s.schedule = Default::default();
                    s.build_sha = build_sha;
                    ("restarted", "")
                }
            }
        };
        self.changed();
        out.line(json!({"id": id, "status": status.0, "reason": status.1}).to_string()).await
    }

    async fn check_update(&self, out: &Out) -> Result<()> {
        let (sha, updated) = {
            let st = self.state();
            (st.build_sha, st.updated_runtimes.clone())
        };
        let update = if sha == LATEST_SHA {
            json!({"status": "up_to_date", "tag": LATEST_TAG})
        } else {
            json!({"status": "available", "tag": LATEST_TAG, "ahead": 3})
        };
        let runtime = |name: &str, old: &str, new: &str| {
            if updated.contains(name) {
                json!({"version": new, "latest": new, "status": "up_to_date"})
            } else {
                json!({"version": old, "latest": new, "status": "available"})
            }
        };
        let status = json!({
            "version": format!("0.1.0 ({sha}) oh-my-pi crates 19.8.1"),
            "update": update,
            "runtimes": {
                "claude": runtime("claude", "2.1.353", "2.1.355"),
                "codex": json!({"version": "0.179.0", "latest": "0.179.0", "status": "up_to_date"}),
                "antigravity": runtime("antigravity", "1.6.1", "1.6.2"),
            },
        });
        out.line(status.to_string()).await
    }

    async fn install_update(&self, out: &Out) -> Result<()> {
        let before = std::mem::replace(&mut self.state().build_sha, LATEST_SHA);
        if before == LATEST_SHA {
            out.line(format!("mu is up to date (latest release {LATEST_TAG})")).await
        } else {
            out.line(format!("Installed mu {LATEST_TAG}")).await
        }
    }

    async fn install_runtime(&self, name: &str, out: &Out) -> Result<()> {
        self.state().updated_runtimes.insert(name.to_owned());
        out.line(format!("Updated {name}")).await
    }

    fn agent_hello(&self, cwd: &str, token: &str) -> String {
        let host = json!({
            "home": HOME, "profile_home": format!("{HOME}/.mu"), "tmp": "/tmp", "cwd": cwd, "profile": "demo",
            "process_token": token,
        });
        to_line(&AgentLine::Hello { wire: WIRE, min_wire: Some(MIN_WIRE), version: "demo".into(), host, codec: None })
    }

    async fn host_stream(&self, lines: &mut Lines, out: &Out, cwd: &str) -> Result<()> {
        let first = lines.next().await?.context("closed before the hello")?;
        let ClientLine::Hello { host_only, role, wire, .. } = from_line::<ClientLine>(&first)? else {
            bail!("expected a hello")
        };
        ensure!(host_only, "a host process takes host calls only");
        // The sample host keeps no lifecycle state, so it presents itself as one that predates it.
        let mut hello = serde_json::from_str::<Value>(&self.agent_hello(cwd, "demo-host"))?;
        hello["hello"]["wire"] = json!(mu_base::lifecycle::LIFECYCLE_WIRE - 1);
        out.line(hello.to_string()).await?;
        self.host_loop(lines, out, cwd, (role == Role::Control).then_some(wire.min(WIRE)), None).await
    }

    async fn host_loop(
        &self,
        lines: &mut Lines,
        out: &Out,
        cwd: &str,
        launch_wire: Option<u32>,
        observer: Option<&str>,
    ) -> Result<()> {
        while let Some(line) = lines.next().await? {
            match from_line::<ClientLine>(&line) {
                Ok(ClientLine::Detach) => return Ok(()),
                Ok(ClientLine::Host { id, call, args })
                    if call == mu_front::host::sessions::NEW_AGENT && args.get("local").is_some() =>
                {
                    let result = launch_wire
                        .ok_or_else(|| "launch requires a standalone host controller".to_owned())
                        .and_then(|wire| self.launch_local(args, cwd, wire));
                    out.line(to_line(&AgentLine::HostReply { id, result })).await?;
                }
                Ok(ClientLine::Host { id, call, args }) => {
                    if let Some(result) = self.live_host(&call, &args, observer, None) {
                        out.line(to_line(&AgentLine::HostReply { id, result })).await?;
                    } else {
                        self.answer_host(id, &call, &args, cwd, out).await?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    async fn attach(&self, id: &str, lines: &mut Lines, out: &Out) -> Result<()> {
        let first = lines.next().await?.context("closed before the hello")?;
        let ClientLine::Hello { host_only, role, take, client, host, .. } = from_line::<ClientLine>(&first)? else {
            bail!("expected a hello")
        };
        ensure!(!host_only, "an agent does not take a host-only hello");
        let found = self.state().session(id).map(|s| (s.cwd.clone(), s.token()));
        let Some((cwd, token)) = found else {
            return out.line(to_line(&AgentLine::Error(format!("no agent {id}")))).await;
        };
        out.line(self.agent_hello(&cwd, &token)).await?;
        if role == Role::Observe {
            return self.host_loop(lines, out, &cwd, None, Some(id)).await;
        }
        let claimed = {
            let mut st = self.state();
            let Some(s) = st.session_mut(id) else { return Ok(()) };
            match &s.controller {
                Some(c) if c.client != client && !take => Err((c.host.clone(), c.since)),
                _ => {
                    s.conn_seq += 1;
                    s.controller =
                        Some(Controller { client: client.clone(), host: host.clone(), since: now(), conn: s.conn_seq });
                    Ok(s.conn_seq)
                }
            }
        };
        let conn = match claimed {
            Ok(conn) => conn,
            Err((host, since)) => return out.line(to_line(&AgentLine::Busy { host, since })).await,
        };
        self.changed();
        let mut ticks = self.0.tick.subscribe();
        let mut current_id = id.to_owned();
        let result = self.control(&mut current_id, conn, &client, &host, lines, out, &mut ticks).await;
        {
            let mut st = self.state();
            if let Some(s) = st.session_mut(&current_id)
                && s.controller.as_ref().is_some_and(|c| c.conn == conn)
            {
                s.controller = None;
            }
        }
        self.changed();
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn control(
        &self,
        id: &mut String,
        conn: u64,
        client: &str,
        host: &str,
        lines: &mut Lines,
        out: &Out,
        ticks: &mut watch::Receiver<u64>,
    ) -> Result<()> {
        out.line(ev(AgentEvent::Role { control: true, controller: None })).await?;
        let pending: Vec<u64> =
            self.state().session(id).map(|s| s.pending.iter().map(|p| p.id).collect()).unwrap_or_default();
        out.line(event_line(WireEvent::Pending { ids: pending })).await?;
        let (mut cursor, mut last) = (0usize, HashMap::<String, String>::new());
        let mut caught_up = false;
        loop {
            match self.frame(id, conn, client, &mut cursor, &mut last) {
                Frame::Lines(v) => {
                    for l in v {
                        out.line(l).await?;
                    }
                }
                Frame::Lost(reason) => {
                    if let Some(reason) = reason {
                        out.line(event_line(WireEvent::Detached { reason })).await?;
                    }
                    return Ok(());
                }
                Frame::Exit => return out.line(ev(AgentEvent::Exit)).await,
            }
            if !caught_up {
                caught_up = true;
                out.line(event_line(WireEvent::CaughtUp)).await?;
            }
            tokio::select! {
                line = lines.next() => {
                    let Some(line) = line? else { return Ok(()) };
                    if self.client_line(id, conn, client, host, &line, out, &mut cursor).await? {
                        return Ok(());
                    }
                }
                tick = ticks.changed() => {
                    if tick.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }

    /// What this connection has not been sent yet: changed state first, then new history.
    fn frame(
        &self,
        id: &str,
        conn: u64,
        client: &str,
        cursor: &mut usize,
        last: &mut HashMap<String, String>,
    ) -> Frame {
        let st = self.state();
        let Some(s) = st.session(id) else { return Frame::Exit };
        match &s.controller {
            Some(c) if c.conn == conn => {}
            Some(c) => return Frame::Lost((c.client != client).then(|| format!("{} took this session", c.host))),
            None => return Frame::Lost(None),
        }
        let mut out = Vec::new();
        for (key, line) in s.state_lines(&st.files) {
            if last.get(&key) != Some(&line) {
                last.insert(key, line.clone());
                out.push(line);
            }
        }
        for e in &s.log[*cursor..] {
            if e.request.is_none_or(|r| s.pending.iter().any(|p| p.id == r)) {
                out.push(e.line.clone());
            }
        }
        *cursor = s.log.len();
        Frame::Lines(out)
    }

    /// One line from the connection that controls the session. Returns whether the client detached.
    #[allow(clippy::too_many_arguments)]
    async fn client_line(
        &self,
        id: &mut String,
        conn: u64,
        client: &str,
        host: &str,
        line: &str,
        out: &Out,
        cursor: &mut usize,
    ) -> Result<bool> {
        let Ok(parsed) = from_line::<ClientLine>(line) else { return Ok(false) };
        match parsed {
            ClientLine::Detach => return Ok(true),
            ClientLine::Host { id: call_id, call, args } => {
                if let Some(result) = self.live_host(&call, &args, Some(id), Some(conn)) {
                    out.line(to_line(&AgentLine::HostReply { id: call_id, result })).await?;
                    self.changed();
                } else {
                    let cwd = self.state().session(id).map(|s| s.cwd.clone()).unwrap_or_default();
                    self.answer_host(call_id, &call, &args, &cwd, out).await?;
                }
            }
            ClientLine::Command(WireCommand::Command(
                c @ (Command::Fork | Command::ListRewind | Command::Rewind(_)),
            )) => {
                for line in self.branch_command(id, conn, c, cursor) {
                    out.line(line).await?;
                }
                self.changed();
            }
            ClientLine::Command(WireCommand::Command(Command::TakeNewestQueued(take_id))) => {
                let restored = {
                    let mut state = self.state();
                    state.session_mut(id).filter(|s| s.controller.as_ref().is_some_and(|c| c.conn == conn)).and_then(
                        |s| {
                            let (_, at) = s
                                .queue
                                .iter()
                                .enumerate()
                                .filter_map(|(i, w)| match w {
                                    Work::Prompt(_, serial) | Work::Steer(_, serial) => Some((*serial, i)),
                                    Work::Resume(..) => None,
                                })
                                .max()?;
                            match s.queue.remove(at)? {
                                Work::Prompt(input, _) | Work::Steer(input, _) => Some(input),
                                Work::Resume(..) => None,
                            }
                        },
                    )
                };
                out.line(ev(AgentEvent::QueueTaken { id: take_id, input: restored })).await?;
                self.changed();
            }
            ClientLine::Command(WireCommand::Command(Command::AcceptQueuedDraft(_))) => {}
            ClientLine::Command(c) => self.wire_command(id, conn, host, c),
            ClientLine::Message { id: message, command } => {
                let command = self.resolve_role(command);
                let accepted = {
                    let mut st = self.state();
                    match st.session_mut(id) {
                        Some(s) if s.controller.as_ref().is_some_and(|c| c.conn == conn) => {
                            if s.receipted.insert((client.to_owned(), message)) {
                                s.command(command);
                            }
                            true
                        }
                        _ => false,
                    }
                };
                out.line(to_line(&AgentLine::Receipt { id: message, accepted })).await?;
                self.kick(id);
                self.changed();
            }
            _ => {}
        }
        Ok(false)
    }

    fn branch_command(&self, id: &mut String, conn: u64, command: Command, cursor: &mut usize) -> Vec<String> {
        let mut state = self.state();
        let State { sessions, ended, fork_sources, started, .. } = &mut *state;
        let Some(s) =
            sessions.iter_mut().find(|s| s.id == *id && s.controller.as_ref().is_some_and(|c| c.conn == conn))
        else {
            return Vec::new();
        };
        if s.running || s.runner {
            return vec![ev(AgentEvent::Error("Finish or interrupt the running turn first".into()))];
        }
        match command {
            Command::ListRewind => {
                let points = s.rewind_points().into_iter().map(|(point, ..)| point).collect();
                vec![ev(AgentEvent::RewindPoints(points))]
            }
            Command::Rewind(point) => {
                let Some((page, draft)) = s.rewind(&point) else {
                    return vec![ev(AgentEvent::Error("That point is not in the conversation any more".into()))];
                };
                *cursor = s.log.len();
                let mut lines = vec![to_line(&AgentLine::Pushed {
                    name: mu_base::events::REWIND_SNAPSHOT.into(),
                    data: serde_json::to_value(page).unwrap_or_default(),
                })];
                if let Some(draft) = draft {
                    lines.push(ev(AgentEvent::QueuePopped(draft)));
                }
                s.notice("Rewound conversation; files were not changed.");
                lines
            }
            Command::Fork => {
                let Some((first, ..)) = s.rewind_points().into_iter().next() else {
                    return vec![ev(AgentEvent::Error("Nothing to fork yet".into()))];
                };
                *started += 1;
                let new_id = format!("fork-{started}");
                let new_path = Session::new(&new_id, "", &s.cwd, &s.branch, 0, s.topic).path;
                let source = std::mem::replace(&mut s.path, new_path);
                fork_sources.insert(source.clone(), s.log.clone());
                ended.push(Ended {
                    path: source,
                    title: s.title.clone(),
                    first_prompt: first.text,
                    cwd: s.cwd.clone(),
                    modified: now(),
                });
                s.id.clone_from(&new_id);
                *id = new_id;
                s.notice("Forked: continuing in a copy. The original session is unchanged.");
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// `/model @role` as the model it stands for.
    fn resolve_role(&self, command: Command) -> Command {
        let Command::SetModel(id) = command else { return command };
        let mut settings = self.0.settings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Command::SetModel(id.strip_prefix('@').and_then(|role| settings.models().role_model(role)).unwrap_or(id))
    }

    fn wire_command(&self, id: &str, conn: u64, host: &str, cmd: WireCommand) {
        let answer = match cmd {
            WireCommand::Command(c) => {
                let c = self.resolve_role(c);
                let mut st = self.state();
                if let Err(c) = plans::command(&mut st, id, conn, c)
                    && let Some(s) =
                        st.session_mut(id).filter(|s| s.controller.as_ref().is_some_and(|c| c.conn == conn))
                {
                    s.command(c);
                }
                None
            }
            WireCommand::Answer { id, answers } => Some(match answers.as_deref() {
                Some([Answer::Options(p)]) if !p.is_empty() => (id, Reply::Pick(p[0].clone(), None), p.join(", ")),
                Some([Answer::Noted { picks, note }]) if !picks.is_empty() => {
                    (id, Reply::Pick(picks[0].clone(), Some(note.clone())), format!("{} — {note}", picks.join(", ")))
                }
                Some([Answer::Custom(t)]) => (id, Reply::Free(t.clone()), t.clone()),
                Some(many) if many.len() > 1 => {
                    let shown: Vec<String> = many
                        .iter()
                        .map(|a| match a {
                            Answer::Options(p) => p.join(" + "),
                            Answer::Noted { picks, note } => format!("{} ({note})", picks.join(" + ")),
                            Answer::Custom(t) => t.clone(),
                            _ => "skipped".into(),
                        })
                        .collect();
                    let joined = shown.join("; ");
                    (id, Reply::Free(joined.clone()), joined)
                }
                _ => (id, Reply::Cancel, "no answer".into()),
            }),
            WireCommand::Approval { id, decision } => {
                let line = decision_line(&decision);
                let reply = match decision {
                    ApprovalDecision::Allow { .. } => Reply::Allow(true),
                    ApprovalDecision::Deny { .. } => Reply::Allow(false),
                    ApprovalDecision::Unavailable => Reply::Cancel,
                };
                Some((id, reply, line))
            }
            WireCommand::Decided { id, choice } => {
                let label = match choice.id.as_str() {
                    "approve" => "Approve and implement",
                    "revise" => "Revise the plan",
                    "park" => "Save for later",
                    other => other,
                };
                let shown = choice.text.as_ref().map_or(label.to_owned(), |t| format!("{label} — {t}"));
                Some((id, Reply::Pick(choice.id, choice.text), shown))
            }
            WireCommand::Dropped { id } => Some((id, Reply::Cancel, "dismissed".into())),
            WireCommand::PtySize { id: request, cols, rows } => {
                self.with_controlled(id, conn, |s| terminal::size(s, request, (cols, rows)));
                None
            }
            WireCommand::PtyInput { id: request, input } => {
                self.with_controlled(id, conn, |s| terminal::input(s, request, input));
                None
            }
            _ => None,
        };
        if let Some((request, reply, line)) = answer {
            let mut st = self.state();
            if !plans::answer(&mut st, id, conn, request, &reply, host, &line)
                && let Some(s) = st.session_mut(id)
                && s.controller.as_ref().is_some_and(|c| c.conn == conn)
            {
                s.resolve(request, reply, host, line);
            }
        }
        self.kick(id);
        self.changed();
    }

    fn with_controlled(&self, id: &str, conn: u64, change: impl FnOnce(&mut Session)) {
        let mut st = self.state();
        if let Some(s) = st.session_mut(id).filter(|s| s.controller.as_ref().is_some_and(|c| c.conn == conn)) {
            change(s);
        }
    }

    /// Starts the turn runner of session `id` when it has work and none runs.
    fn kick(&self, id: &str) {
        {
            let mut st = self.state();
            let Some(s) = st.session_mut(id) else { return };
            if s.runner || s.queue.is_empty() {
                return;
            }
            s.runner = true;
        }
        let (ws, id) = (self.clone(), id.to_owned());
        tokio::spawn(async move { ws.run(&id).await });
    }

    async fn run(&self, id: &str) {
        loop {
            let steps = {
                let mut st = self.state();
                let State { sessions, files, .. } = &mut *st;
                let Some(s) = sessions.iter_mut().find(|s| s.id == id) else { return };
                if !s.pending.is_empty() {
                    s.runner = false;
                    return;
                }
                match s.queue.pop_front() {
                    Some(work) => plan(s, files, work),
                    None => {
                        s.runner = false;
                        drop(st);
                        self.changed();
                        return;
                    }
                }
            };
            for step in steps {
                let weight = step.weight();
                {
                    let mut st = self.state();
                    let State { sessions, files, .. } = &mut *st;
                    let Some(s) = sessions.iter_mut().find(|s| s.id == id) else { return };
                    s.modified = now();
                    if s.abort {
                        s.abort = false;
                        if s.running {
                            apply(s, files, Step::End { aborted: true });
                        }
                        break;
                    }
                    apply(s, files, step);
                }
                self.changed();
                let step_pace = pace();
                if step_pace.is_zero() {
                    tokio::task::yield_now().await;
                } else {
                    tokio::time::sleep(step_pace * weight / 6).await;
                }
            }
        }
    }

    fn live_host(
        &self,
        call: &str,
        args: &Value,
        id: Option<&str>,
        conn: Option<u64>,
    ) -> Option<Result<Value, String>> {
        use mu_front::host::{
            agent_message, context, schedule::CALL, sessions::TREE_COST, work_inspection::CHILD_TRANSCRIPT,
        };
        if !matches!(call, CALL | CHILD_TRANSCRIPT | TREE_COST | context::CONTEXT_CHANGE | agent_message::SEND)
            && !context::mutation(call)
        {
            return None;
        }
        Some((|| {
            let id = id.ok_or("This operation requires an attached session")?;
            let mut st = self.state();
            let session = st.session_mut(id).ok_or("No active session")?;
            let control = conn.is_some_and(|conn| session.controller.as_ref().is_some_and(|c| c.conn == conn));
            match call {
                CALL => session.schedule.call(call, args, control).expect("schedule call"),
                CHILD_TRANSCRIPT => session.work_inspection.call(&mut session.jobs, args),
                TREE_COST => {
                    serde_json::to_value(session.work_inspection.spend(&session.jobs)).map_err(|e| e.to_string())
                }
                agent_message::SEND => {
                    agent_message::authorize(WIRE, control)?;
                    let message: agent_message::Message =
                        serde_json::from_value(args.clone()).map_err(|_| "Expected a recipient and message")?;
                    agent_message::validate(&message, id)?;
                    let target =
                        st.session_mut(&message.recipient).ok_or("That agent is no longer running on this host")?;
                    target.notice(&format!("↳ mu notify from iOS {id}: {}", message.text));
                    Ok(json!("Delivered to the sample agent"))
                }
                _ if !control => Err("Only a controlling attachment can change context trust".into()),
                context::CONTEXT_CHANGE => {
                    let cwd = session.cwd.clone();
                    st.context.call(call, args, &cwd).expect("context change")
                }
                _ => Err("Use the Context Trust sheet to change trust".into()),
            }
        })())
    }

    /// Settings' areas answer first (and may push after the reply); every other call is the demo host's own.
    async fn answer_host(&self, id: u64, call: &str, args: &Value, cwd: &str, out: &Out) -> Result<()> {
        let answered = self.0.settings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).call(call, args);
        let Answered { result, pushes } =
            answered.unwrap_or_else(|| Answered { result: self.host_call(call, args, cwd), pushes: Vec::new() });
        out.line(to_line(&AgentLine::HostReply { id, result })).await?;
        for (name, data) in pushes {
            out.line(to_line(&AgentLine::Pushed { name, data })).await?;
        }
        Ok(())
    }

    fn host_call(&self, call: &str, args: &Value, cwd: &str) -> Result<Value, String> {
        let mut st = self.state();
        if let Some(result) = st.plans.call(call, args, cwd).or_else(|| st.context.call(call, args, cwd)) {
            return result;
        }
        if let Some(result) = session_move::call(&mut st, call, args) {
            return result;
        }
        if call == mu_front::host::files::WRITE_BYTES {
            let (path, text) = upload::parse(args)?;
            if st.files.contains_key(&path) {
                return Err(format!("{path} already exists"));
            }
            st.files.insert(path, File { base: None, text });
            return Ok(Value::Null);
        }
        let files = &st.files;
        let path_arg =
            |key: &str| args[key].as_str().map(str::to_owned).ok_or_else(|| format!("{call}: missing {key}"));
        Ok(match call {
            "complete_dirs" => json!(complete_dirs(files, args.as_str().unwrap_or(""))),
            mu_front::host::sessions::SESSION_ARCHIVE => return archive_reply(&st, args),
            "mobile_recent" => {
                let dirs = args["dirs"].as_array().ok_or("missing directories")?;
                let ended: Vec<_> = st
                    .ended
                    .iter()
                    .filter(|e| dirs.iter().any(|d| d == &e.cwd || (d == "~" && e.cwd == HOME)))
                    .map(|e| json!({"path":e.path,"title":e.title,"cwd":e.cwd,"modified":e.modified}))
                    .collect();
                json!({"ended":ended,"warnings":[]})
            }
            "review_diff" => {
                let dir = path_arg("cwd")?;
                let all = changes(files, &dir);
                json!({
                    "scope": "Uncommitted changes",
                    "files": all.iter().map(|c| json!({"path": c.path, "plus": c.plus, "minus": c.minus, "diff": c.diff})).collect::<Vec<_>>(),
                })
            }
            "files_outline" => json!(outline(files, &path_arg("cwd")?)),
            "read_bytes" => {
                let path = path_arg("path")?;
                let file = files.get(&path).ok_or_else(|| format!("{path}: no such file"))?;
                let max = args["max"].as_u64().unwrap_or(u64::MAX);
                if file.text.len() as u64 > max {
                    return Err(format!("{path} is larger than {max} bytes"));
                }
                json!({"size": file.text.len(), "data_b64": STANDARD.encode(&file.text)})
            }
            "startup" => json!({
                "warnings": [], "untrusted_mcp": [], "refused_imports": [], "predict": false,
            }),
            "usage" => usage(&st.sessions, args),
            "image_bytes" => {
                let blob = args["blob"].as_str().unwrap_or_default();
                let data = super::presentations::image_bytes(blob).ok_or("No stored copy of this image or report")?;
                json!({"data_b64": data})
            }
            SNAPSHOT_PAGE => {
                if args["tool"].as_str() == Some(HISTORY_TOOL_TOKEN) {
                    json!(history_output())
                } else if let Some(out) = args["tool"].as_str().and_then(scroll_bench::tool_output) {
                    json!(out)
                } else if args["upto"].as_str() == Some(HISTORY_TOKEN) {
                    json!(history_page(st.session("history-audit").is_some_and(|s| s.conn_seq > 1)))
                } else if args["upto"].as_str() == Some(HISTORY_OLDER_TOKEN) {
                    json!(older_history_page())
                } else if let Some(page) = args["upto"].as_str().and_then(scroll_bench::snapshot_page) {
                    json!(page)
                } else {
                    return Err(format!("{call}: unknown page"));
                }
            }
            "completions" => {
                let entry = |name: &str, desc: &str, needs_arg: bool| json!({"name": name, "desc": desc, "needs_arg": needs_arg, "args": [], "arg_descs": []});
                json!({"error": null, "entries": [
                    entry("model", "Switch this session's model", false),
                    entry("thinking", "Set the thinking level", false),
                    entry("permissions", "Show or set tool permissions: ask, edits or yolo", false),
                    entry("rename", "Rename this session", true),
                    entry("focus", "Work on one task at a time [prompt]", true),
                ]})
            }
            MODEL_ROWS | SET_MODEL_EXCLUDED => {
                let rows = (0..MODELS.len() + LAB_MODELS)
                    .map(|i| {
                        let id = model_at(i).1;
                        let provider = id.split('/').next().unwrap_or("demo").to_owned();
                        json!({"id": id, "kind": {"Direct": {"provider": provider, "key": null}}})
                    })
                    .collect();
                let mut settings = self.0.settings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if call == SET_MODEL_EXCLUDED {
                    let a = SetModelExcluded::deserialize(args).map_err(|e| format!("bad arguments: {e}"))?;
                    settings.models().set_excluded(a.id, a.excluded);
                }
                settings.models().model_rows(rows)
            }
            "expand" => {
                let name = args.get(0).and_then(Value::as_str).unwrap_or_default();
                if name == "focus" {
                    let arg = args.get(1).and_then(Value::as_str).unwrap_or_default();
                    json!({"Mode": {"name": "focus", "prompt": (!arg.is_empty()).then_some(arg)}})
                } else {
                    json!("UnknownCommand")
                }
            }
            other => return Err(format!("`{other}` is not available in the demo workspace")),
        })
    }
}

fn outline(files: &Files, dir: &str) -> Vec<Value> {
    let prefix = format!("{}/", dir.trim_end_matches('/'));
    let (mut dirs, mut leaves) = (BTreeSet::new(), BTreeSet::new());
    for path in files.keys().filter_map(|p| p.strip_prefix(&prefix)) {
        match path.split_once('/') {
            Some((d, _)) => dirs.insert(d),
            None => leaves.insert(path),
        };
    }
    let row = |name: &str, dir: bool| json!({"name": name, "depth": 0, "dir": dir});
    dirs.into_iter().map(|d| row(d, true)).chain(leaves.into_iter().map(|f| row(f, false))).collect()
}

fn complete_dirs(files: &Files, typed: &str) -> Vec<String> {
    let query = match typed {
        "~" => format!("{HOME}/"),
        t => t.strip_prefix("~/").map_or(t.to_owned(), |rest| format!("{HOME}/{rest}")),
    };
    let mut dirs = BTreeSet::from([format!("{HOME}/")]);
    for path in files.keys() {
        let mut dir = path.as_str();
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if parent.len() < HOME.len() {
                break;
            }
            dirs.insert(format!("{parent}/"));
            dir = parent;
        }
    }
    dirs.into_iter()
        .filter(|d| d.strip_prefix(&query).is_some_and(|rest| !rest.trim_end_matches('/').contains('/') && rest != "/"))
        .filter(|d| *d != query)
        .take(12)
        .collect()
}

fn usage(sessions: &[Session], args: &Value) -> Value {
    let range = args["range"].as_str().unwrap_or("7d");
    let (scale_num, scale_den, span_ms, weights): (u64, u64, i64, &[u64]) = match range {
        "24h" => (1, 3, 3_600_000, &[0, 2, 5, 1, 0, 8, 12, 6, 4, 9, 15, 11]),
        "30d" => (3, 1, 86_400_000, &[6, 11, 8, 14, 10, 18, 12, 9, 15, 20, 13, 16, 7, 12]),
        "90d" => (8, 1, 86_400_000, &[8, 14, 10, 22, 16, 12, 19, 25, 15, 18, 21, 14, 17, 20]),
        _ => (1, 1, 86_400_000, &[8, 17, 12, 24, 6, 21, 12]),
    };
    let scaled = |n: u64| (n.saturating_mul(scale_num) / scale_den).max(u64::from(n > 0));
    let totals = |replies: u64, unpriced: u64, input: u64, output: u64, cost: f64| {
        json!({
            "replies": replies,
            "unpriced_replies": unpriced,
            "input": input,
            "output": output,
            "cache_read": input * 3,
            "cache_write": input / 4,
            "cost": cost,
        })
    };
    let sum = |model: Option<usize>| {
        sessions.iter().filter(|s| model.is_none_or(|m| s.model == m)).fold((0_u64, 0_u64, 0_u64, 0.0_f64), |a, s| {
            (a.0 + s.replies, a.1 + s.tokens_in, a.2 + s.tokens_out, a.3 + s.cost)
        })
    };
    let t = |model: Option<usize>| {
        let (r, i, o, c) = sum(model);
        let r = scaled(r);
        let unpriced = if model == Some(1) || model.is_none() { 1 } else { 0 };
        totals(r, unpriced.min(r), scaled(i), scaled(o), c * scale_num as f64 / scale_den as f64)
    };
    let (all_r, all_i, all_o, all_c) = sum(None);
    let now_ms = now() * 1_000;
    let total_weight: u64 = weights.iter().sum::<u64>().max(1);
    let buckets: Vec<Value> = weights
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let back = (weights.len() - 1 - idx) as i64;
            let start = now_ms.div_euclid(span_ms) * span_ms - back * span_ms;
            let frac = w as f64 / total_weight as f64;
            let r = ((scaled(all_r) as f64) * frac).round() as u64;
            let i = ((scaled(all_i) as f64) * frac).round() as u64;
            let o = ((scaled(all_o) as f64) * frac).round() as u64;
            let c = (all_c * scale_num as f64 / scale_den as f64) * frac;
            json!({"start": start, "totals": totals(r, 0, i, o, c)})
        })
        .collect();
    let hour = 3_600_000_i64;
    let minute = 60_000_i64;
    let limit = |id: &str, label: &str, window_id: Option<&str>, tier: Option<&str>, used: f64, reset_ms: i64| {
        json!({
            "id": id,
            "label": label,
            "window_id": window_id,
            "window_label": null,
            "duration_ms": null,
            "resets_at": now_ms + reset_ms,
            "tier": tier,
            "model_id": null,
            "shared": null,
            "shared_group": null,
            "used_fraction": used,
            "status": null,
        })
    };
    json!({
        "stats": {
            "totals": t(None),
            "providers": {"demo": t(None)},
            "models": MODELS.iter().enumerate().map(|(i, (_, id))| json!({"provider": "demo", "model": id, "totals": t(Some(i))})).collect::<Vec<_>>(),
            "buckets": buckets,
        },
        "limits": {
            "fetched_at": now_ms,
            "accounts": [
                {
                    "identity": null,
                    "source": "gateway",
                    "fetched_at": now_ms,
                    "provider": "Anthropic",
                    "account_label": "dev@example.com",
                    "plan": "Max 20x",
                    "limits": [
                        limit("5h", "5h", None, None, 0.62, hour + 13 * minute),
                        limit("7d", "7d", None, None, 0.31, 54 * hour),
                        limit("7d-opus", "7d", None, Some("Opus"), 0.45, 54 * hour),
                    ],
                },
                {
                    "identity": null,
                    "source": "gateway",
                    "fetched_at": now_ms,
                    "provider": "OpenAI",
                    "account_label": "work@example.com",
                    "plan": "Codex Pro",
                    "limits": [
                        limit("5h", "5h", None, None, 0.12, 4 * hour + 32 * minute),
                        limit("7d", "7d", None, None, 0.81, 37 * hour),
                    ],
                },
                {
                    "identity": null,
                    "source": "antigravity",
                    "fetched_at": now_ms,
                    "provider": "Antigravity",
                    "account_label": "dev@example.com",
                    "plan": null,
                    "limits": [
                        limit("gemini-weekly", "Gemini Models", Some("weekly"), Some("gemini"), 0.28, 122 * hour),
                        limit("3p-5h", "Claude and GPT models", Some("5h"), Some("3p"), 0.20, 2 * hour + 40 * minute),
                    ],
                },
            ],
        },
        "limits_error": null,
        "host": "demo",
    })
}
