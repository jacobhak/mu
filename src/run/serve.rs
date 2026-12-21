//! `mu agent`: the agent with no terminal, serving its connections over a Unix socket. A terminal that hosts
//! a session serves the same socket (`observe`).
//!
//! The socket sits beside the session's owner record (`<profile home>/run/<session id>.sock`, mode 0600) and
//! there is no network listener: reaching a remote agent is `ssh host mu attach --stdio ID` or
//! `kubectl exec -i pod -- mu attach --stdio ID`, a raw pipe to this socket. The stream is unencrypted (plain
//! JSON lines, or negotiated `deflate-v1` frames after the hello), so it is as private as the pipe that carries
//! it (see docs/remote.md). A connection starts with the
//! client's hello (the wire number, so a mismatch gets a readable answer, who the client is, and its role) and
//! the agent's hello back. Interactive clients feed one command queue. Any connection may answer a request.
//! The agent keeps running when its connections go away (`mu_base::catchup::Catchup` keeps what a connection
//! that attaches later needs) and ends on `Command::Exit`, a signal, or when `[agent] idle_stop` finds it idle.

use super::hosted::Terminal;
use mu_agent::agent::LOCKED_REQUEST;
use mu_base::catchup::{Catchup, Wait, Waiting, is_tool_stored};
use mu_base::config::{MuAgent, MuNotify, NotifyKind};
use mu_base::events::{AgentEvent, Command, LifecycleCall, SubmitCall, Timing};
use mu_base::lifecycle::{ActionArgs, ActionReply, LIFECYCLE_WIRE, Refusal, SESSION_ACTION, SESSION_CHANGED};
use mu_base::live::ClientInfo;
use mu_base::permissions::ApprovalDecision;
use mu_base::usage_line::{UsageItems, history_extras};
use mu_base::wire::codec::is_coalesceable_json;
use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
use mu_base::wire::{
    AgentLine, CODEC_V1, ClientLine, DEFERRED_TOOLS_WIRE, Decoded, HISTORY_CHECKPOINT, HISTORY_CHECKPOINT_WIRE,
    History, MIN_WIRE, PRESENCE_WIRE, RECEIPT_WIRE, Role, SNAPSHOT_PAGE, SNAPSHOT_WIRE, STORED_TOOLS_WIRE, TIMING_WIRE,
    USAGE_WIRE, WIRE, WireCommand, WireEvent, decode_line, event_line, hello_range, negotiate_codec, negotiate_wire,
    to_line,
};
use mu_common::paths;
use mu_common::rpc::MAX_LINE;
use mu_session::session::format;
use mu_session::session::lifecycle::Store;
use mu_session::session::list;
use mu_session::session::listen;
use mu_session::session::owner;
use mu_tui::host::Host;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

mod agent_message;
mod schedule;
mod snapshot;
mod work_inspection;

/// The hosting terminal's presence, which no connection id can be (ids count up from 1).
const LOCAL_PRESENCE: u64 = u64::MAX;

/// Set for an agent started by `mu agent --detach`.
pub static DETACHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How long the connections get to write what they hold when the agent ends.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// Micro-coalescing window for consecutive live streaming deltas on compressed connections (~1 60Hz frame).
const STREAM_COALESCE: Duration = Duration::from_millis(16);
const COALESCE_MAX_BYTES: usize = 4096;
const BURST_FLUSH_BYTES: usize = 64 * 1024;

pub struct Init {
    pub host: Rc<dyn Host>,
    pub providers: Option<Rc<mu_provider::provider::client::Providers>>,
    pub cmd: UnboundedSender<Command>,
    pub ev: UnboundedReceiver<AgentEvent>,
    /// Plugin and start-up notices; nobody reads them, so they go to stderr.
    pub notices: UnboundedReceiver<String>,
    /// The session is resumed, so it exists already.
    pub resumed: bool,
    pub config: MuAgent,
    /// The `[notify]` switches: which events run the notify command while no connection attends.
    pub notify: MuNotify,
    /// The model selector that could not be resolved while the state was locked: set once it is open.
    pub deferred_model: Option<String>,
    /// `--context-limit`, sent after `deferred_model`.
    pub deferred_context_limit: Option<bool>,
}

/// Agent and UI channels for a terminal-hosted session.
pub struct Hosted {
    pub host: Rc<dyn Host>,
    pub schedule: mu_tui::host::schedule::Schedule,
    pub cmd: UnboundedSender<Command>,
    pub events: UnboundedReceiver<AgentEvent>,
    pub ui: UnboundedSender<AgentEvent>,
    /// The terminal's `Command::Presence` pulses, which `split_presence` took out of its command stream.
    pub presence: UnboundedReceiver<bool>,
}

/// Sits between the hosting terminal and the agent: the terminal's presence pulses go to `presence` (for the
/// server to count as its own), everything else on to the agent in order.
pub async fn split_presence(
    mut from_terminal: UnboundedReceiver<Command>,
    to_agent: UnboundedSender<Command>,
    presence: UnboundedSender<bool>,
) {
    while let Some(command) = from_terminal.recv().await {
        match command {
            Command::Presence(active) => {
                let _ = presence.send(active);
            }
            other => {
                if to_agent.send(other).is_err() {
                    break;
                }
            }
        }
    }
}

/// Who said hello (see `ClientLine::Hello`).
struct Hello {
    /// The wire both ends settled on.
    wire: u32,
    client: String,
    host: String,
    role: Role,
    attend: bool,
    history: History,
    snapshot: bool,
    history_checkpoint: Option<String>,
    deferred_tools: bool,
    codec: Option<String>,
}

/// The stored prefix depends on both the file and where the live turn starts.
#[derive(PartialEq, Eq)]
struct HistoryRevision {
    path: PathBuf,
    file: (u64, u64, u64),
    mtime: (i64, i64),
    ctime: (i64, i64),
    base: Option<Option<String>>,
    budget: usize,
    /// Whether tool results come as stubs: the same file reads differently either way.
    deferred: bool,
}

struct HistoryCheckpoint {
    revision: HistoryRevision,
    token: String,
}

/// What a connection's tasks tell the loop.
enum Inbox {
    /// A client said hello: its writer, ready for lines, and the signal that the writer has finished.
    Joined {
        id: u64,
        hello: Hello,
        writer: UnboundedSender<String>,
        written: oneshot::Receiver<()>,
    },
    Line(u64, ClientLine),
    Closed(u64),
}

/// One connection the agent serves.
struct Conn {
    id: u64,
    origin: u64,
    wire: u32,
    /// The client's own id, the same across its connections.
    who: String,
    host: String,
    since: i64,
    role: Role,
    attend: bool,
    history: History,
    snapshot: Option<snapshot::Pages>,
    writer: UnboundedSender<String>,
    written: oneshot::Receiver<()>,
}

impl Conn {
    fn info(&self) -> ClientInfo {
        ClientInfo {
            host: self.host.clone(),
            since: self.since,
            client_id: (!self.who.is_empty()).then(|| self.who.clone()),
            observer: self.role == Role::Observe,
        }
    }

    /// A connection that only follows the agent and does not notify its user: it keeps nothing alive (`idle_stop`).
    fn idle_ok(&self) -> bool {
        self.history == History::None && self.snapshot.is_none() && !self.attend
    }
}

struct Server {
    host: Rc<dyn Host>,
    cmd: UnboundedSender<Command>,
    catchup: Catchup,
    schedule: mu_tui::host::schedule::Schedule,
    schedule_sent: bool,
    child_jobs: Vec<mu_base::events::SubagentStatus>,
    cwd: PathBuf,
    session: Option<PathBuf>,
    socket: Option<PathBuf>,
    listener: Option<UnixListener>,
    conns: Vec<Conn>,
    /// Retained even after a client's connections close.
    receipts: Rc<RefCell<Receipts>>,
    /// One unclaimed take-back result per client, indexed by its origin across reconnects.
    queue_drafts: HashMap<u64, (u64, Option<String>)>,
    origins: HashMap<String, u64>,
    process_token: String,
    history_checkpoint: Option<HistoryCheckpoint>,
    /// The terminal that hosts the session, if any.
    hosted: Option<ClientInfo>,
    local: Option<Terminal>,
    /// Tunnel IDs are local to the connection that opened them.
    tunnels: HashMap<(u64, u64), UnboundedSender<String>>,
    providers: Option<Rc<mu_provider::provider::client::Providers>>,
    last_cfg: Option<Rc<mu_base::config::Configs>>,
    config: MuAgent,
    notify: MuNotify,
    /// `[agent] idle_stop`, when set and valid.
    idle_stop: Option<Duration>,
    idle_since: Option<Instant>,
    jobs_active: bool,
    /// The requests that wait with no connection attending, and since when.
    unattended: HashMap<u64, Instant>,
    flagged: bool,
    /// The profile has a state key, so the agent is locked until something unlocks it.
    sealed: bool,
    locked: bool,
    deferred_model: Option<String>,
    deferred_context_limit: Option<bool>,
    /// Connections that cannot present a particular request. Zero is the hosting terminal.
    declined: HashMap<u64, HashSet<u64>>,
    /// The request the agent was last told waits for the user.
    asking: Option<String>,
    turn: bool,
    push: crate::push::Push,
    waiting_ptys: HashSet<String>,
}

/// What became of the messages clients sent with an id, so that a resent one is not run twice.
#[derive(Default)]
struct Receipts {
    /// The newest accepted id of each client.
    accepted: HashMap<String, u64>,
    refused: HashSet<(String, u64)>,
    /// Messages the agent has not answered yet, and the connections to tell.
    pending: HashMap<(String, u64), Vec<WeakUnboundedSender<String>>>,
}

impl Receipts {
    fn answered(&self, key: &(String, u64)) -> Option<bool> {
        if self.refused.contains(key) {
            return Some(false);
        }
        self.accepted.get(&key.0).is_some_and(|&last| key.1 <= last).then_some(true)
    }

    fn answer(&mut self, key: (String, u64), accepted: bool) -> Vec<WeakUnboundedSender<String>> {
        let waiting = self.pending.remove(&key).unwrap_or_default();
        if accepted {
            let last = self.accepted.entry(key.0).or_default();
            *last = (*last).max(key.1);
        } else {
            self.refused.insert(key);
        }
        waiting
    }
}

/// `{path}`: takes the session over for a client that has no terminal here: a `mu -p` run holding it is
/// stopped after its current step, then `mu agent --resume` starts on it, and its session id comes back
/// once it listens. That agent is an ordinary one: it runs until its client quits it or it is signalled.
async fn take(args: serde_json::Value) -> Result<serde_json::Value, String> {
    use tokio::io::AsyncBufReadExt;
    let path = args["path"].as_str().map(PathBuf::from).ok_or("take needs a session path")?;
    let quiet = path.clone();
    tokio::task::spawn_blocking(move || crate::workflow::take::release_quiet(&quiet))
        .await
        .map_err(|e| e.to_string())??;
    let exe = paths::self_exe().map_err(|e| format!("cannot locate mu: {e}"))?;
    let mut cmd = tokio::process::Command::new(exe);
    cmd.arg("agent").arg("--resume").arg(&path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped());
    if let Some(dir) = mu_session::session::list::header_cwd(&path).filter(|d| d.is_dir()) {
        cmd.current_dir(dir);
    }
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(|e| format!("cannot start the agent: {e}"))?;
    let stdout = child.stdout.take().ok_or("the agent has no stdout")?;
    let mut lines = BufReader::new(stdout).lines();
    let first = tokio::time::timeout(std::time::Duration::from_secs(60), lines.next_line()).await;
    let line = match first {
        Ok(Ok(Some(l))) => l,
        _ => return Err("the agent did not start; see its log".into()),
    };
    // Its pipe and its exit status belong to it until it ends.
    tokio::task::spawn_local(async move {
        let _keep = lines;
        let _ = child.wait().await;
    });
    let v: serde_json::Value =
        serde_json::from_str(&line).map_err(|e| format!("unreadable start line {line:?}: {e}"))?;
    Ok(serde_json::json!({ "session": v["session"] }))
}

fn idle_stop(config: &MuAgent) -> Option<Duration> {
    config.idle_stop_duration().unwrap_or_else(|s| {
        eprintln!("mu agent: idle_stop {s:?} is not a duration; the agent does not stop when idle");
        None
    })
}

impl Server {
    fn new(host: Rc<dyn Host>, cmd: UnboundedSender<Command>, config: MuAgent, notify: MuNotify) -> Self {
        let idle_stop = idle_stop(&config);
        Self {
            cwd: host.info().cwd.clone(),
            host,
            cmd,
            catchup: Catchup::new(),
            schedule: Default::default(),
            schedule_sent: false,
            child_jobs: Vec::new(),
            session: None,
            socket: None,
            listener: None,
            conns: Vec::new(),
            receipts: Default::default(),
            queue_drafts: HashMap::new(),
            origins: HashMap::new(),
            process_token: uuid::Uuid::new_v4().to_string(),
            history_checkpoint: None,
            hosted: None,
            local: None,
            tunnels: HashMap::new(),
            providers: None,
            last_cfg: None,
            config,
            notify,
            idle_stop,
            idle_since: None,
            jobs_active: false,
            unattended: HashMap::new(),
            flagged: false,
            sealed: false,
            locked: false,
            deferred_model: None,
            deferred_context_limit: None,
            declined: HashMap::new(),
            asking: None,
            turn: false,
            push: crate::push::Push::default(),
            waiting_ptys: HashSet::new(),
        }
    }

    fn push_state(&self) -> (bool, bool) {
        let waiting = !self.waiting_ptys.is_empty() || !self.catchup.waiting().is_empty();
        (self.turn || self.jobs_active || self.catchup.parked() > 0, waiting)
    }

    fn sync_push(&mut self) {
        if self.push.enabled()
            && let Some(path) = self.session.as_deref()
        {
            let (busy, waiting) = self.push_state();
            self.push.update(&mu_base::live::id_of(path), busy, waiting);
        }
    }

    /// Tells the agent whether a request waits for the user, attended or not: waiting cancels what
    /// was asked of the current work. A locked state waits for the user too.
    fn sync_asking(&mut self) {
        let asking = if self.locked {
            Some(LOCKED_REQUEST.to_string())
        } else {
            self.catchup.waiting().first().map(|w| w.id.to_string())
        };
        if asking != self.asking {
            self.asking.clone_from(&asking);
            let _ = self.cmd.send(Command::Attention(asking));
        }
    }

    /// Sends the held session's row to every client that knows about lifecycle state.
    fn push_lifecycle(&self) {
        let Some(path) = &self.session else { return };
        let Some(row) = Store::new(paths::Home::from_env()).current_row(path) else { return };
        let Ok(data) = serde_json::to_value(row) else { return };
        let line = to_line(&AgentLine::Pushed { name: SESSION_CHANGED.into(), data });
        for c in self.conns.iter().filter(|c| c.wire >= LIFECYCLE_WIRE) {
            let _ = c.writer.send(line.clone());
        }
    }

    /// `session_action` on the session held here: the agent's loop applies it.
    fn act_here(&self, id: u64, args: serde_json::Value, out: UnboundedSender<String>) {
        let reply = move |result| to_line(&AgentLine::HostReply { id, result });
        let (Ok(args), Some(path)) = (serde_json::from_value::<ActionArgs>(args), self.session.clone()) else {
            let _ = out.send(reply(Err("invalid session action".into())));
            return;
        };
        let (answer, outcome) = oneshot::channel();
        if self.locked {
            // Whatever the record says, nothing is changed before the state is unlocked.
            let _ = answer.send(Err(Refusal::NeedsInput));
        } else {
            let _ = self.cmd.send(Command::Lifecycle(Box::new(LifecycleCall { args, reply: answer })));
        }
        let out = out.downgrade();
        tokio::task::spawn_local(async move {
            let outcome = outcome.await.unwrap_or(Err(Refusal::Unavailable));
            let row = tokio::task::spawn_blocking(move || Store::new(paths::Home::from_env()).current_row(&path))
                .await
                .ok()
                .flatten();
            let result = match (outcome, row) {
                (Ok(()), Some(row)) => ActionReply::Done { row },
                (Ok(()), None) => ActionReply::Refused { refusal: Refusal::Changed, row: None },
                (Err(refusal), row) => ActionReply::Refused { refusal, row },
            };
            if let Some(out) = out.upgrade() {
                let _ = out.send(reply(serde_json::to_value(result).map_err(|e| e.to_string())));
            }
        });
    }

    /// Whether `args` names the session this process holds.
    fn holds(&self, args: &serde_json::Value) -> bool {
        self.session.as_ref().is_some_and(|p| args["session"] == mu_session::session::list::id_of(p))
    }

    /// Binds the socket of `session` and drops the one of the session it replaces.
    fn bind(&mut self, session: &Path) -> Result<(), String> {
        let path = listen::socket_path(session)?;
        if self.socket.as_deref() == Some(path.as_path()) {
            return Ok(());
        }
        let (path, listener) = listen::bind(session)?;
        if let Some(old) = self.socket.replace(path) {
            let _ = std::fs::remove_file(old);
        }
        self.listener = Some(listener);
        self.session = Some(session.to_path_buf());
        Ok(())
    }

    fn first_interactive(&self) -> Option<&Conn> {
        self.conns.iter().find(|c| c.role == Role::Control)
    }

    /// The controller as observers are told of it: the terminal hosting the session, else the connection.
    fn controller_info(&self) -> Option<ClientInfo> {
        self.hosted.clone().or_else(|| self.first_interactive().map(Conn::info))
    }

    fn attended(&self) -> bool {
        self.conns.iter().any(|c| c.attend)
    }

    fn to_controller(&self, line: &str) {
        if let Some(c) = self.first_interactive() {
            let _ = c.writer.send(line.to_string());
        }
    }

    fn deliver_local(&self, line: &str) {
        if let Some(local) = &self.local {
            local.deliver(line);
        }
    }

    fn broadcast(&self, line: &str) {
        for c in &self.conns {
            let _ = c.writer.send(line.to_string());
        }
    }

    /// Keep a representative `client` for older readers.
    fn publish(&self) {
        let client = self.first_interactive().map(Conn::info);
        let clients: Vec<ClientInfo> = self.conns.iter().map(Conn::info).collect();
        owner::set_attention(|a| {
            a.client = client;
            a.clients = clients;
        });
    }

    /// Keeps what waits with no connection attending in view: the owner record's `waiting`, the notify command
    /// (once per request) and the clock the approval timeout runs on. A locked agent is `locked` and `waiting`
    /// too, and notifies once when it becomes so.
    fn attend(&mut self) {
        let locked = self.sealed && !mu_common::sealed::is_unlocked();
        let changed = locked != self.locked;
        self.locked = locked;
        self.sync_asking();
        if changed {
            owner::set_attention(|a| a.locked = locked);
            if locked {
                self.notify_event(NotifyKind::Locked, "locked: attach to unlock");
            } else if let Some(model) = self.deferred_model.take() {
                let _ = self.cmd.send(Command::SetModel(model));
                if let Some(max) = self.deferred_context_limit.take() {
                    let _ = self.cmd.send(Command::SetContextLimit(max));
                }
            }
        }
        let waiting = self.catchup.waiting();
        self.unattended.retain(|id, _| waiting.iter().any(|w| w.id == *id));
        if self.attended() {
            self.unattended.clear();
        } else {
            for w in &waiting {
                let known = self.unattended.len();
                self.unattended.entry(w.id).or_insert_with(Instant::now);
                if self.unattended.len() > known {
                    self.notify(w);
                }
            }
        }
        let flag = !self.unattended.is_empty() || self.locked;
        if flag != self.flagged {
            self.flagged = flag;
            owner::set_attention(|a| a.waiting = flag);
        }
        self.idle();
    }

    /// Picks up `[agent]` and `[notify]` changes after the agent reloads `config.toml`.
    fn sync_config(&mut self) {
        let Some(p) = &self.providers else { return };
        let cfg = p.cfg();
        if self.last_cfg.as_ref().is_some_and(|prev| Rc::ptr_eq(prev, &cfg)) {
            return;
        }
        if cfg.mu.agent.idle_stop != self.config.idle_stop {
            self.idle_stop = idle_stop(&cfg.mu.agent);
            self.idle();
        }
        self.config = cfg.mu.agent.clone();
        self.notify = cfg.mu.notify;
        self.last_cfg = Some(cfg);
    }

    fn idle(&mut self) {
        let idle = self.hosted.is_none()
            && self.catchup.turn_base().is_none()
            && self.catchup.parked() == 0
            && !self.jobs_active
            && self.schedule.is_empty()
            && !self.schedule_sent
            && self.conns.iter().all(Conn::idle_ok);
        self.idle_since = if idle { self.idle_since.or_else(|| Some(Instant::now())) } else { None };
    }

    /// When the agent stops for being idle.
    fn idle_deadline(&self) -> Option<tokio::time::Instant> {
        let stop = self.idle_stop?;
        self.idle_since?.checked_add(stop).map(Into::into)
    }

    /// The idle deadline passed: asks the agent to end if it is still idle. The clock starts again otherwise.
    fn stop_if_idle(&mut self) {
        let due = self.idle_stop.zip(self.idle_since).is_some_and(|(stop, since)| since.elapsed() >= stop);
        self.idle_since = None;
        if due {
            let _ = self.cmd.send(Command::Exit);
        }
    }

    fn notify(&self, w: &Waiting) {
        if self.notify.wants(NotifyKind::Request) {
            self.notify_summary(&format!("{}: {}", w.kind.name(), w.summary));
        }
    }

    /// The notify command for an event that no connection attends to, when `[notify]` switches it on.
    fn notify_event(&self, kind: NotifyKind, summary: &str) {
        if self.hosted.is_none() && !self.attended() && self.notify.wants(kind) {
            self.notify_summary(summary);
        }
    }

    fn notify_summary(&self, summary: &str) {
        let (Some(command), Some(session)) = (&self.config.notify_command, &self.session) else { return };
        let summary = summary.replace('\n', " ");
        let child = tokio::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(command)
            .arg("mu-notify")
            .arg(mu_session::session::list::id_of(session))
            .arg(summary)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match child {
            Ok(mut c) => {
                tokio::task::spawn_local(async move {
                    let _ = c.wait().await;
                });
            }
            Err(e) => eprintln!("mu agent: cannot run notify_command: {e}"),
        }
    }

    fn timeout(&self) -> Option<std::time::Duration> {
        (self.config.approval_timeout > 0).then(|| std::time::Duration::from_secs(self.config.approval_timeout))
    }

    /// When the first unattended request runs out of time.
    fn next_expiry(&self) -> Option<tokio::time::Instant> {
        let t = self.timeout()?;
        self.unattended.values().min()?.checked_add(t).map(Into::into)
    }

    /// Answers the questions and approvals nobody took up in time: an approval as unavailable, a question as
    /// cancelled. Reviews and web setups wait for as long as they take.
    fn expire(&mut self) {
        let Some(limit) = self.timeout() else { return };
        for w in self.catchup.waiting() {
            let timed = matches!(w.kind, Wait::Question | Wait::Approval);
            if !timed || !self.unattended.get(&w.id).is_some_and(|s| s.elapsed() >= limit) {
                continue;
            }
            let answer = if w.kind == Wait::Approval {
                WireCommand::Approval { id: w.id, decision: ApprovalDecision::Unavailable }
            } else {
                WireCommand::Answer { id: w.id, answers: None }
            };
            self.catchup.command(answer);
            let note = format!("no client answered the {} within {}s: {}", w.kind.name(), limit.as_secs(), w.summary);
            eprintln!("mu agent: {note}");
            let line = self.catchup.event(AgentEvent::Notice(note));
            self.broadcast(&line);
        }
    }

    /// A tunnel to the agent of `session`, which runs on this host: its lines go both ways (stripping any
    /// hello codec so the tunnel stays line-framed while the outer connection compresses it). `out` is the
    /// connection that opened it.
    fn open_tunnel(&mut self, conn_id: u64, id: u64, session: &str, out: UnboundedSender<String>) {
        let lines_out = out.clone();
        let closed = move |error: Option<String>| {
            let _ = out.send(to_line(&AgentLine::TunnelClose { id, error }));
        };
        if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return closed(Some(format!("`{session}` is not a session id")));
        }
        let socket = paths::profile_home().join("run").join(format!("{session}.sock"));
        let (tx, mut to_socket) = unbounded_channel::<String>();
        self.tunnels.insert((conn_id, id), tx);
        tokio::task::spawn_local(async move {
            let stream = match UnixStream::connect(&socket).await {
                Ok(s) => s,
                Err(e) => return closed(Some(format!("cannot connect to {}: {e}", socket.display()))),
            };
            let (read, mut write) = stream.into_split();
            tokio::task::spawn_local(async move {
                let mut first = true;
                while let Some(mut line) = to_socket.recv().await {
                    if first && !line.trim().is_empty() {
                        first = false;
                        line = mu_base::wire::strip_hello_codec(line);
                    }
                    if write.write_all(line.as_bytes()).await.is_err() || write.write_all(b"\n").await.is_err() {
                        return;
                    }
                }
                let _ = write.shutdown().await;
            });
            let mut lines = BufReader::new(read).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if lines_out.send(to_line(&AgentLine::TunnelLine { id, line })).is_err() {
                    return;
                }
            }
            closed(None);
        });
    }

    fn on_event(&mut self, ev: AgentEvent) -> Option<PathBuf> {
        if matches!(ev, AgentEvent::Lifecycle) {
            self.push_lifecycle();
            return None;
        }
        if matches!(ev, AgentEvent::Rewound) {
            self.refresh_rewind_snapshots();
            return None;
        }
        if let AgentEvent::To { origin, event } = ev {
            if let AgentEvent::QueueTaken { id, .. } = &*event {
                if let Some((pending, slot)) = self.queue_drafts.get_mut(&origin)
                    && *pending == *id
                {
                    let line = event_line(WireEvent::Event(*event));
                    if let Some(conn) = self.conns.iter().find(|c| c.origin == origin && c.role == Role::Control) {
                        let _ = conn.writer.send(line.clone());
                    }
                    *slot = Some(line);
                }
                return None;
            }
            if let Some(conn) = self.conns.iter().find(|c| c.origin == origin && c.role == Role::Control) {
                let line = event_line(mu_base::wire::AgentAdapter::new().event(*event));
                let _ = conn.writer.send(line);
            }
            return None;
        }
        let moved = match &ev {
            AgentEvent::Status(s) => {
                s.session_path.as_deref().map(PathBuf::from).filter(|p| Some(p) != self.session.as_ref())
            }
            _ => None,
        };
        if matches!(ev, AgentEvent::Exit) {
            return None;
        }
        // The client may edit the plan file; the host answers `read_file`/`write_file` only for paths it sent.
        if let AgentEvent::Review { request, .. } = &ev
            && let Some(file) = &request.file
        {
            self.host.hand_out(file);
        }
        self.note(&ev);
        self.schedule_event(&ev);
        if let AgentEvent::Cwd(cwd) = &ev {
            self.cwd.clone_from(cwd);
        }
        if let AgentEvent::Jobs(jobs) = &ev {
            self.child_jobs = jobs.iter().filter(|j| j.kind == mu_base::events::JobKind::Subagent).cloned().collect();
        }
        let pty = matches!(ev, AgentEvent::PtyOpen { .. });
        let request = matches!(
            ev,
            AgentEvent::Approve { .. }
                | AgentEvent::Ask { .. }
                | AgentEvent::Review { .. }
                | AgentEvent::WebSetup { .. }
        );
        let follows = mu_base::wire::follows(&ev);
        let timing = matches!(ev, AgentEvent::Timing(_));
        let stored = matches!(ev, AgentEvent::ToolStored { .. });
        let line = self.catchup.event(ev);
        if request {
            self.deliver_local(&line);
        }
        if pty {
            self.to_controller(&line);
        } else {
            for c in self.conns.iter().filter(|c| follows || c.history != History::None || c.snapshot.is_some()) {
                if timing && c.wire < TIMING_WIRE || stored && c.wire < STORED_TOOLS_WIRE {
                    continue;
                }
                let _ = c.writer.send(line.clone());
            }
        }
        moved
    }

    fn refresh_rewind_snapshots(&mut self) {
        use mu_base::events::{REWIND_SNAPSHOT, REWIND_WIRE};

        self.history_checkpoint = None;
        let usage = self.usage_items();
        let mut made = [None, None, None];
        for conn in self.conns.iter_mut().filter(|c| c.wire >= REWIND_WIRE && c.snapshot.is_some()) {
            let format = usize::from(conn.wire >= DEFERRED_TOOLS_WIRE) + usize::from(conn.wire >= USAGE_WIRE);
            let (pages, line) = made[format].get_or_insert_with(|| {
                let (pages, data) = snapshot::Pages::attach(&self.catchup, self.session.as_deref(), conn.wire, usage);
                (pages, to_line(&AgentLine::Pushed { name: REWIND_SNAPSHOT.into(), data }))
            });
            conn.snapshot = Some(pages.clone());
            let _ = conn.writer.send(line.clone());
        }
    }

    /// Records turn and job activity, and notifies when a turn or job ends while nobody attends.
    fn note(&mut self, ev: &AgentEvent) {
        match ev {
            AgentEvent::TurnStart => {
                self.turn = true;
                owner::set_attention(|a| a.running = true);
            }
            AgentEvent::TurnEnd { .. } | AgentEvent::TurnFailed => {
                self.turn = false;
                owner::set_attention(|a| a.running = false);
            }
            AgentEvent::Jobs(jobs) => {
                self.jobs_active = jobs.iter().any(|j| j.state.is_active());
                owner::set_attention(|a| a.jobs_active = self.jobs_active);
            }
            AgentEvent::PtyWaiting { id, waiting: true } => {
                self.waiting_ptys.insert(id.clone());
            }
            AgentEvent::PtyWaiting { id, waiting: false } | AgentEvent::ToolEnd { id, .. } => {
                self.waiting_ptys.remove(id);
            }
            _ => {}
        }
        match ev {
            AgentEvent::TurnEnd { .. } => {
                let archived = self
                    .session
                    .as_ref()
                    .is_some_and(|p| Store::new(paths::Home::from_env()).load(p).is_ok_and(|(r, _)| r.is_archived()));
                let summary = if archived { "turn ended (archived)" } else { "turn ended" };
                self.notify_event(NotifyKind::TurnEnd, summary);
            }
            AgentEvent::TurnFailed => self.notify_event(NotifyKind::TurnFailed, "turn failed"),
            AgentEvent::Woken { jobs: true, .. } => self.notify_event(NotifyKind::JobDone, "a background job finished"),
            _ => {}
        }
    }

    /// What the host's usage lines hold, for stored history.
    fn usage_items(&self) -> UsageItems {
        self.providers.as_ref().map(|p| p.cfg().mu.display.usage.shown()).unwrap_or_default()
    }

    /// The stored conversation up to where the turn in progress began, as lines: all of it, or (`Recent`) its tail
    /// with `Earlier` first when there is more. With `deferred`, ordinary tool results come as stubs
    /// (`compact_tools`) that name their session entry, and a page counts conversation rather than output.
    fn history(&self, how: History, deferred: bool) -> Option<Vec<String>> {
        let path = self.session.as_deref()?;
        let mut loaded = format::load(path).ok()?;
        let dirs: Vec<PathBuf> = list::header_cwd(path).into_iter().chain(loaded.cwd.clone()).collect();
        format::redact_messages(&mut loaded.messages, &dirs);
        let upto = match self.catchup.turn_base() {
            None => loaded.messages.len(),
            Some(None) => 0,
            Some(Some(leaf)) => loaded
                .entry_ids
                .iter()
                .position(|id| !id.is_empty() && id == leaf)
                .map_or(loaded.messages.len(), |i| i + 1),
        };
        let strip = |mut e: AgentEvent| {
            // Older images go as metadata: the turn in progress carries its own in full.
            mu_base::wire::without_image_data(&mut e);
            event_line(WireEvent::Event(e))
        };
        let usage = self.usage_items();
        Some(match how {
            History::Recent(budget) => {
                let messages = &loaded.messages[..upto];
                let size = if deferred { mu_base::wire::conversation_size } else { mu_base::wire::events_size };
                let (mut events, earlier, span) =
                    mu_base::message::history_page_span(messages, &loaded.entry_ids, None, budget, size, usage);
                if deferred {
                    let ids = &loaded.entry_ids;
                    let ids = &ids[span.start.min(ids.len())..span.end.min(ids.len())];
                    mu_base::wire::compact_stored_tools(&mut events, &messages[span], ids);
                }
                earlier
                    .map(|upto| event_line(WireEvent::Event(AgentEvent::Earlier { upto })))
                    .into_iter()
                    .chain(events.into_iter().map(strip))
                    .collect()
            }
            _ => {
                let messages = &loaded.messages[..upto];
                let mut events = mu_base::message::events_of(messages, None, history_extras(messages, usage));
                if deferred {
                    mu_base::wire::compact_stored_tools(&mut events, messages, &loaded.entry_ids);
                }
                events.into_iter().map(strip).collect()
            }
        })
    }

    fn history_revision(&self, budget: usize, deferred: bool) -> Option<HistoryRevision> {
        let path = self.session.as_ref()?;
        let m = std::fs::metadata(path).ok()?;
        Some(HistoryRevision {
            path: path.clone(),
            file: (m.dev(), m.ino(), m.len()),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
            base: self.catchup.turn_base().map(|leaf| leaf.map(str::to_owned)),
            budget,
            deferred,
        })
    }

    fn recent_history(&mut self, budget: usize, deferred: bool, revision: Option<HistoryRevision>) -> Vec<String> {
        let Some(mut history) = self.history(History::Recent(budget), deferred) else { return Vec::new() };
        if let Some(revision) = revision
            && Some(&revision) == self.history_revision(budget, deferred).as_ref()
        {
            if self.history_checkpoint.as_ref().is_none_or(|old| old.revision != revision) {
                self.history_checkpoint = Some(HistoryCheckpoint { revision, token: uuid::Uuid::new_v4().to_string() });
            }
            if let Some(checkpoint) = &self.history_checkpoint {
                history.push(to_line(&AgentLine::Pushed {
                    name: HISTORY_CHECKPOINT.into(),
                    data: serde_json::Value::String(checkpoint.token.clone()),
                }));
            }
        }
        history
    }

    fn catch_up_recent(
        &mut self,
        retained: bool,
        skip_terminal: bool,
        load: impl FnOnce(&mut Self) -> Vec<String>,
    ) -> Vec<String> {
        let history = if retained { Vec::new() } else { load(self) };
        self.catchup.catch_up_recent(history, skip_terminal)
    }

    /// Only a reconnect with the same message sequence supersedes a socket.
    fn join(&mut self, id: u64, hello: Hello, writer: UnboundedSender<String>, written: oneshot::Receiver<()>) {
        let since = jiff::Timestamp::now().as_second();
        let previous = self.conns.iter().position(|c| {
            hello.role == Role::Control && !hello.client.is_empty() && c.role == Role::Control && c.who == hello.client
        });
        if let Some(i) = previous {
            let old = &self.conns[i];
            let _ = old.writer.send(event_line(WireEvent::Demoted { host: hello.host.clone(), since }));
            self.tunnels.retain(|(owner, _), _| *owner != old.id);
        }
        let mut conn = Conn {
            id,
            origin: if hello.client.is_empty() || hello.role != Role::Control {
                id
            } else {
                *self.origins.entry(hello.client.clone()).or_insert(id)
            },
            wire: hello.wire,
            who: hello.client,
            host: hello.host,
            since,
            role: hello.role,
            attend: hello.attend,
            history: hello.history,
            snapshot: None,
            writer,
            written,
        };
        let recent = match (hello.snapshot, hello.history, hello.history_checkpoint) {
            (false, History::Recent(budget), Some(offered)) => {
                let revision = self.history_revision(budget, hello.deferred_tools);
                let retained = self
                    .history_checkpoint
                    .as_ref()
                    .is_some_and(|old| Some(&old.revision) == revision.as_ref() && old.token == offered);
                Some((budget, revision, retained))
            }
            _ => None,
        };
        let mut host = serde_json::to_value(self.host.info()).unwrap_or_default();
        host["cwd"] = serde_json::Value::String(self.cwd.to_string_lossy().into_owned());
        host["process_token"] = serde_json::Value::String(self.process_token.clone());
        if recent.as_ref().is_some_and(|(_, _, retained)| *retained) {
            host["history_retained"] = serde_json::Value::Bool(true);
        }
        let greeting = AgentLine::Hello {
            wire: hello.wire,
            min_wire: Some(MIN_WIRE),
            version: env!("MU_VERSION").into(),
            host,
            codec: hello.codec,
        };
        let _ = conn.writer.send(to_line(&greeting));
        let control = conn.role == Role::Control;
        let controller = if control { None } else { self.controller_info() };
        let _ = conn.writer.send(event_line(WireEvent::Event(AgentEvent::Role { control, controller })));
        let skip_terminal = !control || self.first_interactive().is_some();
        let lines = if hello.snapshot {
            let (pages, data) =
                snapshot::Pages::attach(&self.catchup, self.session.as_deref(), conn.wire, self.usage_items());
            conn.snapshot = Some(pages);
            let _ = conn.writer.send(to_line(&AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data }));
            if conn.wire >= TIMING_WIRE
                && let Some(started_ms) = self.catchup.turn_started_ms()
            {
                let timing = Timing::Turn { started_ms, duration_ms: None };
                let _ = conn.writer.send(event_line(WireEvent::Event(AgentEvent::Timing(timing))));
            }
            self.catchup.snapshot_state(skip_terminal)
        } else if let Some((budget, revision, retained)) = recent {
            // A match needs only the stat, not a read or a parsed copy of the session.
            self.catch_up_recent(retained, skip_terminal, |s| s.recent_history(budget, hello.deferred_tools, revision))
        } else {
            match hello.history {
                History::None => self.catchup.catch_up_state(skip_terminal),
                how => {
                    self.catchup.catch_up_as(self.history(how, hello.deferred_tools).unwrap_or_default(), skip_terminal)
                }
            }
        };
        if conn.role == Role::Control
            && conn.wire >= 45
            && let Some((_, Some(line))) = self.queue_drafts.get(&conn.origin)
        {
            let _ = conn.writer.send(line.clone());
        }
        for line in lines {
            if conn.wire < STORED_TOOLS_WIRE && is_tool_stored(&line) {
                continue;
            }
            let _ = conn.writer.send(line);
        }
        self.conns.push(conn);
        if let Some(i) = previous {
            self.release_requests(i);
        }
        self.publish();
    }

    fn recipient(&self, id: u64) -> Option<&Conn> {
        self.conns
            .iter()
            .find(|c| c.role == Role::Control && !self.declined.get(&id).is_some_and(|ids| ids.contains(&c.id)))
    }

    fn decline(&mut self, id: u64, conn_id: u64) {
        if !self.catchup.has_request(id) {
            return;
        }
        let terminal = self.catchup.is_terminal(id);
        if terminal && self.recipient(id).is_none_or(|c| c.id != conn_id) {
            return;
        }
        self.declined.entry(id).or_default().insert(conn_id);
        if let Some(next) = self.recipient(id) {
            if terminal && let Some((_, line)) = self.catchup.terminals().find(|(key, _)| *key == id) {
                let _ = next.writer.send(line.to_owned());
            }
        } else if self.local.is_none() || self.declined[&id].contains(&0) {
            self.catchup.command(WireCommand::Dropped { id });
            self.declined.remove(&id);
        }
    }

    fn release_requests(&mut self, index: usize) {
        let conn_id = self.conns[index].id;
        let held: Vec<_> =
            self.catchup.terminals().filter(|(id, _)| self.recipient(*id).is_some_and(|c| c.id == conn_id)).collect();
        self.conns[index].role = Role::Observe;
        self.push.presence(conn_id, false);
        for (id, line) in held {
            if let Some(next) = self.recipient(id) {
                let _ = next.writer.send(line.to_owned());
            }
        }
        for ids in self.declined.values_mut() {
            ids.remove(&conn_id);
        }
        let unhandled: Vec<_> = self
            .declined
            .iter()
            .filter_map(|(&id, ids)| {
                (!ids.is_empty() && self.recipient(id).is_none() && (self.local.is_none() || ids.contains(&0)))
                    .then_some(id)
            })
            .collect();
        for id in unhandled {
            self.catchup.command(WireCommand::Dropped { id });
            self.declined.remove(&id);
        }
    }

    fn drop_conn(&mut self, id: u64) {
        if let Some(i) = self.conns.iter().position(|c| c.id == id) {
            if self.conns[i].role == Role::Control {
                self.release_requests(i);
            }
            self.conns.remove(i);
        }
        self.push.presence(id, false);
        self.tunnels.retain(|(owner, _), _| *owner != id);
        self.publish();
    }

    fn on_line(&mut self, conn_id: u64, line: ClientLine) {
        let Some(conn) = self.conns.iter().find(|c| c.id == conn_id) else { return };
        let role = conn.role;
        let writer = conn.writer.clone();
        let host = if conn.host.is_empty() { "unknown host".to_string() } else { conn.host.clone() };
        match line {
            ClientLine::Hello { .. } => {}
            ClientLine::Command(c) => {
                if !c.answers_a_request() && role != Role::Control {
                    return;
                }
                match &c {
                    WireCommand::Command(Command::TakeNewestQueued(id)) => {
                        if conn.wire < 45 || conn.who.is_empty() {
                            return;
                        }
                        if let Some((_, result)) = self.queue_drafts.get(&conn.origin) {
                            if let Some(line) = result {
                                let _ = writer.send(line.clone());
                            }
                        } else if self.queue_drafts.len() >= 128 {
                            let error = AgentEvent::Error(
                                "Too many unclaimed drafts on this agent; no message was removed".into(),
                            );
                            let _ = writer.send(event_line(WireEvent::Event(error)));
                            let event = AgentEvent::QueueTaken { id: *id, input: None };
                            let _ = writer.send(event_line(WireEvent::Event(event)));
                        } else if self.cmd.send(Command::TakeNewestQueued(*id).with_origin(Some(conn.origin))).is_ok() {
                            self.queue_drafts.insert(conn.origin, (*id, None));
                        }
                        return;
                    }
                    WireCommand::Command(Command::AcceptQueuedDraft(id)) => {
                        if self
                            .queue_drafts
                            .get(&conn.origin)
                            .is_some_and(|(pending, result)| pending == id && result.is_some())
                        {
                            self.queue_drafts.remove(&conn.origin);
                        }
                        return;
                    }
                    WireCommand::Presence(active) | WireCommand::Command(Command::Presence(active)) => {
                        if conn.wire >= PRESENCE_WIRE {
                            self.push.presence(conn_id, *active);
                        }
                        return;
                    }
                    WireCommand::Dropped { id } => return self.decline(*id, conn_id),
                    WireCommand::PtySize { id, .. } | WireCommand::PtyInput { id, .. }
                        if self.recipient(*id).is_none_or(|c| c.id != conn_id) =>
                    {
                        return;
                    }
                    _ => {}
                }
                let (command, answered) = self.catchup.command_from(c, &host);
                if let Some(c) = command {
                    let _ = self.cmd.send(c.with_origin(Some(conn.origin)));
                }
                if let Some(line) = answered {
                    self.broadcast(&line);
                    self.deliver_local(&line);
                }
            }
            ClientLine::Message { id, command } => {
                if conn.wire < RECEIPT_WIRE {
                    return;
                }
                let receipt = |accepted| to_line(&AgentLine::Receipt { id, accepted });
                if role != Role::Control
                    || conn.who.is_empty()
                    || !matches!(
                        command,
                        Command::Prompt(_) | Command::FollowUp(_) | Command::Steer(_) | Command::Interrupt(_)
                    )
                {
                    let _ = writer.send(receipt(false));
                    return;
                }
                let key = (conn.who.clone(), id);
                {
                    let mut receipts = self.receipts.borrow_mut();
                    if let Some(accepted) = receipts.answered(&key) {
                        let _ = writer.send(receipt(accepted));
                        return;
                    }
                    if let Some(waiting) = receipts.pending.get_mut(&key) {
                        waiting.push(writer.downgrade());
                        return;
                    }
                }
                // Convert inline images just as for a bare command.
                let (command, _) = self.catchup.command_from(WireCommand::Command(command), &host);
                let (reply, outcome) = oneshot::channel();
                let sent = command.is_some_and(|command| {
                    let call = Command::Submit(Box::new(SubmitCall { command, reply }));
                    self.cmd.send(call.with_origin(Some(conn.origin))).is_ok()
                });
                if !sent {
                    let _ = writer.send(receipt(false));
                    return;
                }
                let receipts = self.receipts.clone();
                receipts.borrow_mut().pending.insert(key.clone(), vec![writer.downgrade()]);
                // Only what the agent admitted is acknowledged: the client keeps its draft otherwise.
                tokio::task::spawn_local(async move {
                    let accepted = outcome.await.unwrap_or(false);
                    for writer in receipts.borrow_mut().answer(key, accepted) {
                        if let Some(writer) = writer.upgrade() {
                            let _ = writer.send(to_line(&AgentLine::Receipt { id, accepted }));
                        }
                    }
                });
            }
            ClientLine::Detach => self.drop_conn(conn_id),
            ClientLine::Host { id, call, args } if call == mu_front::host::schedule::CALL => {
                let result = self.schedule_call(args, conn.wire, role == Role::Control);
                let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
            }
            ClientLine::Host { id, call, args } if call == SNAPSHOT_PAGE => {
                let result = conn
                    .snapshot
                    .as_ref()
                    .ok_or_else(|| "session snapshot was not negotiated".to_string())
                    .and_then(|pages| pages.read(&args));
                let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
            }
            ClientLine::Host { id, call, args } if call == mu_front::host::work_inspection::CHILD_TRANSCRIPT => {
                static READERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
                let target = if conn.wire < mu_front::host::work_inspection::CHILD_TRANSCRIPT_WIRE {
                    Err("Update and restart the host agent to read child transcripts".into())
                } else {
                    work_inspection::target(&self.child_jobs, self.session.as_deref(), args)
                };
                match (target, READERS.try_acquire()) {
                    (Ok(target), Ok(permit)) => {
                        let out = writer.downgrade();
                        tokio::task::spawn_local(async move {
                            let result = tokio::task::spawn_blocking(move || {
                                let _permit = permit;
                                work_inspection::read(target)
                            })
                            .await
                            .unwrap_or_else(|_| Err("The child transcript cannot be read".into()));
                            if let Some(writer) = out.upgrade() {
                                let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                            }
                        });
                    }
                    (Err(error), _) => {
                        let _ = writer.send(to_line(&AgentLine::HostReply { id, result: Err(error) }));
                    }
                    _ => {
                        let result = Err("Child transcripts are busy; try again".into());
                        let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                    }
                }
            }
            ClientLine::Host { id, call, args } if call == mu_front::host::agent_message::SEND => {
                let request = mu_front::host::agent_message::authorize(conn.wire, role == Role::Control)
                    .and_then(|()| self.session.clone().ok_or_else(|| "No active sender session".into()));
                match request {
                    Ok(sender) => {
                        let out = writer.downgrade();
                        let cwd = self.cwd.clone();
                        tokio::task::spawn_local(async move {
                            let result = tokio::task::spawn_blocking(move || agent_message::send(&sender, &cwd, args))
                                .await
                                .unwrap_or_else(|_| Err("Delivery was not confirmed".into()));
                            if let Some(writer) = out.upgrade() {
                                let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                            }
                        });
                    }
                    Err(error) => {
                        let _ = writer.send(to_line(&AgentLine::HostReply { id, result: Err(error) }));
                    }
                }
            }
            ClientLine::Host { id, call, args } if call == mu_front::host::context::CONTEXT_CHANGE => {
                match mu_tui::host::context::mobile_change(self.cwd.clone(), args, conn.wire, role == Role::Control) {
                    mu_tui::host::Answer::Ready(result) => {
                        let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                    }
                    mu_tui::host::Answer::Pending(pending) => {
                        let cmd = self.cmd.clone();
                        let out = writer.downgrade();
                        tokio::task::spawn_local(async move {
                            let result = pending.await;
                            if result.is_ok() {
                                let _ = cmd.send(Command::ReloadContext);
                            }
                            if let Some(writer) = out.upgrade() {
                                let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                            }
                        });
                    }
                }
            }
            ClientLine::Host { id, call, args } if call == "take" => {
                if self.hosted.is_some() {
                    let result = Err("a terminal hosts this session: take it there".to_string());
                    let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                    return;
                }
                tokio::task::spawn_local(async move {
                    let result = take(args).await;
                    let _ = writer.send(to_line(&AgentLine::HostReply { id, result }));
                });
            }
            ClientLine::TunnelOpen { id, session } => {
                if role == Role::Control {
                    self.open_tunnel(conn_id, id, &session, writer);
                } else {
                    let error = Some("only the controlling connection opens a tunnel".to_string());
                    let _ = writer.send(to_line(&AgentLine::TunnelClose { id, error }));
                }
            }
            ClientLine::TunnelLine { id, line } => {
                if let (Role::Control, Some(tx)) = (role, self.tunnels.get(&(conn_id, id))) {
                    let _ = tx.send(line);
                }
            }
            ClientLine::TunnelClose { id } => {
                if role == Role::Control {
                    self.tunnels.remove(&(conn_id, id));
                }
            }
            ClientLine::Host { id, call, args }
                if call == SESSION_ACTION
                    && mu_base::lifecycle::call_error(&call, conn.wire, role == Role::Control).is_none()
                    && self.holds(&args) =>
            {
                self.act_here(id, args, writer);
            }
            ClientLine::Host { id, call, args } => {
                let reply = move |result| to_line(&AgentLine::HostReply { id, result });
                if role != Role::Control && mu_front::host::context::mutation(&call) {
                    let _ = writer.send(reply(Err("only a controlling attachment can change context trust".into())));
                    return;
                }
                if let Some(error) = mu_front::host::usage::wire_error(&call, conn.wire)
                    .or_else(|| mu_base::lifecycle::call_error(&call, conn.wire, role == Role::Control))
                    .or_else(|| mu_front::host::onboarding::call_error(&call, conn.wire, role == Role::Control))
                {
                    let _ = writer.send(reply(Err(error)));
                    return;
                }
                let (push, mut pushed) = unbounded_channel();
                let answer = mu_tui::host::call_with_push(self.host.as_ref(), &call, args, push);
                let out = writer.downgrade();
                tokio::task::spawn_local(async move {
                    let send = |line| {
                        if let Some(writer) = out.upgrade() {
                            let _ = writer.send(line);
                        }
                    };
                    let forward =
                        |p: mu_tui::host::Pushed| send(to_line(&AgentLine::Pushed { name: p.name, data: p.data }));
                    let result = match answer {
                        mu_tui::host::Answer::Ready(r) => r,
                        mu_tui::host::Answer::Pending(mut fut) => loop {
                            tokio::select! {
                                Some(p) = pushed.recv() => forward(p),
                                r = &mut fut => break r,
                            }
                        },
                    };
                    // A call may push before replying and its background work may continue after the reply.
                    while let Ok(p) = pushed.try_recv() {
                        forward(p);
                    }
                    send(reply(result));
                    while let Some(p) = pushed.recv().await {
                        forward(p);
                    }
                });
            }
        }
    }
}

/// A hosted session starts listening once it has a session file.
pub async fn observe(h: Hosted) {
    let (answers, mut local_answers) = unbounded_channel();
    let mut server = Server::new(h.host, h.cmd, MuAgent::default(), MuNotify::default());
    server.schedule = h.schedule;
    server.local = Some(Terminal::new(h.ui, answers));
    server.hosted = Some(ClientInfo {
        host: mu_common::host::name(),
        since: jiff::Timestamp::now().as_second(),
        client_id: None,
        observer: false,
    });
    let mut events = h.events;
    let mut presence = h.presence;
    let (inbox_tx, mut inbox) = unbounded_channel::<Inbox>();
    let mut next_id = 0u64;
    loop {
        server.sync_push();
        let push_at = server.push.deadline();
        tokio::select! {
            Some(active) = presence.recv() => server.push.presence(LOCAL_PRESENCE, active),
            () = async {
                match push_at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => server.push.expire(),
            e = events.recv() => match e {
                None => break,
                Some(e) => {
                    let exit = matches!(e, AgentEvent::Exit);
                    if let Some(copy) = server.local.as_ref().and_then(|ui| ui.forward(e))
                        && let Some(path) = server.on_event(copy)
                    {
                        let _ = server.bind(&path);
                    }
                    if exit { break; }
                }
            },
            Some(answer) = local_answers.recv() => {
                if let WireCommand::Dropped { id } = answer {
                    server.decline(id, 0);
                    continue;
                }
                let (_, line) = server.catchup.command_from(answer, &mu_common::host::name());
                if let Some(line) = line {
                    server.broadcast(&line);
                }
            }
            accepted = async {
                match &server.listener {
                    Some(l) => l.accept().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok((stream, _)) = accepted {
                    next_id += 1;
                    tokio::task::spawn_local(connection(next_id, stream, inbox_tx.clone()));
                }
            }
            Some(m) = inbox.recv() => match m {
                Inbox::Joined { id, hello, writer, written } => server.join(id, hello, writer, written),
                Inbox::Line(id, line) => server.on_line(id, line),
                Inbox::Closed(id) => server.drop_conn(id),
            },
            lines = server.catchup.canceled() => for line in &lines {
                server.broadcast(line);
                server.deliver_local(line);
            },
        }
        server.declined.retain(|id, _| server.catchup.has_request(*id));
        server.sync_asking();
    }
    if let Some(socket) = &server.socket {
        let _ = std::fs::remove_file(socket);
    }
    server.broadcast(&event_line(WireEvent::Event(AgentEvent::Exit)));
    close(std::mem::take(&mut server.conns)).await;
}

/// Ends the connections: each writes what it holds, for `CLOSE_WAIT` at most.
async fn close(conns: Vec<Conn>) {
    let deadline = tokio::time::Instant::now() + CLOSE_WAIT;
    for c in conns {
        drop(c.writer);
        let _ = tokio::time::timeout_at(deadline, c.written).await;
    }
}

/// One accepted connection. The client's hello gets a readable answer when the wire numbers differ;
/// otherwise it says who the client is. Lines go to the loop; writes come from a channel.
async fn connection(id: u64, stream: UnixStream, inbox: UnboundedSender<Inbox>) {
    let (read, mut write) = stream.into_split();
    let mut lines = WireReader::new(read, MAX_LINE);
    let limit = std::time::Duration::from_secs(10);
    let hello = tokio::time::timeout(limit, lines.next_frame()).await;
    let Ok(Ok(ReadFrame::Value(v))) = hello else { return };
    let hello = match serde_json::from_value::<ClientLine>(v) {
        Ok(ClientLine::Hello {
            wire,
            min_wire,
            host,
            client,
            role,
            attend,
            host_only,
            history,
            snapshot,
            history_checkpoint,
            deferred_tools,
            codec,
            ..
        }) => {
            let (client_min, client_max) = hello_range(wire, min_wire);
            let refusal = match negotiate_wire(MIN_WIRE, WIRE, client_min, client_max) {
                Ok(wire) if !host_only => Ok(Hello {
                    wire,
                    client,
                    host,
                    role,
                    attend,
                    history,
                    snapshot: snapshot && wire >= SNAPSHOT_WIRE,
                    history_checkpoint: history_checkpoint.filter(|_| wire >= HISTORY_CHECKPOINT_WIRE),
                    deferred_tools: deferred_tools && wire >= STORED_TOOLS_WIRE,
                    codec: negotiate_codec(wire, codec.as_deref()),
                }),
                Ok(_) => {
                    Err("this is an agent, not a host process: connect to `mu host --stdio` for host calls".to_string())
                }
                Err(e) => Err(e.to_string()),
            };
            match refusal {
                Ok(hello) => hello,
                Err(why) => {
                    let _ = write.write_all(format!("{}\n", to_line(&AgentLine::Error(why))).as_bytes()).await;
                    // Closing with the client's next bytes unread would reset the connection and could drop the answer.
                    let _ = write.shutdown().await;
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                        while matches!(
                            lines.next_frame().await,
                            Ok(ReadFrame::Value(_) | ReadFrame::Bad(_) | ReadFrame::Oversized)
                        ) {}
                    })
                    .await;
                    return;
                }
            }
        }
        _ => return,
    };
    let use_deflate = hello.codec.as_deref() == Some(CODEC_V1);
    if use_deflate {
        lines.enable_deflate_v1(Direction::ClientToAgent);
    }
    let (writer, mut out) = unbounded_channel::<String>();
    let (done, written) = oneshot::channel();
    if inbox.send(Inbox::Joined { id, hello, writer, written }).is_err() {
        return;
    }
    tokio::task::spawn_local(async move {
        let mut wire = WireWriter::new(write);
        if use_deflate {
            let Some(first) = out.recv().await else {
                let _ = wire.shutdown().await;
                let _ = done.send(());
                return;
            };
            if wire.send_json(&first).await.is_err() {
                let _ = wire.shutdown().await;
                let _ = done.send(());
                return;
            }
            wire.enable_deflate_v1();
        }
        'send: while let Some(line) = out.recv().await {
            let mut coalesce = wire.is_compressed() && is_coalesceable_json(&line);
            wire.queue_json(&line);
            while wire.pending_bytes() < BURST_FLUSH_BYTES {
                match out.try_recv() {
                    Ok(next) => {
                        coalesce = wire.is_compressed() && is_coalesceable_json(&next);
                        wire.queue_json(&next);
                    }
                    Err(_) => break,
                }
            }
            if coalesce && wire.pending_bytes() < COALESCE_MAX_BYTES {
                let deadline = tokio::time::Instant::now() + STREAM_COALESCE;
                loop {
                    tokio::select! {
                        () = tokio::time::sleep_until(deadline) => break,
                        next = out.recv() => match next {
                            Some(next) => {
                                let keep = is_coalesceable_json(&next);
                                wire.queue_json(&next);
                                if !keep || wire.pending_bytes() >= COALESCE_MAX_BYTES {
                                    break;
                                }
                            }
                            None => {
                                let _ = wire.flush().await;
                                break 'send;
                            }
                        }
                    }
                }
            }
            if wire.flush().await.is_err() {
                break;
            }
        }
        let _ = wire.shutdown().await;
        let _ = done.send(());
    });
    loop {
        match lines.next_frame().await {
            Ok(ReadFrame::Value(v)) => match decode_line::<ClientLine>(v) {
                Decoded::Line(line) => {
                    if inbox.send(Inbox::Line(id, line)).is_err() {
                        return;
                    }
                }
                Decoded::Unknown => {}
                Decoded::Malformed(e) => eprintln!("mu agent: unreadable line from the client: {e}"),
            },
            Ok(ReadFrame::Bad(e)) => eprintln!("mu agent: unreadable line from the client: {e}"),
            Ok(ReadFrame::Oversized) => {
                eprintln!("mu agent: line longer than {} MiB dropped", MAX_LINE >> 20);
            }
            Ok(ReadFrame::Eof) => break,
            Err(e) => {
                eprintln!("mu agent: unreadable stream from the client: {e}");
                break;
            }
        }
    }
    let _ = inbox.send(Inbox::Closed(id));
}

pub async fn run(init: Init) -> i32 {
    let Init { host, providers, cmd, mut ev, mut notices, resumed, config, notify, .. } = init;
    let (deferred_model, deferred_context_limit) = (init.deferred_model, init.deferred_context_limit);
    let mut server = Server::new(host, cmd, config, notify);
    server.last_cfg = providers.as_ref().map(|p| p.cfg());
    server.providers = providers;
    server.deferred_model = deferred_model;
    server.deferred_context_limit = deferred_context_limit;
    server.sealed = mu_common::sealed::is_initialised(&paths::profile_home());
    // Before the socket exists: whoever reads the first line may signal at once.
    let (mut term, mut hup, mut int) = {
        use tokio::signal::unix::{SignalKind, signal};
        match (signal(SignalKind::terminate()), signal(SignalKind::hangup()), signal(SignalKind::interrupt())) {
            (Ok(t), Ok(h), Ok(i)) => (t, h, i),
            _ => {
                eprintln!("mu agent: cannot install the signal handlers");
                let _ = server.cmd.send(Command::Exit);
                return 1;
            }
        }
    };
    if !resumed {
        let _ = server.cmd.send(Command::EnsureSession);
    }
    // The first status that names a session file: its id is the socket's.
    loop {
        match ev.recv().await {
            Some(AgentEvent::Exit) | None => return 1,
            Some(AgentEvent::Error(m)) if m.starts_with(mu_base::events::SESSION_CREATE_FAILED) => {
                eprintln!("mu agent: {m}");
                let _ = server.cmd.send(Command::Exit);
                return 1;
            }
            Some(e) => {
                if let Some(path) = server.on_event(e) {
                    if let Err(e) = server.bind(&path) {
                        eprintln!("mu agent: {e}");
                        let _ = server.cmd.send(Command::Exit);
                        return 1;
                    }
                    break;
                }
            }
        }
    }
    let (Some(session), Some(socket)) = (server.session.clone(), server.socket.clone()) else { return 1 };
    server.attend();
    println!("{}", serde_json::json!({"session": mu_session::session::list::id_of(&session), "socket": socket}));
    let detached = DETACHED.load(std::sync::atomic::Ordering::SeqCst);
    if detached {
        // The starter has what it needs and closes its end: later output goes to the log with stderr.
        let _ = std::io::Write::flush(&mut std::io::stdout());
        // SAFETY: both descriptors are open.
        unsafe { libc::dup2(2, 1) };
    }

    let (inbox_tx, mut inbox) = unbounded_channel::<Inbox>();
    let mut next_id = 0u64;
    let mut asked_to_stop = false;
    let schedule = server.schedule.clone();
    loop {
        server.sync_config();
        if !asked_to_stop {
            server.schedule_deliver();
        }
        server.sync_push();
        let expiry = server.next_expiry();
        let idle_at = server.idle_deadline();
        let push_at = server.push.deadline();
        tokio::select! {
            () = async {
                match push_at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => server.push.expire(),
            e = ev.recv() => match e {
                Some(AgentEvent::Exit) | None => break,
                Some(e) => {
                    // `/new` leaves the agent with no session until the first turn. An agent is found, attached to
                    // and stopped by its session's id, so it makes the new one at once.
                    if matches!(&e, AgentEvent::Status(s) if s.session_path.is_none()) && server.session.is_some() {
                        let _ = server.cmd.send(Command::EnsureSession);
                    }
                    if let Some(path) = server.on_event(e)
                        && let Err(err) = server.bind(&path)
                    {
                        eprintln!("mu agent: {err}");
                    }
                }
            },
            accepted = async {
                match &server.listener {
                    Some(l) => l.accept().await,
                    None => std::future::pending().await,
                }
            } => {
                if let Ok((stream, _)) = accepted {
                    next_id += 1;
                    tokio::task::spawn_local(connection(next_id, stream, inbox_tx.clone()));
                }
            }
            Some(m) = inbox.recv() => match m {
                Inbox::Joined { id, hello, writer, written } => server.join(id, hello, writer, written),
                Inbox::Line(id, line) => server.on_line(id, line),
                Inbox::Closed(id) => server.drop_conn(id),
            },
            lines = server.catchup.canceled() => for line in &lines {
                server.broadcast(line);
            },
            Some(n) = notices.recv() => eprintln!("mu agent: {n}"),
            () = schedule.wake(), if !asked_to_stop => { schedule.mark_due(Instant::now()); },
            () = async {
                match expiry {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => server.expire(),
            () = async {
                match idle_at {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => server.stop_if_idle(),
            _ = term.recv() => stop(&mut asked_to_stop, &server.cmd, 143),
            _ = hup.recv() => {
                if !detached {
                    stop(&mut asked_to_stop, &server.cmd, 129);
                }
            }
            _ = int.recv() => stop(&mut asked_to_stop, &server.cmd, 130),
        }
        server.declined.retain(|id, _| server.catchup.has_request(*id));
        server.attend();
    }
    if let Some(socket) = &server.socket {
        let _ = std::fs::remove_file(socket);
    }
    // The clients learn the agent ended, unless a restart follows: they reconnect to the new agent then.
    let restarting = owner::restart_marker(&session).is_some_and(|m| std::fs::remove_file(m).is_ok());
    if !restarting {
        server.broadcast(&event_line(WireEvent::Event(AgentEvent::Exit)));
    }
    close(std::mem::take(&mut server.conns)).await;
    0
}

/// The first signal ends the agent the proper way (jobs, hooks, plugins); a second means it is stuck.
fn stop(asked: &mut bool, cmd: &UnboundedSender<Command>, code: i32) {
    if *asked {
        super::state::shutdown();
        std::process::exit(code);
    }
    *asked = true;
    // Not only an exit: one waits for the turn in flight, which may wait on a question nobody answers. Cancelling
    // first ends the turn; when idle it does nothing.
    let _ = cmd.send(Command::Cancel);
    let _ = cmd.send(Command::Exit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::StatusSnapshot;
    use mu_front::host::{HostInfo, remote::RemoteHost};

    #[tokio::test]
    async fn attached_observer_can_read_its_child_but_cannot_stop_it() {
        use mu_base::events::{JobKind, SubagentState, SubagentStatus};
        use mu_base::message::Message;
        use mu_front::host::work_inspection::{CHILD_TRANSCRIPT, CHILD_TRANSCRIPT_WIRE};
        use mu_session::session::file::SessionFile;
        use serde_json::json;

        tokio::task::LocalSet::new()
            .run_until(async {
                let cwd = mu_testutil::tmp();
                mu_testutil::home();
                let parent = SessionFile::create(cwd.path(), None).unwrap();
                let mut child = SessionFile::create(cwd.path(), Some(&parent.path)).unwrap();
                child.message(&Message::user("Check the workspace build"));
                let (cmd, mut commands) = unbounded_channel();
                let host = RemoteHost::new(HostInfo::default());
                let mut server = Server::new(host, cmd, MuAgent::default(), MuNotify::default());
                server.session = Some(parent.path.clone());
                let (writer, mut reader) = unbounded_channel();
                let hello = Hello {
                    wire: CHILD_TRANSCRIPT_WIRE,
                    client: "phone".into(),
                    host: String::new(),
                    role: Role::Observe,
                    attend: false,
                    history: History::None,
                    snapshot: false,
                    history_checkpoint: None,
                    deferred_tools: false,
                    codec: None,
                };
                server.join(1, hello, writer, oneshot::channel().1);
                let job = SubagentStatus {
                    name: "review".into(),
                    agent: "reviewer".into(),
                    tools: 0,
                    last: String::new(),
                    kind: JobKind::Subagent,
                    cwd: cwd.path().into(),
                    task: String::new(),
                    state: SubagentState::Running,
                    started: std::time::UNIX_EPOCH,
                    ended: None,
                    delivered: false,
                    note: None,
                    session: Some(child.path.clone()),
                    model: None,
                    ports: vec![],
                    call: None,
                    result_line: None,
                };
                server.on_event(AgentEvent::Jobs(vec![job.clone()]));
                server.on_line(1, ClientLine::Command(WireCommand::Command(Command::KillJobs(Some("review".into())))));
                assert!(commands.try_recv().is_err());
                server.on_line(
                    1,
                    ClientLine::Host {
                        id: 7,
                        call: CHILD_TRANSCRIPT.into(),
                        args: json!({"name":"review","started_ms":0}),
                    },
                );
                let data = tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        let line = reader.recv().await.unwrap();
                        if let Ok(AgentLine::HostReply { id: 7, result }) = mu_base::wire::from_line(&line) {
                            break result.unwrap();
                        }
                    }
                })
                .await
                .unwrap();
                assert_eq!(data["rows"][0]["text"], "Check the workspace build");

                // A passive observer doesn't keep the agent alive, but the running child does.
                server.idle_stop = Some(Duration::ZERO);
                server.attend();
                server.stop_if_idle();
                assert!(commands.try_recv().is_err());
                server.on_event(AgentEvent::Jobs(vec![SubagentStatus { state: SubagentState::Done, ..job }]));
                server.attend();
                server.stop_if_idle();
                assert!(matches!(commands.try_recv(), Ok(Command::Exit)));
            })
            .await;
    }

    #[tokio::test]
    async fn a_receipt_waits_for_the_agent_to_admit_the_message() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let (cmd, mut commands) = unbounded_channel();
                let mut server =
                    Server::new(RemoteHost::new(HostInfo::default()), cmd, MuAgent::default(), MuNotify::default());
                let (writer, mut reader) = unbounded_channel();
                let hello = Hello {
                    wire: RECEIPT_WIRE,
                    client: "phone".into(),
                    host: String::new(),
                    role: Role::Control,
                    attend: false,
                    history: History::None,
                    snapshot: false,
                    history_checkpoint: None,
                    deferred_tools: false,
                    codec: None,
                };
                server.join(1, hello, writer, oneshot::channel().1);
                while reader.try_recv().is_ok() {}
                let message = |id| ClientLine::Message { id, command: Command::Prompt("hi".into()) };
                for (id, accepted) in [(1, false), (2, true)] {
                    server.on_line(1, message(id));
                    // A resend while the first is unanswered runs nothing.
                    server.on_line(1, message(id));
                    let Command::Submit(call) = commands.try_recv().unwrap().split_origin().1 else {
                        panic!("not a submit")
                    };
                    assert!(commands.try_recv().is_err() && reader.try_recv().is_err());
                    call.reply.send(accepted).unwrap();
                    for _ in 0..2 {
                        let line = tokio::time::timeout(Duration::from_secs(5), reader.recv()).await.unwrap().unwrap();
                        assert!(matches!(
                            mu_base::wire::from_line::<AgentLine>(&line),
                            Ok(AgentLine::Receipt { id: got, accepted: a }) if got == id && a == accepted
                        ));
                    }
                }
                server.on_line(1, message(1));
                assert!(reader.try_recv().unwrap().contains("false") && commands.try_recv().is_err());
            })
            .await;
    }

    #[test]
    fn a_taken_draft_waits_for_the_same_client_across_a_disconnect() {
        let (cmd, mut commands) = unbounded_channel();
        let mut server =
            Server::new(RemoteHost::new(HostInfo::default()), cmd, MuAgent::default(), MuNotify::default());
        fn join(
            server: &mut Server,
            id: u64,
            client: &str,
            role: Role,
        ) -> tokio::sync::mpsc::UnboundedReceiver<String> {
            let (writer, reader) = unbounded_channel();
            let hello = Hello {
                wire: 45,
                client: client.into(),
                host: String::new(),
                role,
                attend: false,
                history: History::None,
                snapshot: false,
                history_checkpoint: None,
                deferred_tools: false,
                codec: None,
            };
            server.join(id, hello, writer, oneshot::channel().1);
            reader
        }
        let _first = join(&mut server, 1, "phone", Role::Control);
        server.on_line(1, ClientLine::Command(WireCommand::Command(Command::TakeNewestQueued(1))));
        assert!(matches!(commands.try_recv().unwrap().split_origin(), (Some(1), Command::TakeNewestQueued(1))));
        server.drop_conn(1);
        server.on_event(
            AgentEvent::QueueTaken { id: 1, input: Some("private restored draft".into()) }.to_origin(Some(1)),
        );
        let receives_draft = |reader: &mut tokio::sync::mpsc::UnboundedReceiver<String>| {
            std::iter::from_fn(|| reader.try_recv().ok()).any(|line| line.contains("private restored draft"))
        };
        assert!(!receives_draft(&mut join(&mut server, 2, "tablet", Role::Control)));
        assert!(!receives_draft(&mut join(&mut server, 3, "phone", Role::Observe)));
        assert!(receives_draft(&mut join(&mut server, 4, "phone", Role::Control)));
        server.on_line(4, ClientLine::Command(WireCommand::Command(Command::AcceptQueuedDraft(1))));
        assert!(!receives_draft(&mut join(&mut server, 5, "phone", Role::Control)));
    }

    #[test]
    fn rewind_refreshes_attached_snapshots_without_sharing_the_restored_draft() {
        use mu_base::config::Configs;
        use mu_base::events::{REWIND_SNAPSHOT, REWIND_WIRE};
        use mu_base::message::Message;
        use mu_base::wire::{SnapshotPage, from_line};
        use mu_provider::provider::{
            client::Providers,
            endpoint::{GatewaySource, start_fn},
        };
        use mu_session::session::file::SessionFile;

        let mut file = SessionFile::create(mu_testutil::home(), None).unwrap();
        file.message(&Message::user("kept"));
        let reply = serde_json::from_value(serde_json::json!({
            "role": "assistant", "content": [{"type": "text", "text": "reply"}],
            "api": "a", "provider": "p", "model": "m", "stopReason": "stop", "timestamp": 0,
            "usage": {"input": 10}
        }))
        .unwrap();
        file.message(&reply);
        let point = file.message(&Message::user("returned only to the initiating client")).unwrap();
        let (cmd, mut commands) = unbounded_channel();
        let host = RemoteHost::new(HostInfo::default());
        let gateway = GatewaySource::new(start_fn(|| async { Err("no gateway in tests".into()) }));
        let providers = Providers::for_tests(Rc::new(Configs::default()), gateway);
        let mut server = Server::new(host, cmd, MuAgent::default(), MuNotify::default());
        server.providers = Some(Rc::new(providers));
        server.session = Some(file.path.clone());
        let [mut control, mut observer, mut older] =
            [(1, Role::Control, USAGE_WIRE), (2, Role::Observe, USAGE_WIRE - 1), (3, Role::Observe, REWIND_WIRE - 1)]
                .map(|(id, role, wire)| {
                    let (writer, mut reader) = unbounded_channel();
                    let hello = Hello {
                        wire,
                        client: id.to_string(),
                        host: String::new(),
                        role,
                        attend: false,
                        history: History::None,
                        snapshot: true,
                        history_checkpoint: None,
                        deferred_tools: false,
                        codec: None,
                    };
                    server.join(id, hello, writer, oneshot::channel().1);
                    while reader.try_recv().is_ok() {}
                    reader
                });

        let rewind = || ClientLine::Command(WireCommand::Command(Command::Rewind(point.clone())));
        server.on_line(2, rewind());
        assert!(commands.try_recv().is_err());
        server.on_line(1, rewind());
        assert!(matches!(commands.try_recv().unwrap().split_origin(), (Some(1), Command::Rewind(id)) if id == point));
        file.rewind_before(&point).unwrap();
        server.on_event(AgentEvent::Rewound);
        server.on_event(AgentEvent::QueuePopped("returned only to the initiating client".into()).to_origin(Some(1)));

        for (reader, shows_usage) in [(&mut control, true), (&mut observer, false)] {
            let line = from_line::<AgentLine>(&reader.try_recv().unwrap()).unwrap();
            let AgentLine::Pushed { name, data } = line else { panic!("expected a replacement snapshot") };
            assert_eq!(name, REWIND_SNAPSHOT);
            let page: SnapshotPage = serde_json::from_value(data).unwrap();
            assert_eq!(page.blocks.iter().flatten().any(|e| matches!(e, AgentEvent::UsageLine { .. })), shows_usage);
            let prompts = page.blocks.into_iter().flatten().filter_map(|event| match event {
                AgentEvent::UserPrompt { text, .. } => Some(text),
                _ => None,
            });
            assert_eq!(prompts.collect::<Vec<_>>(), ["kept"]);
        }
        assert!(matches!(
            from_line::<AgentLine>(&control.try_recv().unwrap()).unwrap(),
            AgentLine::Event(WireEvent::Event(AgentEvent::QueuePopped(input)))
                if input.text == "returned only to the initiating client"
        ));
        assert!(observer.try_recv().is_err());
        assert!(older.try_recv().is_err());
    }

    fn server() -> (Server, UnboundedReceiver<Command>) {
        let (cmd, commands) = unbounded_channel();
        (Server::new(RemoteHost::new(HostInfo::default()), cmd, MuAgent::default(), MuNotify::default()), commands)
    }

    /// Joins a connection that has said hello on `wire`; the receivers keep its writer open.
    fn join(server: &mut Server, id: u64, wire: u32, role: Role) -> (UnboundedReceiver<String>, oneshot::Sender<()>) {
        let (writer, lines) = unbounded_channel();
        let (done, written) = oneshot::channel();
        let hello = Hello {
            wire,
            client: format!("client-{id}"),
            host: "phone".into(),
            role,
            attend: true,
            history: History::None,
            snapshot: false,
            history_checkpoint: None,
            deferred_tools: false,
            codec: None,
        };
        server.join(id, hello, writer, written);
        (lines, done)
    }

    fn presence(server: &mut Server, id: u64, active: bool) {
        server.on_line(id, ClientLine::Command(WireCommand::Presence(active)));
    }

    #[tokio::test]
    async fn presence_never_reaches_the_agent() {
        let (mut server, mut commands) = server();
        let _controller = join(&mut server, 1, WIRE, Role::Control);
        presence(&mut server, 1, true);
        server.on_line(1, ClientLine::Command(WireCommand::Command(Command::Presence(false))));
        let _observer = join(&mut server, 2, WIRE, Role::Observe);
        presence(&mut server, 2, true);
        let _old = join(&mut server, 3, PRESENCE_WIRE - 1, Role::Control);
        presence(&mut server, 3, true);
        server.on_line(1, ClientLine::Command(WireCommand::Command(Command::Retry)));
        assert!(matches!(commands.try_recv(), Ok(Command::Retry)), "only the real command went on");
        assert!(commands.try_recv().is_err(), "presence is consumed by the server");
    }

    #[tokio::test]
    async fn a_connection_that_closes_or_loses_control_clears_its_presence_without_error() {
        let (mut server, _commands) = server();
        let _one = join(&mut server, 1, WIRE, Role::Control);
        presence(&mut server, 1, true);
        server.drop_conn(1);
        assert!(server.conns.is_empty());
        presence(&mut server, 1, true);
        let _two = join(&mut server, 2, WIRE, Role::Control);
        let _three = join(&mut server, 3, WIRE, Role::Control);
        server.release_requests(0);
        presence(&mut server, 2, true);
        server.drop_conn(2);
        server.drop_conn(3);
        assert!(server.conns.is_empty());
    }

    #[test]
    fn push_waits_for_terminal_input_not_just_an_open_pty_and_jobs_prevent_idle() {
        let (mut server, _commands) = server();
        let (input, _keys) = unbounded_channel();
        let (reply, _rx) = tokio::sync::oneshot::channel();
        server.on_event(AgentEvent::PtyOpen { id: "call".into(), input, reply });
        assert_eq!(server.push_state(), (true, false));
        server.note(&AgentEvent::PtyWaiting { id: "call".into(), waiting: true });
        assert_eq!(server.push_state(), (true, true));
        server.note(&AgentEvent::PtyWaiting { id: "call".into(), waiting: false });
        assert_eq!(server.push_state(), (true, false));
        let (mut server, _commands) = self::server();
        server.jobs_active = true;
        assert_eq!(server.push_state(), (true, false));
        server.jobs_active = false;
        assert_eq!(server.push_state(), (false, false));
    }

    #[tokio::test]
    async fn the_hosting_terminals_presence_is_split_from_its_commands_in_order() {
        let (terminal, from_terminal) = unbounded_channel();
        let (agent, mut to_agent) = unbounded_channel();
        let (pulses, mut seen) = unbounded_channel();
        terminal.send(Command::Retry).unwrap();
        terminal.send(Command::Presence(true)).unwrap();
        terminal.send(Command::Presence(false)).unwrap();
        terminal.send(Command::Cancel).unwrap();
        drop(terminal);
        split_presence(from_terminal, agent, pulses).await;
        assert!(matches!(to_agent.recv().await, Some(Command::Retry)));
        assert!(matches!(to_agent.recv().await, Some(Command::Cancel)));
        assert!(to_agent.recv().await.is_none(), "presence was not forwarded to the agent");
        assert_eq!((seen.recv().await, seen.recv().await), (Some(true), Some(false)));
    }

    #[test]
    fn retained_history_never_calls_the_loader_and_replays_the_live_turn_and_requests() {
        let (cmd, _commands) = unbounded_channel();
        let host = RemoteHost::new(HostInfo::default());
        let mut server = Server::new(host, cmd, MuAgent::default(), MuNotify::default());
        let (reply, _answer) = oneshot::channel();
        for event in [
            AgentEvent::TurnMark { leaf: Some("stored-leaf".into()) },
            AgentEvent::TurnStart,
            AgentEvent::Text("live output".into()),
            AgentEvent::Status(StatusSnapshot::default()),
            AgentEvent::Ask { questions: Vec::new(), reply },
        ] {
            server.catchup.event(event);
        }
        let lines = server.catch_up_recent(true, false, |_| panic!("retained history read the session file"));
        let lines: Vec<AgentLine> = lines.iter().map(|line| mu_base::wire::from_line(line).unwrap()).collect();
        assert!(matches!(
            lines.as_slice(),
            [AgentLine::Event(WireEvent::Event(AgentEvent::TurnMark { leaf })),
             AgentLine::Event(WireEvent::Event(AgentEvent::TurnStart)),
             AgentLine::Event(WireEvent::Event(AgentEvent::Text(text))), ..,
             AgentLine::Event(WireEvent::Pending { ids }),
             AgentLine::Event(WireEvent::Ask { id, .. }),
             AgentLine::Event(WireEvent::CaughtUp)]
            if leaf.as_deref() == Some("stored-leaf") && text == "live output" && ids.as_slice() == [*id]
        ));
        assert!(lines.iter().any(|line| matches!(line, AgentLine::Event(WireEvent::Event(AgentEvent::Status(_))))));
    }

    #[test]
    fn a_stored_tool_notice_reaches_only_clients_that_read_it_live_and_in_the_replay() {
        let (cmd, _commands) = unbounded_channel();
        let host = RemoteHost::new(HostInfo::default());
        let mut server = Server::new(host, cmd, MuAgent::default(), MuNotify::default());
        for event in [AgentEvent::TurnMark { leaf: None }, AgentEvent::TurnStart] {
            server.catchup.event(event);
        }
        let stored = || AgentEvent::ToolStored { id: "t1".into(), entry: "e1".into() };
        server.on_event(stored());
        let mut join = |id: u64, wire: u32| {
            let (writer, reader) = unbounded_channel();
            let hello = Hello {
                wire,
                client: format!("c{id}"),
                host: String::new(),
                role: Role::Observe,
                attend: false,
                history: History::Recent(0),
                snapshot: false,
                history_checkpoint: None,
                deferred_tools: false,
                codec: None,
            };
            server.join(id, hello, writer, oneshot::channel().1);
            reader
        };
        let mut current = join(1, STORED_TOOLS_WIRE);
        let mut older = join(2, STORED_TOOLS_WIRE - 1);
        server.on_event(stored());
        let count = |reader: &mut UnboundedReceiver<String>| {
            std::iter::from_fn(|| reader.try_recv().ok()).filter(|line| is_tool_stored(line)).count()
        };
        assert_eq!(count(&mut current), 2, "the replay and the live notice");
        assert_eq!(count(&mut older), 0);
    }
}
