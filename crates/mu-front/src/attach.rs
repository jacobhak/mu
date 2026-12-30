//! The client's half of an attach to a `mu agent` that a `Link` reaches: the shell command of
//! `mu --attach COMMAND`, or of a take-over's nested client.
//!
//! The command's process has stdin and stdout piped: they carry the wire stream (see `mu_base::wire`),
//! plain JSON lines or negotiated `deflate-v1` frames after the hello, unencrypted, so the stream is as
//! private as whatever the command runs over. stderr
//! lines are shown as notices. The UI runs as it does in one process, over a `RemoteHost` and the
//! client adapter. When the connection drops the UI stays up and says so; the command is run again
//! at once, backing off on repeated loss. The agent's catch-up repaints the conversation. The agent ending and
//! `/detach` end the client for good. Clients share a session: each connects as `Control`. An older agent
//! that already has another client answers `Busy`: the client then watches (`Observe`) with a notice that the
//! agent has to be restarted to send, and never takes the session.

use crate::host::remote::{RemoteHost, Wish};
use crate::host::{HostInfo, Tunnel, TunnelIn};
use crate::unlock::{self, Calls, Terminal};
use mu_base::events::{AgentEvent, Answer, AskOption, AskQuestion, Command, WITHDRAW_WIRE};
use mu_base::live::ClientInfo;
use mu_base::message::UserInput;
use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
use mu_base::wire::{
    AgentLine, CODEC_V1, ClientAdapter, ClientLine, Decoded, HISTORY_CHECKPOINT, HISTORY_CHECKPOINT_WIRE, History,
    Incoming, MIN_WIRE, PRESENCE_WIRE, RECEIPT_WIRE, Role, WIRE, WireCommand, WireMismatch, decode_line, hello_range,
    negotiate_codec, negotiate_wire,
};
use mu_common::paths::Home;
use mu_common::rpc::MAX_LINE;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command as Process};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zeroize::Zeroizing;

const HELLO_WAIT: Duration = Duration::from_secs(30);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// How long a connection must last for its loss to be answered at once again, not backed off.
const STABLE_CONNECTION: Duration = Duration::from_secs(10);

/// The pause after an attempt made with `pause` before it.
fn longer(pause: Duration) -> Duration {
    if pause.is_zero() { FIRST_PAUSE } else { (pause * 2).min(LONGEST_PAUSE) }
}

pub const RECONNECT_NOTICE: &str = "connection lost; reconnecting";

pub fn reconnect_notice(pause: Duration, how: &str) -> String {
    if pause.is_zero() {
        return format!("{RECONNECT_NOTICE}…");
    }
    format!("{RECONNECT_NOTICE} in {}s · {how}", pause.as_secs())
}

/// Who this client is to an agent: the same across its connections, so a lost one's successor is not
/// taken for another client. `version` is what it says of itself in the hello.
pub struct Who {
    pub host: String,
    pub client: String,
    pub version: String,
}

#[derive(Clone, Copy)]
pub struct Join {
    pub reconnect: bool,
    pub take: bool,
    /// `Control` acts on the session; `Observe` only watches it.
    pub role: Role,
    /// Whether this client notifies its user itself (the agent leaves a waiting request to it).
    pub attend: bool,
    /// The link is to a host process (`mu host --stdio`), which answers host calls and holds no session.
    pub host_only: bool,
    /// How much conversation the agent sends this connection (`History::None` for one that only follows it).
    pub history: History,
    /// Ask for the stored part of the catch-up with ordinary tool results as deferred stubs (wire 59).
    pub deferred_tools: bool,
}

pub enum Refused {
    /// Another client has the session.
    Busy {
        host: String,
        since: i64,
    },
    Failed(String),
    /// The agent and this client share no wire: which one is behind.
    Wire(WireMismatch),
}

impl From<String> for Refused {
    fn from(e: String) -> Self {
        Refused::Failed(e)
    }
}

/// What the client's connection runs each time it connects: a shell command that is a raw pipe to an
/// agent (`mu attach --stdio ID` somewhere), and the SSH key that unlocks the agent's sealed state.
#[derive(Clone)]
pub struct Link {
    pub command: String,
    pub state_key: PathBuf,
    /// The profile the command runs under, whatever the process's environment says.
    pub home: Home,
    agent_command: Option<String>,
}

impl Link {
    pub fn new(home: &Home, command: String, state_key: Option<PathBuf>) -> Self {
        let state_key = state_key.unwrap_or_else(|| mu_common::paths::home().join(".ssh/id_ed25519"));
        Self { command, state_key, home: home.clone(), agent_command: None }
    }

    /// A known `mu` executable's attach link follows the session a running agent moves to.
    pub fn to_agent(home: &Home, executable: &Path, id: &str) -> Self {
        let prefix = format!("{} attach --stdio", mu_common::text::sh_quote(&executable.to_string_lossy()));
        let mut link = Self::new(home, String::new(), None);
        link.agent_command = Some(prefix);
        link.retarget(id);
        link
    }

    fn retarget(&mut self, id: &str) {
        if let Some(prefix) = &self.agent_command {
            self.command = format!("{prefix} {}", mu_common::text::sh_quote(id));
        }
    }

    fn describe(&self) -> String {
        format!("`{}`", self.command)
    }

    fn process(&self) -> Process {
        let mut p = self.home.tokio_command("/bin/sh");
        p.arg("-c")
            .arg(&self.command)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        p
    }
}

/// The link's stderr lines: kept for the error while the hello is awaited, shown as notices after.
type Stderr = Rc<RefCell<(Vec<String>, bool)>>;

/// The refusal for a link that ended before an agent answered: its stderr, which is the adapter's error.
async fn ended(child: &mut Child, task: tokio::task::JoinHandle<()>, seen: &Stderr, fallback: String) -> Refused {
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
    let lines = seen.borrow().0.join("\n");
    Refused::Failed(if lines.is_empty() { fallback } else { lines })
}

impl Conn {
    /// The next line from the other end, `None` once the stream has ended.
    pub async fn recv(&mut self) -> Option<AgentLine> {
        next_line(&mut self.backlog, &mut self.lines).await
    }
}

pub struct Conn {
    child: Child,
    lines: UnboundedReceiver<AgentLine>,
    pub out: UnboundedSender<ClientLine>,
    /// Set by the writer when it sends `Detach`: the end of the connection is then not a loss.
    detached: Rc<Cell<bool>>,
    /// Lines read ahead while a host call was awaited before the session loop started: served first.
    backlog: VecDeque<AgentLine>,
    /// What this connection is now: `Observe` for a watcher, or for a connection an older agent could not share.
    pub role: Role,
    /// The role this client asked for: a reconnect asks for it again.
    pub asked: Role,
    /// How much conversation it was asked for: a reconnect asks again for the same.
    pub history: History,
    /// Whether it was asked for deferred tool results: a reconnect asks again.
    pub deferred_tools: bool,
    /// The wire negotiated with the agent.
    pub wire: u32,
    process_token: Option<String>,
    /// `Some("")` opts in without a complete prefix to offer on the next hello.
    history_checkpoint: Option<String>,
    history_retained: bool,
    caught_up: bool,
    session_id: Option<String>,
    /// The connection that controls the session, as the agent last said.
    pub controller: Option<ClientInfo>,
}

/// `connect`, but an agent that answers `Busy` to a `Control` hello (one that does not share a session) is
/// joined as an observer instead, with a notice; the session is never taken.
pub async fn connect_shared(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
) -> Result<(Conn, HostInfo), Refused> {
    connect_shared_with_history(link, notices, who, join, None).await
}

async fn connect_shared_with_history(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
    checkpoint: Option<&str>,
) -> Result<(Conn, HostInfo), Refused> {
    match connect_with_history(link, notices, who, join, checkpoint).await {
        Err(Refused::Busy { .. }) if join.role == Role::Control && !join.take => {
            let observe = Join { role: Role::Observe, ..join };
            let (mut conn, info) = connect_with_history(link, notices, who, observe, checkpoint).await?;
            let _ = notices.send(RESTART_TO_SEND.into());
            conn.asked = join.role;
            Ok((conn, info))
        }
        other => other,
    }
}

/// Runs the link, says hello and waits for the agent's. Returns the connection and what the host told.
pub async fn connect(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
) -> Result<(Conn, HostInfo), Refused> {
    connect_with_history(link, notices, who, join, None).await
}

async fn connect_with_history(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
    checkpoint: Option<&str>,
) -> Result<(Conn, HostInfo), Refused> {
    let command = link.describe();
    let mut child = link.process().spawn().map_err(|e| format!("cannot run {command}: {e}"))?;
    let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("cannot reach the command's streams".to_string().into());
    };
    let seen: Stderr = Rc::default();
    let (to_notices, kept) = (notices.clone(), seen.clone());
    let stderr_task = tokio::task::spawn_local(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let mut k = kept.borrow_mut();
            if k.1 {
                let _ = to_notices.send(l);
            } else {
                k.0.push(l);
            }
        }
    });

    let mut wire_in = WireReader::new(stdout, MAX_LINE);
    let mut wire_out = WireWriter::new(stdin);
    let hello = ClientLine::Hello {
        wire: WIRE,
        min_wire: Some(MIN_WIRE),
        version: who.version.clone(),
        reconnect: join.reconnect,
        host: who.host.clone(),
        client: who.client.clone(),
        take: join.take,
        role: join.role,
        attend: join.attend,
        host_only: join.host_only,
        history: join.history,
        snapshot: false,
        history_checkpoint: checkpoint.map(str::to_owned),
        deferred_tools: join.deferred_tools,
        codec: Some(CODEC_V1.into()),
    };
    if let Err(e) = wire_out.send_line(&hello).await {
        return Err(ended(&mut child, stderr_task, &seen, format!("{command}: {e}")).await);
    }
    let answer = tokio::time::timeout(HELLO_WAIT, wire_in.next_frame())
        .await
        .map_err(|_| format!("{command} did not answer within {}s", HELLO_WAIT.as_secs()))?;
    let value = match answer {
        Ok(ReadFrame::Value(v)) => v,
        _ => {
            let none = format!("{command} ended without an answer from an agent");
            return Err(ended(&mut child, stderr_task, &seen, none).await);
        }
    };
    let (info, wire, process_token, history_retained, use_deflate) = match serde_json::from_value::<AgentLine>(value) {
        Ok(AgentLine::Hello { wire, min_wire, host, codec, .. }) => {
            let (agent_min, agent_max) = hello_range(wire, min_wire);
            let wire = negotiate_wire(agent_min, agent_max, MIN_WIRE, WIRE).map_err(Refused::Wire)?;
            let use_deflate = negotiate_codec(wire, codec.as_deref()).as_deref() == Some(CODEC_V1);
            let process_token = host["process_token"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            let history_retained = wire >= HISTORY_CHECKPOINT_WIRE
                && checkpoint.is_some_and(|s| !s.is_empty())
                && host["history_retained"].as_bool() == Some(true);
            let info = serde_json::from_value::<HostInfo>(host)
                .map_err(|e| format!("the agent's host facts are unreadable: {e}"))?;
            (info, wire, process_token, history_retained, use_deflate)
        }
        Ok(AgentLine::Busy { host, since }) => return Err(Refused::Busy { host, since }),
        Ok(AgentLine::Error(e)) => return Err(e.into()),
        _ => return Err(format!("{command} is not an agent's stream").into()),
    };
    if use_deflate {
        wire_in.enable_deflate_v1(Direction::AgentToClient);
        wire_out.enable_deflate_v1();
    }
    {
        let mut k = seen.borrow_mut();
        for l in k.0.drain(..) {
            let _ = notices.send(l);
        }
        k.1 = true;
    }

    let (lines_tx, lines) = unbounded_channel();
    let broken = notices.clone();
    tokio::task::spawn_local(async move {
        loop {
            match wire_in.next_frame().await {
                Ok(ReadFrame::Value(v)) => {
                    // A line of a newer agent that this build lacks is skipped, not a broken stream.
                    if let Decoded::Line(line) = decode_line::<AgentLine>(v)
                        && lines_tx.send(line).is_err()
                    {
                        return;
                    }
                }
                Ok(ReadFrame::Bad(e)) => {
                    let _ = broken.send(format!("a line of the stream from the agent is unreadable: {e}"));
                }
                Ok(ReadFrame::Oversized) => {
                    let _ = broken.send(format!("a line of the stream from the agent exceeded {} MiB", MAX_LINE >> 20));
                }
                Ok(ReadFrame::Eof) => return,
                Err(e) => {
                    let _ = broken.send(format!("the stream from the agent is unreadable: {e}"));
                    return;
                }
            }
        }
    });
    let (out, mut out_rx) = unbounded_channel::<ClientLine>();
    let detached = Rc::new(Cell::new(false));
    let marked = detached.clone();
    tokio::task::spawn_local(async move {
        while let Some(line) = out_rx.recv().await {
            if matches!(line, ClientLine::Detach) {
                marked.set(true);
            }
            if wire_out.send_client_line(&line).await.is_err() {
                return;
            }
        }
    });
    Ok((
        Conn {
            child,
            lines,
            out,
            detached,
            backlog: VecDeque::new(),
            role: join.role,
            asked: join.role,
            history: join.history,
            deferred_tools: join.deferred_tools,
            wire,
            process_token,
            history_checkpoint: checkpoint.map(|s| if history_retained { s } else { "" }.to_owned()),
            history_retained,
            caught_up: false,
            session_id: None,
            controller: None,
        },
        info,
    ))
}

pub enum End {
    /// The UI is done, or the agent ended, or the client left: nothing to reconnect.
    Over,
    Lost,
    /// The user asked for a new connection: made at once.
    Redo,
}

/// The commands that act on the session, which an observer cannot send.
fn takes_control(c: &Command) -> bool {
    !matches!(
        c,
        Command::Cancel
            | Command::Withdraw
            | Command::Stop
            | Command::Exit
            | Command::EnsureSession
            | Command::RefreshModel
            | Command::RefreshStatus
            | Command::RefreshTools
            | Command::ReloadContext
            | Command::ReloadConfig
            | Command::ListPlans
            | Command::ListRewind
            | Command::OpenPlan(_)
            | Command::Presence(_)
    )
}

const WATCHING: &str = "watching only: this connection does not send";
const RESTART_TO_SEND: &str = "Older agent: restart the agent to send from here.";

pub struct Wires {
    /// Where a reconnect's unlock asks for a passphrase: a UI that can ask (`UiTerminal`). `None` for one
    /// that cannot, which is then only told.
    pub secrets: Option<UnboundedSender<SecretAsk>>,
    pub host: Rc<RemoteHost>,
    pub adapter: ClientAdapter,
    pub replies: UnboundedReceiver<WireCommand>,
    pub commands: UnboundedReceiver<Command>,
    pub events: UnboundedSender<AgentEvent>,
}

async fn next_line(backlog: &mut VecDeque<AgentLine>, lines: &mut UnboundedReceiver<AgentLine>) -> Option<AgentLine> {
    match backlog.pop_front() {
        Some(l) => Some(l),
        None => lines.recv().await,
    }
}

/// How long the stream is read for after its command has exited.
const STREAM_END: Duration = Duration::from_secs(2);

struct Message {
    make: fn(UserInput) -> Command,
    input: UserInput,
}

impl Message {
    fn split(c: Command) -> Result<Self, Command> {
        let (make, input): (fn(UserInput) -> Command, _) = match c {
            Command::Prompt(i) => (Command::Prompt, i),
            Command::Steer(i) => (Command::Steer, i),
            Command::Interrupt(i) => (Command::Interrupt, i),
            Command::FollowUp(i) => (Command::FollowUp, i),
            other => return Err(other),
        };
        Ok(Self { make, input })
    }

    fn line(&self, id: u64, adapter: &ClientAdapter) -> ClientLine {
        let WireCommand::Command(command) = adapter.command((self.make)(self.input.clone())) else { unreachable!() };
        ClientLine::Message { id, command }
    }
}

/// One sequence per client, not per connection. Only user input can be retried.
#[derive(Default)]
struct Outbox {
    process_token: Option<String>,
    last: u64,
    waiting: std::collections::BTreeMap<u64, Message>,
}

impl Outbox {
    fn push(&mut self, message: Message) -> u64 {
        self.last += 1;
        self.waiting.insert(self.last, message);
        self.last
    }

    fn offline(&mut self, c: Command, events: &UnboundedSender<AgentEvent>) {
        // Presence is a pulse about now: it is not worth a notice and never queued.
        if matches!(c, Command::Presence(_)) {
            return;
        }
        let notice = if let Ok(message) = Message::split(c) {
            self.push(message);
            "Message queued until reconnect"
        } else {
            "not connected: waiting to reconnect"
        };
        let _ = events.send(AgentEvent::Notice(notice.into()));
    }

    fn send(&mut self, c: Command, conn: &Conn, w: &Wires) -> bool {
        if matches!(c, Command::Presence(_)) && conn.wire < PRESENCE_WIRE {
            return true;
        }
        let c = match c {
            Command::SetContextLimit(_) if conn.wire < mu_base::wire::CONTEXT_LIMIT_WIRE => {
                let notice = "Update and restart the host agent to use /context limit";
                let _ = w.events.send(AgentEvent::Notice(notice.into()));
                return true;
            }
            Command::Handoff if conn.wire < mu_base::wire::HANDOFF_WIRE => {
                let notice = "Update and restart the host agent to use /handoff --local";
                let _ = w.events.send(AgentEvent::Notice(notice.into()));
                return true;
            }
            Command::Withdraw if conn.wire < WITHDRAW_WIRE => Command::Cancel,
            Command::RestartRequest if conn.wire < mu_base::wire::REQUEST_WIRE => {
                let _ = w
                    .events
                    .send(AgentEvent::Notice("Update and restart the host agent to retry a request in flight".into()));
                return true;
            }
            c => c,
        };
        let line = match Message::split(c) {
            Ok(m) if conn.wire >= RECEIPT_WIRE => {
                let id = self.push(m);
                self.waiting[&id].line(id, &w.adapter)
            }
            Ok(m) => ClientLine::Command(w.adapter.command((m.make)(m.input))),
            Err(c) => ClientLine::Command(w.adapter.command(c)),
        };
        conn.out.send(line).is_ok()
    }

    fn resend(&mut self, conn: &Conn, w: &Wires) -> bool {
        // The receipt ledger only lasts as long as the server that advertised this token.
        if self.process_token.is_none() || self.process_token != conn.process_token {
            self.restore(&w.events);
            self.process_token.clone_from(&conn.process_token);
        }
        if conn.role != Role::Control || conn.wire < RECEIPT_WIRE {
            self.restore(&w.events);
            return true;
        }
        self.waiting.iter().all(|(&id, m)| conn.out.send(m.line(id, &w.adapter)).is_ok())
    }

    fn receipt(&mut self, id: u64, accepted: bool, events: &UnboundedSender<AgentEvent>) {
        if let Some(m) = self.waiting.remove(&id)
            && !accepted
        {
            let _ = events.send(AgentEvent::Notice("The agent refused the message".into()));
            let _ = events.send(AgentEvent::QueuePopped(m.input));
        }
    }

    fn restore(&mut self, events: &UnboundedSender<AgentEvent>) {
        if !self.waiting.is_empty() {
            let inputs = std::mem::take(&mut self.waiting).into_values().map(|m| m.input).collect();
            let _ = events
                .send(AgentEvent::Notice("Delivery not confirmed: check the conversation before resending".into()));
            let _ = events.send(AgentEvent::QueuedDropped(inputs));
        }
    }
}

/// Serves one connection until it ends.
pub async fn session(conn: &mut Conn, w: &mut Wires) -> End {
    connected(conn, w, &mut Outbox::default()).await
}

fn pushed(conn: &mut Conn, w: &Wires, name: String, data: serde_json::Value) {
    if name == HISTORY_CHECKPOINT
        && conn.wire >= HISTORY_CHECKPOINT_WIRE
        && !conn.caught_up
        && !conn.history_retained
        && let (Some(checkpoint), Some(token)) = (&mut conn.history_checkpoint, data.as_str())
    {
        *checkpoint = token.to_owned();
        let _ = w.events.send(AgentEvent::HistoryCheckpoint);
    } else {
        w.host.push(name, data);
    }
}

fn forward_event(conn: &mut Conn, w: &Wires, e: AgentEvent) -> bool {
    if let AgentEvent::Status(status) = &e
        && let Some(path) = status.session_path.as_deref()
    {
        conn.session_id = Some(mu_base::live::id_of(Path::new(path)));
    }
    let exit = matches!(e, AgentEvent::Exit);
    let _ = w.events.send(e);
    exit
}

async fn connected(conn: &mut Conn, w: &mut Wires, outbox: &mut Outbox) -> End {
    let replay = if conn.history_retained { AgentEvent::ReplayRetained } else { AgentEvent::Replay(true) };
    let _ = w.events.send(replay);
    if conn.deferred_tools {
        let _ = w.events.send(AgentEvent::ConnectionWire(conn.wire));
    }
    loop {
        tokio::select! {
            line = next_line(&mut conn.backlog, &mut conn.lines) => match line {
                None => return End::Lost,
                Some(AgentLine::Event(wire)) => match w.adapter.incoming(wire) {
                    Incoming::Event(e) => {
                        if let AgentEvent::Role { control, controller } = &e {
                            conn.role = if *control { Role::Control } else { Role::Observe };
                            conn.controller = controller.clone();
                        }
                        if forward_event(conn, w, e) {
                            return End::Over;
                        }
                    }
                    Incoming::CaughtUp => {
                        conn.caught_up = true;
                        let _ = w.events.send(AgentEvent::Replay(false));
                    }
                    Incoming::Detached(reason) => {
                        let _ = w.events.send(AgentEvent::Notice(reason));
                        let _ = w.events.send(AgentEvent::Exit);
                        return End::Over;
                    }
                    Incoming::Demoted(by) => {
                        conn.role = Role::Observe;
                        let _ = w.events.send(AgentEvent::Role { control: false, controller: Some(by.clone()) });
                        conn.controller = Some(by);
                    }
                    // A request dropped by `Pending` closes its dialog once the aborted task has run.
                    Incoming::Skip => tokio::task::yield_now().await,
                },
                Some(AgentLine::Receipt { id, accepted }) => outbox.receipt(id, accepted, &w.events),
                Some(AgentLine::HostReply { id, result }) => w.host.reply(id, result),
                Some(AgentLine::Pushed { name, data }) => pushed(conn, w, name, data),
                Some(AgentLine::TunnelLine { id, line }) => w.host.tunnel_line(id, line),
                Some(AgentLine::TunnelClose { id, error }) => w.host.tunnel_closed(id, error),
                Some(AgentLine::Error(e)) => {
                    let _ = w.events.send(AgentEvent::Error(e));
                }
                Some(AgentLine::Hello { .. } | AgentLine::Busy { .. }) => {}
            },
            c = w.commands.recv() => match c {
                None => return End::Over,
                Some(c) if conn.role == Role::Observe => {
                    if takes_control(&c) {
                        let notice = if conn.asked == Role::Control { RESTART_TO_SEND } else { WATCHING };
                        let _ = w.events.send(AgentEvent::Notice(notice.into()));
                        if let Ok(m) = Message::split(c) {
                            let _ = w.events.send(AgentEvent::QueuePopped(m.input));
                        }
                    }
                }
                Some(c) => {
                    if !outbox.send(c, conn, w) {
                        return End::Lost;
                    }
                }
            },
            Some(r) = w.replies.recv() => {
                if conn.out.send(ClientLine::Command(r)).is_err() {
                    return End::Lost;
                }
            }
            wish = w.host.wished() => match wish {
                Wish::Reconnect => {
                    let _ = w.events.send(AgentEvent::Notice("dropping the connection; reconnecting now…".into()));
                    return End::Redo;
                }
                Wish::Detach => {
                    let _ = w.events.send(AgentEvent::Exit);
                    return End::Over;
                }
            },
            _ = conn.child.wait() => {
                // What the command wrote before it ended may still be in the pipe, not yet queued: read to the
                // end of the stream first, as the loop would. An agent that said it exited (or let go) ended for
                // good, whichever of the two this loop saw first. A holder of the pipe that outlives the command
                // bounds the wait.
                while let Ok(Some(line)) =
                    tokio::time::timeout(STREAM_END, next_line(&mut conn.backlog, &mut conn.lines)).await
                {
                    match line {
                        AgentLine::Event(wire) => match w.adapter.incoming(wire) {
                            Incoming::Event(e) => {
                                if forward_event(conn, w, e) {
                                    return End::Over;
                                }
                            }
                            Incoming::CaughtUp => {
                                conn.caught_up = true;
                                let _ = w.events.send(AgentEvent::Replay(false));
                            }
                            Incoming::Detached(reason) => {
                                let _ = w.events.send(AgentEvent::Notice(reason));
                                let _ = w.events.send(AgentEvent::Exit);
                                return End::Over;
                            }
                            Incoming::Demoted(_) | Incoming::Skip => {}
                        },
                        AgentLine::Receipt { id, accepted } => outbox.receipt(id, accepted, &w.events),
                        AgentLine::HostReply { id, result } => w.host.reply(id, result),
                        AgentLine::Pushed { name, data } => pushed(conn, w, name, data),
                        AgentLine::Error(e) => {
                            let _ = w.events.send(AgentEvent::Error(e));
                        }
                        _ => {}
                    }
                }
                return End::Lost;
            }
        }
    }
}

/// Host calls made before the session loop runs: the agent's catch-up that arrives meanwhile is kept
/// in `backlog` for it.
pub struct HostCalls<'a> {
    pub conn: &'a mut Conn,
    pub next: u64,
}

impl Calls for HostCalls<'_> {
    async fn call(&mut self, name: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
        self.call_with_timeout(name, args, HELLO_WAIT).await
    }
}

impl HostCalls<'_> {
    pub async fn call_with_timeout(
        &mut self,
        name: &str,
        args: serde_json::Value,
        wait: Duration,
    ) -> Result<serde_json::Value, String> {
        // Far from the ids the host hands out, so a late reply cannot be taken for one of its own.
        self.next += 1;
        let id = u64::MAX - self.next;
        let line = ClientLine::Host { id, call: name.to_string(), args };
        self.conn.out.send(line).map_err(|_| "the connection to the agent is closed".to_string())?;
        loop {
            match tokio::time::timeout(wait, self.conn.lines.recv()).await {
                Err(_) => return Err(format!("the agent did not answer {name} within {}s", wait.as_secs())),
                Ok(None) => return Err("the agent closed the connection".to_string()),
                Ok(Some(AgentLine::HostReply { id: reply, result })) if reply == id => return result,
                Ok(Some(other)) => self.conn.backlog.push_back(other),
            }
        }
    }
}

/// With the UI up nothing can be asked: what happens is shown as a notice.
pub struct NoticeTerminal(pub UnboundedSender<String>);

impl Terminal for NoticeTerminal {
    fn interactive(&self) -> bool {
        false
    }

    fn say(&mut self, text: &str) {
        let _ = self.0.send(text.to_string());
    }

    async fn confirm(&mut self, _: &str) -> bool {
        false
    }

    async fn secret(&mut self, _: &str) -> Option<Zeroizing<String>> {
        None
    }
}

/// A passphrase the UI is asked for, as the unlock flow asks it: the answer goes back on `reply`, `None`
/// for none. The UI shows the field without echo.
pub struct SecretAsk {
    pub prompt: String,
    pub reply: tokio::sync::oneshot::Sender<Option<Zeroizing<String>>>,
}

/// A terminal that is the UI: what is said is a notice, a yes/no question an `AgentEvent::Ask` (the UI
/// shows it as any request) and a passphrase a `SecretAsk`. When the UI is gone every question is declined.
pub struct UiTerminal {
    pub notices: UnboundedSender<String>,
    pub events: UnboundedSender<AgentEvent>,
    pub secrets: UnboundedSender<SecretAsk>,
}

impl Terminal for UiTerminal {
    fn interactive(&self) -> bool {
        true
    }

    fn say(&mut self, text: &str) {
        let _ = self.notices.send(text.to_string());
    }

    async fn confirm(&mut self, question: &str) -> bool {
        // The unlock flow's text ends in the terminal's `[y/N]`: the dialog has Yes and No.
        let question = question.trim_end().trim_end_matches("[y/N]").trim_end();
        let (reply, answer) = tokio::sync::oneshot::channel();
        let option = |label: &str| AskOption {
            label: label.into(),
            description: None,
            preview: None,
            kind: None,
            artifact: None,
        };
        let question = AskQuestion {
            question: question.into(),
            context: None,
            header: None,
            options: vec![option("Yes"), option("No")],
            multi: false,
            recommended: Some(1),
            confirm: true,
            skippable: false,
        };
        if self.events.send(AgentEvent::Ask { questions: vec![question], reply }).is_err() {
            return false;
        }
        picked(answer.await, "Yes")
    }

    async fn secret(&mut self, prompt: &str) -> Option<Zeroizing<String>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.secrets.send(SecretAsk { prompt: prompt.into(), reply }).ok()?;
        answer.await.ok().flatten()
    }
}

/// Whether the answer to a one-question `Ask` picked `label`.
fn picked(answer: Result<Option<Vec<Answer>>, tokio::sync::oneshot::error::RecvError>, label: &str) -> bool {
    matches!(
        answer,
        Ok(Some(answers)) if matches!(
            answers.first(),
            Some(Answer::Options(p) | Answer::Noted { picks: p, .. }) if p.first().is_some_and(|l| l == label)
        )
    )
}

/// What `open` made of the first connection.
pub enum Opened {
    Ready(Box<Conn>, HostInfo),
    Failed(String),
    /// The agent and this client share no wire.
    Wire(WireMismatch),
}

/// The first connection, as a UI that is up already makes it: a `Busy` agent (an older one) is joined as an
/// observer, and a locked or unset state is settled through `UiTerminal`.
pub async fn open(
    link: &Link,
    who: &Who,
    notices: &UnboundedSender<String>,
    events: &UnboundedSender<AgentEvent>,
    secrets: &UnboundedSender<SecretAsk>,
    join: Join,
) -> Opened {
    let checkpoint = matches!(join.history, History::Recent(_)).then_some("");
    match connect_shared_with_history(link, notices, who, join, checkpoint).await {
        Ok((mut conn, info)) => {
            let mut term = UiTerminal { notices: notices.clone(), events: events.clone(), secrets: secrets.clone() };
            settle_state(&mut conn, link, &mut term).await;
            Opened::Ready(Box::new(conn), info)
        }
        Err(Refused::Failed(e)) => Opened::Failed(e),
        Err(Refused::Wire(m)) => Opened::Wire(m),
        Err(Refused::Busy { host, .. }) => Opened::Failed(format!("{host} has this session")),
    }
}

/// Unlocks the agent's state, or sets it up, as far as `term` can ask. The agent stays as it is when that
/// cannot be done: the user was told why, and a turn that needs a credential then fails as locked.
pub async fn settle_state(conn: &mut Conn, link: &Link, term: &mut impl Terminal) {
    let _ = unlock::settle(&mut HostCalls { conn, next: 0 }, Some(&link.state_key), term).await;
}

/// Keeps the UI connected: the first connection is made already. A lost one is made again at once, then
/// after a pause that grows while attempts fail or connections stay short-lived.
pub async fn drive(link: Link, who: Who, first: Conn, mut w: Wires, notices: UnboundedSender<String>) {
    let mut outbox = Outbox::default();
    run_connections(link, who, first, &mut w, notices, &mut outbox).await;
    outbox.restore(&w.events);
}

async fn run_connections(
    mut link: Link,
    who: Who,
    first: Conn,
    w: &mut Wires,
    notices: UnboundedSender<String>,
    outbox: &mut Outbox,
) {
    let role = first.asked;
    let history = first.history;
    let deferred_tools = first.deferred_tools;
    let mut checkpoint = None;
    let mut next = Some(first);
    let mut pause = Duration::ZERO;
    // The user asked for the next attempt: it is made without a notice or a pause.
    let mut now = false;
    loop {
        let mut conn =
            match next.take() {
                Some(c) => c,
                None => {
                    let mut failure: Option<String> = None;
                    let mut attempts = 0u32;
                    loop {
                        if !now {
                            let how = "/reconnect retries now, Ctrl-C quits";
                            let text = match &failure {
                                None => reconnect_notice(pause, how),
                                Some(e) => format!(
                                    "reconnecting failed (attempt {attempts}): {e}; trying again in {}s · {how}",
                                    pause.as_secs()
                                ),
                            };
                            let _ = w.events.send(AgentEvent::Notice(text));
                            let sleep = tokio::time::sleep(pause);
                            tokio::pin!(sleep);
                            while !pause.is_zero() {
                                tokio::select! {
                                    () = &mut sleep => break,
                                    c = w.commands.recv() => match c {
                                        None | Some(Command::Exit) => {
                                            let _ = w.events.send(AgentEvent::Exit);
                                            return;
                                        }
                                        Some(Command::Cancel | Command::Withdraw) => {}
                                        Some(c) => outbox.offline(c, &w.events),
                                    },
                                    wish = w.host.wished() => match wish {
                                        Wish::Detach => {
                                            let _ = w.events.send(AgentEvent::Exit);
                                            return;
                                        }
                                        Wish::Reconnect => {
                                            let _ = w.events.send(AgentEvent::Notice("reconnecting now…".into()));
                                            pause = Duration::ZERO;
                                            break;
                                        }
                                    },
                                }
                            }
                        }
                        now = false;
                        attempts += 1;
                        pause = longer(pause);
                        let join = Join {
                            reconnect: true,
                            take: false,
                            role,
                            attend: true,
                            host_only: false,
                            history,
                            deferred_tools,
                        };
                        let result =
                            match connect_unless_quit(&link, &notices, &who, join, checkpoint.as_deref(), w, outbox)
                                .await
                            {
                                Attempt::Done(r) => *r,
                                Attempt::Quit => {
                                    let _ = w.events.send(AgentEvent::Exit);
                                    return;
                                }
                                Attempt::Again => {
                                    let _ = w.events.send(AgentEvent::Notice("reconnecting now…".into()));
                                    pause = Duration::ZERO;
                                    now = true;
                                    continue;
                                }
                            };
                        match result {
                            Ok((mut c, _)) => {
                                match &w.secrets {
                                    Some(secrets) => {
                                        let mut term = UiTerminal {
                                            notices: notices.clone(),
                                            events: w.events.clone(),
                                            secrets: secrets.clone(),
                                        };
                                        settle_state(&mut c, &link, &mut term).await;
                                    }
                                    None => settle_state(&mut c, &link, &mut NoticeTerminal(notices.clone())).await,
                                }
                                break c;
                            }
                            Err(Refused::Busy { host, .. }) => failure = Some(format!("{host} has this session")),
                            Err(Refused::Failed(e)) => failure = Some(e),
                            Err(Refused::Wire(m)) => failure = Some(m.to_string()),
                        }
                    }
                }
            };
        if checkpoint.is_some() && (outbox.process_token.is_none() || outbox.process_token != conn.process_token) {
            w.adapter.clear_requests();
            while w.replies.try_recv().is_ok() {}
        }
        if !outbox.resend(&conn, w) {
            continue;
        }
        w.host.forget_wish();
        w.host.connect(conn.out.clone());
        let since = tokio::time::Instant::now();
        let end = connected(&mut conn, w, outbox).await;
        w.host.disconnect();
        if let Some(id) = &conn.session_id {
            link.retarget(id);
        }
        // A dropped live-state replay doesn't invalidate a previously completed stored prefix.
        checkpoint = conn
            .history_checkpoint
            .map(|key| if conn.history_retained || conn.caught_up { key } else { String::new() });
        match end {
            End::Over => return,
            End::Lost if conn.detached.get() => {
                let _ = w.events.send(AgentEvent::Exit);
                return;
            }
            End::Lost => {
                if since.elapsed() >= STABLE_CONNECTION {
                    pause = Duration::ZERO;
                }
            }
            End::Redo => {
                pause = Duration::ZERO;
                now = true;
            }
        }
    }
}

enum Attempt {
    Done(Box<Result<(Conn, HostInfo), Refused>>),
    /// The UI asked to exit or to detach meanwhile.
    Quit,
    /// The user asked to start over: `/reconnect`.
    Again,
}

/// `connect`, given up when the UI asks to exit or to reconnect meanwhile: the attempt's command is
/// killed with it, so neither Ctrl-C nor `/reconnect` waits out a link that never answers.
async fn connect_unless_quit(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
    checkpoint: Option<&str>,
    w: &mut Wires,
    outbox: &mut Outbox,
) -> Attempt {
    let Wires { commands, events, host, .. } = w;
    let attempt = connect_shared_with_history(link, notices, who, join, checkpoint);
    tokio::pin!(attempt);
    loop {
        tokio::select! {
            r = &mut attempt => return Attempt::Done(Box::new(r)),
            c = commands.recv() => match c {
                None | Some(Command::Exit) => return Attempt::Quit,
                Some(Command::Cancel | Command::Withdraw) => {}
                Some(c) => outbox.offline(c, events),
            },
            wish = host.wished() => return match wish {
                Wish::Reconnect => Attempt::Again,
                Wish::Detach => Attempt::Quit,
            },
        }
    }
}

/// Copies lines between the nested client's connection to `listener` and the tunnel, until either ends.
/// The socket file and its directory are removed after.
pub async fn bridge(listener: tokio::net::UnixListener, mut tunnel: Tunnel, sock: PathBuf) {
    // Only the nested client this process starts connects: give it a while to.
    if let Ok(Ok((stream, _))) = tokio::time::timeout(Duration::from_secs(30), listener.accept()).await {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let mut first = true;
        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(mut l)) => {
                        if first && !l.trim().is_empty() {
                            first = false;
                            l = mu_base::wire::strip_hello_codec(l);
                        }
                        tunnel.send(l);
                    }
                    _ => break,
                },
                from_agent = tunnel.rx.recv() => match from_agent {
                    Some(TunnelIn::Line(l)) => {
                        if write.write_all(l.as_bytes()).await.is_err() || write.write_all(b"\n").await.is_err() {
                            break;
                        }
                    }
                    _ => break,
                },
            }
        }
    }
    tunnel.close();
    remove_socket(&sock);
}

fn remove_socket(sock: &Path) {
    let _ = std::fs::remove_file(sock);
    if let Some(dir) = sock.parent() {
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Answer as Call, Host};
    use mu_base::wire::{WireEvent, from_line, to_line};
    use serde_json::json;

    /// Runs `f` on a current-thread runtime with a `LocalSet`, as a front end does.
    fn local<F: std::future::Future>(f: F) -> F::Output {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    /// A file path in the temp dir that is removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Scratch(std::env::temp_dir().join(format!("mu-front-{}-{n}-{name}", std::process::id())))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn who() -> Who {
        Who { host: "h".into(), client: "c".into(), version: "9.9.9-test".into() }
    }

    fn home() -> Home {
        Home::from_env()
    }

    fn hello(wire: u32) -> AgentLine {
        let host = json!({"home": "/h", "profile_home": "/p", "tmp": "/t", "cwd": "/work"});
        AgentLine::Hello { wire, min_wire: None, version: "x".into(), host, codec: None }
    }

    /// A link that reads the client's hello, then prints `answer` (a line of JSON) and `then`.
    fn link(answer: &AgentLine, then: &str) -> Link {
        Link::new(&home(), format!("read _l; printf '%s\\n' '{}'; {then}", to_line(answer)), None)
    }

    fn process_hello(token: &str) -> AgentLine {
        let mut answer = hello(WIRE);
        if let AgentLine::Hello { host, .. } = &mut answer {
            host["process_token"] = json!(token);
        }
        answer
    }

    fn notice_line(text: &str) -> AgentLine {
        AgentLine::Event(WireEvent::Event(AgentEvent::Notice(text.into())))
    }

    async fn refused(link: &Link) -> Refused {
        let (tx, _rx) = unbounded_channel();
        match connect(
            link,
            &tx,
            &who(),
            Join {
                reconnect: false,
                take: false,
                role: Role::Control,
                attend: true,
                host_only: false,
                history: History::All,
                deferred_tools: false,
            },
        )
        .await
        {
            Err(r) => r,
            Ok(_) => panic!("the connection was accepted"),
        }
    }

    fn failed(r: Refused) -> String {
        match r {
            Refused::Failed(e) => e,
            Refused::Wire(m) => m.to_string(),
            Refused::Busy { .. } => panic!("busy, not failed"),
        }
    }

    async fn within<T>(f: impl std::future::Future<Output = Option<T>>) -> T {
        tokio::time::timeout(Duration::from_secs(10), f).await.expect("nothing arrived in time").expect("closed")
    }

    async fn notice(rx: &mut UnboundedReceiver<AgentEvent>) -> String {
        match within(rx.recv()).await {
            AgentEvent::Notice(t) => t,
            _ => panic!("not a notice"),
        }
    }

    fn drain(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(match e {
                AgentEvent::Notice(t) => t,
                AgentEvent::Error(t) => format!("error:{t}"),
                AgentEvent::Replay(b) => format!("replay:{b}"),
                AgentEvent::Exit => "exit".into(),
                _ => "other".into(),
            });
        }
        out
    }

    struct Rig {
        lines: UnboundedSender<AgentLine>,
        sent: UnboundedReceiver<ClientLine>,
        events: UnboundedReceiver<AgentEvent>,
        commands: UnboundedSender<Command>,
        host: Rc<RemoteHost>,
    }

    /// A connection whose far end is the test, with `script` as the (unused) command.
    fn rig_with(script: &str) -> (Conn, Wires, Rig) {
        let child = Link::new(&home(), script.into(), None).process().spawn().unwrap();
        let (lines_tx, lines) = unbounded_channel();
        let (out, sent) = unbounded_channel();
        let conn = Conn {
            child,
            lines,
            out,
            detached: Rc::new(Cell::new(false)),
            backlog: VecDeque::new(),
            role: Role::Control,
            asked: Role::Control,
            history: History::All,
            deferred_tools: false,
            wire: WIRE,
            process_token: Some("first".into()),
            history_checkpoint: None,
            history_retained: false,
            caught_up: false,
            session_id: None,
            controller: None,
        };
        let host = RemoteHost::new(HostInfo::default());
        let (replies_tx, replies) = unbounded_channel();
        let (commands_tx, commands) = unbounded_channel();
        let (events, events_rx) = unbounded_channel();
        let wires = Wires {
            secrets: None,
            host: host.clone(),
            adapter: ClientAdapter::new(replies_tx),
            replies,
            commands,
            events,
        };
        (conn, wires, Rig { lines: lines_tx, sent, events: events_rx, commands: commands_tx, host })
    }

    fn rig() -> (Conn, Wires, Rig) {
        rig_with("exec sleep 30")
    }

    fn question() -> AskQuestion {
        AskQuestion {
            question: "q?".into(),
            context: None,
            header: None,
            options: Vec::new(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: true,
        }
    }

    /// The first notice and the first restored input among the events.
    async fn notice_and_pop(events: &mut UnboundedReceiver<AgentEvent>) -> (String, String) {
        let (mut notice, mut popped) = (None, None);
        while notice.is_none() || popped.is_none() {
            match within(events.recv()).await {
                AgentEvent::Notice(t) => notice = Some(t),
                AgentEvent::QueuePopped(i) => popped = Some(i.text),
                AgentEvent::Ask { .. } => panic!("an observer is never asked to take control"),
                _ => {}
            }
        }
        (notice.unwrap(), popped.unwrap())
    }

    #[test]
    fn a_legacy_agent_can_cancel_but_cannot_restart_a_request() {
        local(async {
            let (mut conn, w, mut rig) = rig();
            conn.wire = WITHDRAW_WIRE - 1;
            let mut outbox = Outbox::default();
            assert!(outbox.send(Command::Withdraw, &conn, &w));
            assert!(matches!(rig.sent.try_recv(), Ok(ClientLine::Command(WireCommand::Command(Command::Cancel)))));
            assert!(outbox.send(Command::RestartRequest, &conn, &w));
            assert!(rig.sent.try_recv().is_err());
            assert!(
                matches!(rig.events.try_recv(), Ok(AgentEvent::Notice(t)) if t.contains("retry a request in flight"))
            );
        });
    }

    #[test]
    fn an_observer_that_asked_to_act_is_told_to_restart_the_agent_and_never_takes_control() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            conn.role = Role::Observe;
            conn.controller = Some(ClientInfo { host: "laptop".into(), since: 7, client_id: None, observer: false });
            rig.commands.send(Command::Prompt("hi".into())).unwrap();
            let driven = tokio::task::spawn_local(async move { session(&mut conn, &mut w).await });
            let (notice, popped) = notice_and_pop(&mut rig.events).await;
            assert_eq!((notice.as_str(), popped.as_str()), (RESTART_TO_SEND, "hi"));
            rig.commands.send(Command::NewSession).unwrap();
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Notice(t) if t == RESTART_TO_SEND));
            assert!(rig.sent.try_recv().is_err(), "nothing reaches the agent");
            drop(rig.commands);
            assert!(matches!(within_long(driven).await, End::Over));
        });
    }

    #[test]
    fn a_passive_observer_says_it_only_watches() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            conn.role = Role::Observe;
            conn.asked = Role::Observe;
            rig.commands.send(Command::Prompt("hi".into())).unwrap();
            let driven = tokio::task::spawn_local(async move { session(&mut conn, &mut w).await });
            let (notice, popped) = notice_and_pop(&mut rig.events).await;
            assert_eq!((notice.as_str(), popped.as_str()), (WATCHING, "hi"));
            drop(rig.commands);
            assert!(matches!(within_long(driven).await, End::Over));
        });
    }

    async fn within_long<T>(f: impl std::future::Future<Output = Result<T, tokio::task::JoinError>>) -> T {
        tokio::time::timeout(Duration::from_secs(10), f).await.expect("nothing happened in time").unwrap()
    }

    #[test]
    fn lines_of_either_direction_round_trip_through_the_envelope() {
        let line = to_line(&ClientLine::Detach);
        assert!(matches!(from_line::<ClientLine>(&line), Ok(ClientLine::Detach)));
    }

    #[test]
    fn connect_sends_the_hello_returns_the_hosts_facts_and_shows_stderr_as_notices() {
        local(async {
            let file = Scratch::new("hello");
            let answer = to_line(&hello(WIRE));
            let script = format!(
                "read l; printf '%s' \"$l\" > '{}'; echo early >&2; printf '%s\\n' '{answer}'; echo late >&2; exec sleep 30",
                file.0.display()
            );
            let (tx, mut notices) = unbounded_channel();
            let join = Join {
                reconnect: true,
                take: true,
                role: Role::Observe,
                attend: false,
                host_only: false,
                history: History::All,
                deferred_tools: false,
            };
            let Ok((_conn, info)) = connect(&Link::new(&home(), script, None), &tx, &who(), join).await else {
                panic!("refused")
            };
            assert_eq!((info.home, info.cwd), (PathBuf::from("/h"), PathBuf::from("/work")));
            let sent = from_line::<ClientLine>(&std::fs::read_to_string(&file.0).unwrap()).unwrap();
            let ClientLine::Hello { wire, min_wire, version, reconnect, host, client, take, role, attend, .. } = sent
            else {
                panic!("not a hello")
            };
            assert_eq!((wire, min_wire), (WIRE, Some(MIN_WIRE)));
            assert_eq!((version.as_str(), reconnect, take), ("9.9.9-test", true, true));
            assert_eq!((role, attend), (Role::Observe, false));
            assert_eq!((host.as_str(), client.as_str()), ("h", "c"));
            assert_eq!(within(notices.recv()).await, "early", "kept while the hello was awaited, then shown");
            assert_eq!(within(notices.recv()).await, "late");
        });
    }

    #[test]
    fn an_agent_on_any_wire_in_range_is_accepted_and_its_wire_kept() {
        local(async {
            let (tx, _notices) = unbounded_channel();
            let join = || Join {
                reconnect: false,
                take: false,
                role: Role::Control,
                attend: true,
                host_only: false,
                history: History::All,
                deferred_tools: false,
            };
            for wire in MIN_WIRE..=WIRE {
                let answer = to_line(&hello(wire));
                let script = format!("read _l; printf '%s\\n' '{answer}'; exec sleep 30");
                let Ok((conn, _)) = connect(&Link::new(&home(), script, None), &tx, &who(), join()).await else {
                    panic!("wire {wire} refused")
                };
                assert_eq!(conn.wire, wire);
            }
        });
    }

    #[test]
    fn lines_of_a_newer_agent_are_skipped_without_dropping_the_connection() {
        local(async {
            let (tx, _notices) = unbounded_channel();
            let join = Join {
                reconnect: false,
                take: false,
                role: Role::Control,
                attend: true,
                host_only: false,
                history: History::All,
                deferred_tools: false,
            };
            let script = format!(
                "read _l; printf '%s\\n' '{}'; printf '%s\\n' '{{\"futureLine\":{{\"a\":1}}}}' '{{\"event\":{{\"FutureEvent\":null}}}}' '{}'; exec sleep 30",
                to_line(&hello(WIRE)),
                to_line(&notice_line("after"))
            );
            let Ok((mut conn, _)) = connect(&Link::new(&home(), script, None), &tx, &who(), join).await else {
                panic!("refused")
            };
            let line = within(conn.lines.recv()).await;
            assert!(matches!(line, AgentLine::Event(WireEvent::Event(AgentEvent::Notice(t))) if t == "after"));
        });
    }

    #[test]
    fn another_clients_session_is_refused_as_busy_with_who_and_since_when() {
        local(async {
            let busy = AgentLine::Busy { host: "alpha".into(), since: 42 };
            match refused(&link(&busy, "true")).await {
                Refused::Busy { host, since } => assert_eq!((host.as_str(), since), ("alpha", 42)),
                Refused::Failed(e) => panic!("failed: {e}"),
                Refused::Wire(m) => panic!("wire: {m}"),
            }
        });
    }

    #[test]
    fn an_agents_error_a_wire_mismatch_and_other_streams_are_failures_with_their_reasons() {
        local(async {
            let e = failed(refused(&link(&AgentLine::Error("nope".into()), "true")).await);
            assert_eq!(e, "nope");

            let e = failed(refused(&link(&hello(WIRE + 1), "true")).await);
            assert!(e.contains("this client is behind") && e.contains("update this mu"), "{e}");
            assert!(e.contains(&format!("wire {}", WIRE + 1)) && e.contains(&format!("{MIN_WIRE}..={WIRE}")), "{e}");

            let e = failed(refused(&link(&hello(MIN_WIRE - 1), "true")).await);
            assert!(e.contains("the agent is behind") && e.contains("update mu on the remote"), "{e}");

            let facts =
                AgentLine::Hello { wire: WIRE, min_wire: None, version: "x".into(), host: json!(5), codec: None };
            let e = failed(refused(&link(&facts, "true")).await);
            assert!(e.starts_with("the agent's host facts are unreadable"), "{e}");

            let push = AgentLine::Pushed { name: "a".into(), data: json!(1) };
            let e = failed(refused(&link(&push, "true")).await);
            assert!(e.ends_with("is not an agent's stream"), "{e}");
        });
    }

    #[test]
    fn a_link_that_ends_without_an_agents_answer_fails_with_its_stderr_or_a_fallback() {
        local(async {
            let e =
                failed(refused(&Link::new(&home(), "read _l; echo 'no agent here' >&2; exit 3".into(), None)).await);
            assert_eq!(e, "no agent here");

            let e =
                failed(refused(&Link::new(&home(), "read _l; echo one >&2; echo two >&2; exit 3".into(), None)).await);
            assert_eq!(e, "one\ntwo");

            for script in ["read _l; exit 0", "read _l; echo not-json"] {
                let e = failed(refused(&Link::new(&home(), script.into(), None)).await);
                assert_eq!(e, format!("`{script}` ended without an answer from an agent"));
            }
        });
    }

    #[test]
    fn host_calls_before_the_session_match_replies_by_id_and_keep_the_rest_for_it() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            let ahead = |id| AgentLine::HostReply { id, result: Ok(json!("not yours")) };
            rig.lines.send(AgentLine::Pushed { name: "p".into(), data: json!(2) }).unwrap();
            rig.lines.send(ahead(5)).unwrap();
            rig.lines.send(AgentLine::HostReply { id: u64::MAX - 1, result: Err("denied".into()) }).unwrap();
            let mut calls = HostCalls { conn: &mut conn, next: 0 };
            assert_eq!(calls.call("state_status", json!(null)).await, Err("denied".to_string()));
            assert!(matches!(
                rig.sent.recv().await,
                Some(ClientLine::Host { id, call, .. }) if id == u64::MAX - 1 && call == "state_status"
            ));
            rig.lines.send(AgentLine::HostReply { id: u64::MAX - 2, result: Ok(json!("ok")) }).unwrap();
            assert_eq!(calls.call("again", json!(1)).await, Ok(json!("ok")));
            assert!(matches!(rig.sent.recv().await, Some(ClientLine::Host { id, .. }) if id == u64::MAX - 2));
            assert_eq!(conn.backlog.len(), 2, "the push and the stray reply wait for the session");

            let mut pushes = rig.host.pushed().unwrap();
            rig.lines.send(AgentLine::Event(WireEvent::Detached { reason: "r".into() })).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Over));
            assert_eq!(pushes.try_recv().map(|p| p.name).ok().as_deref(), Some("p"), "the backlog is served first");
            assert!(conn.backlog.is_empty());
        });
    }

    #[test]
    fn host_calls_fail_when_the_connection_closes_either_way() {
        local(async {
            let (mut conn, _w, rig) = rig();
            drop(rig.lines);
            let e = HostCalls { conn: &mut conn, next: 0 }.call("x", json!(null)).await.unwrap_err();
            assert_eq!(e, "the agent closed the connection");

            let (mut conn, _w, rig) = self::rig();
            drop(rig.sent);
            let e = HostCalls { conn: &mut conn, next: 0 }.call("x", json!(null)).await.unwrap_err();
            assert_eq!(e, "the connection to the agent is closed");
        });
    }

    #[test]
    fn a_session_brackets_the_catch_up_routes_the_hosts_lines_and_ends_on_detached() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            rig.host.connect(conn.out.clone());
            let Call::Pending(call) = rig.host.call("skills", json!(1)) else { panic!("not pending") };
            let Some(ClientLine::Host { id, .. }) = rig.sent.recv().await else { panic!("no host line") };
            let mut tunnel = rig.host.tunnel("s").unwrap();
            let Some(ClientLine::TunnelOpen { id: tunnel_id, .. }) = rig.sent.recv().await else { panic!("no open") };
            let mut pushes = rig.host.pushed().unwrap();

            let send = |l| rig.lines.send(l).unwrap();
            send(notice_line("a"));
            send(AgentLine::Event(WireEvent::Pending { ids: vec![] }));
            send(AgentLine::Event(WireEvent::CaughtUp));
            send(notice_line("b"));
            send(AgentLine::HostReply { id, result: Ok(json!("r")) });
            send(AgentLine::Pushed { name: "p".into(), data: json!(2) });
            send(AgentLine::TunnelLine { id: tunnel_id, line: "t".into() });
            send(AgentLine::TunnelClose { id: tunnel_id, error: Some("gone".into()) });
            send(AgentLine::Error("oops".into()));
            send(AgentLine::Hello { wire: WIRE, min_wire: None, version: "x".into(), host: json!(null), codec: None });
            send(AgentLine::Event(WireEvent::Detached { reason: "taken".into() }));
            send(notice_line("never"));

            assert!(matches!(session(&mut conn, &mut w).await, End::Over));
            assert_eq!(
                drain(&mut rig.events),
                ["replay:true", "a", "replay:false", "b", "error:oops", "taken", "exit"],
                "Replay brackets the catch-up; Detached says why, then exits"
            );
            assert_eq!(call.await, Ok(json!("r")));
            assert_eq!(pushes.try_recv().map(|p| p.data).ok(), Some(json!(2)));
            assert!(matches!(tunnel.rx.recv().await, Some(TunnelIn::Line(l)) if l == "t"));
            assert!(matches!(tunnel.rx.recv().await, Some(TunnelIn::Closed(Some(e))) if e == "gone"));
        });
    }

    /// The command's exit and its last lines are both ready when the loop looks: whichever it sees first, an
    /// agent that said `Exit` (or `Detached`) ended for good, with the same events, instead of being reconnected to.
    #[test]
    fn an_exit_the_agent_wrote_before_its_command_ended_ends_the_session_either_way() {
        local(async {
            // The command has ended before the loop starts (waiting twice for a child is allowed: it answers from
            // what it has), so its exit and the lines are both ready, and the loop picks between them at random.
            for _ in 0..64 {
                let (mut conn, mut w, mut rig) = rig_with("exit 0");
                rig.lines.send(notice_line("last words")).unwrap();
                rig.lines.send(AgentLine::Event(WireEvent::Event(AgentEvent::Exit))).unwrap();
                conn.child.wait().await.unwrap();
                assert!(matches!(session(&mut conn, &mut w).await, End::Over), "Exit ends it for good");
                assert_eq!(drain(&mut rig.events), ["replay:true", "last words", "exit"]);

                let (mut conn, mut w, mut rig) = rig_with("exit 0");
                rig.lines.send(AgentLine::Event(WireEvent::Detached { reason: "taken".into() })).unwrap();
                conn.child.wait().await.unwrap();
                assert!(matches!(session(&mut conn, &mut w).await, End::Over), "Detached ends it for good");
                assert_eq!(drain(&mut rig.events), ["replay:true", "taken", "exit"]);
            }
        });
    }

    #[test]
    fn a_session_forwards_commands_and_answers_and_ends_when_the_ui_or_the_link_does() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            let (end, ()) = tokio::join!(session(&mut conn, &mut w), async {
                rig.commands.send(Command::Retry).unwrap();
                assert!(matches!(
                    rig.sent.recv().await,
                    Some(ClientLine::Command(WireCommand::Command(Command::Retry)))
                ));
                rig.lines.send(AgentLine::Event(WireEvent::Ask { id: 3, questions: vec![question()] })).unwrap();
                assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
                let AgentEvent::Ask { reply, .. } = within(rig.events.recv()).await else { panic!("no ask") };
                reply.send(Some(vec![Answer::Skipped])).unwrap();
                let Some(ClientLine::Command(WireCommand::Answer { id, answers })) = rig.sent.recv().await else {
                    panic!("no answer line")
                };
                assert_eq!((id, answers.map(|a| a.len())), (3, Some(1)));
                rig.lines.send(AgentLine::Event(WireEvent::Event(AgentEvent::Exit))).unwrap();
            });
            assert!(matches!(end, End::Over), "the agent's Exit ends it for good");
            assert_eq!(drain(&mut rig.events), ["exit"]);

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.commands);
            assert!(matches!(session(&mut conn, &mut w).await, End::Over), "the UI is gone");

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.lines);
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost), "the stream ended");

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.sent);
            rig.commands.send(Command::Retry).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost), "the writer is gone");
        });
    }

    #[test]
    fn presence_goes_out_as_its_own_command_only_on_wire_40_and_from_a_controller() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            let (end, ()) = tokio::join!(session(&mut conn, &mut w), async {
                rig.commands.send(Command::Presence(true)).unwrap();
                rig.commands.send(Command::Presence(false)).unwrap();
                assert!(matches!(within(rig.sent.recv()).await, ClientLine::Command(WireCommand::Presence(true))));
                assert!(matches!(within(rig.sent.recv()).await, ClientLine::Command(WireCommand::Presence(false))));
                rig.commands.send(Command::Exit).unwrap();
                assert!(matches!(
                    within(rig.sent.recv()).await,
                    ClientLine::Command(WireCommand::Command(Command::Exit))
                ));
                rig.lines.send(AgentLine::Event(WireEvent::Event(AgentEvent::Exit))).unwrap();
            });
            assert!(matches!(end, End::Over));

            let (mut conn, mut w, mut rig) = self::rig();
            conn.wire = PRESENCE_WIRE - 1;
            let (end, ()) = tokio::join!(session(&mut conn, &mut w), async {
                rig.commands.send(Command::Presence(true)).unwrap();
                rig.commands.send(Command::Retry).unwrap();
                assert!(
                    matches!(within(rig.sent.recv()).await, ClientLine::Command(WireCommand::Command(Command::Retry))),
                    "an older agent is sent no presence, only the command after it"
                );
                rig.lines.send(AgentLine::Event(WireEvent::Event(AgentEvent::Exit))).unwrap();
            });
            assert!(matches!(end, End::Over));

            let (mut conn, mut w, mut rig) = self::rig();
            conn.role = Role::Observe;
            rig.commands.send(Command::Presence(true)).unwrap();
            drop(rig.commands);
            assert!(matches!(session(&mut conn, &mut w).await, End::Over));
            assert!(rig.sent.try_recv().is_err(), "an observer sends no presence");
            assert!(
                drain(&mut rig.events).iter().all(|e| e == "replay:true" || e == "exit"),
                "an observer's presence is dropped without a notice"
            );
        });
    }

    #[test]
    fn what_a_command_wrote_before_it_ended_is_still_delivered_as_the_connection_is_lost() {
        local(async {
            let (mut conn, mut w, mut rig) = rig_with("exit 0");
            rig.lines.send(notice_line("last words")).unwrap();
            rig.lines.send(AgentLine::Event(WireEvent::CaughtUp)).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost));
            let seen = drain(&mut rig.events);
            assert_eq!(seen.first().map(String::as_str), Some("replay:true"));
            assert!(seen.iter().any(|s| s == "last words"), "{seen:?}");
        });
    }

    #[test]
    fn drive_ends_for_good_after_a_detach_and_leaves_the_host_unconnected() {
        local(async {
            let (conn, w, mut rig) = rig();
            conn.detached.set(true);
            drop(rig.lines);
            let (notices, _kept) = unbounded_channel();
            let host = rig.host.clone();
            drive(link(&AgentLine::Error("unused".into()), "true"), who(), conn, w, notices).await;
            assert_eq!(drain(&mut rig.events), ["replay:true", "exit"]);
            assert!(matches!(host.call("x", json!(null)), Call::Ready(Err(e)) if e.contains("not connected")));
        });
    }

    /// A link whose first run fails; later ones say hello with `token`, then run `then`.
    fn second_time_link(marker: &Scratch, token: &str, then: &str) -> Link {
        let mut link = link(&process_hello(token), then);
        let path = marker.0.display();
        link.command = format!("if [ ! -e '{path}' ]; then : > '{path}'; read _l; exit 1; fi; {}", link.command);
        link
    }

    async fn caught_up(events: &mut UnboundedReceiver<AgentEvent>) {
        while !matches!(within(events.recv()).await, AgentEvent::Replay(false)) {}
    }

    #[test]
    fn reconnect_offers_only_a_completed_checkpoint_and_accepts_only_a_capable_peer() {
        local(async {
            for (retained, finished, version) in [
                (false, false, WIRE),
                (false, true, WIRE),
                (false, true, HISTORY_CHECKPOINT_WIRE - 1),
                (true, false, WIRE),
                (true, true, WIRE),
            ] {
                let (mut conn, w, mut rig) = rig();
                conn.history = History::Recent(123);
                conn.deferred_tools = true;
                conn.history_retained = retained;
                conn.history_checkpoint = Some(if retained { "stored".into() } else { String::new() });
                let sent = Scratch::new("history-hello");
                let mut answer = process_hello("first");
                if let AgentLine::Hello { wire, host, .. } = &mut answer {
                    *wire = version;
                    host["history_retained"] = json!(finished || retained);
                }
                let status = to_line(&AgentLine::HostReply { id: u64::MAX - 1, result: Err("unsupported".into()) });
                let exit = to_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Exit)));
                let script = format!(
                    "printf '%s\\n' \"$_l\" > '{}'; read _status; printf '%s\\n' '{status}' '{exit}'",
                    sent.0.display()
                );
                let (notices, _kept) = unbounded_channel();
                let driven = tokio::task::spawn_local(drive(link(&answer, &script), who(), conn, w, notices));
                if retained {
                    assert!(matches!(within(rig.events.recv()).await, AgentEvent::ReplayRetained));
                } else {
                    assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
                }
                assert!(matches!(within(rig.events.recv()).await, AgentEvent::ConnectionWire(WIRE)));
                if !retained {
                    rig.lines
                        .send(AgentLine::Pushed { name: HISTORY_CHECKPOINT.into(), data: json!("stored") })
                        .unwrap();
                    assert!(matches!(within(rig.events.recv()).await, AgentEvent::HistoryCheckpoint));
                }
                if finished {
                    rig.lines.send(AgentLine::Event(WireEvent::CaughtUp)).unwrap();
                    caught_up(&mut rig.events).await;
                }
                drop(rig.lines);
                assert!(notice(&mut rig.events).await.starts_with(RECONNECT_NOTICE));
                let event = within(rig.events.recv()).await;
                if (finished || retained) && version >= HISTORY_CHECKPOINT_WIRE {
                    assert!(matches!(event, AgentEvent::ReplayRetained));
                } else {
                    assert!(matches!(event, AgentEvent::Replay(true)));
                }
                assert!(matches!(within(rig.events.recv()).await, AgentEvent::ConnectionWire(wire) if wire == version));
                assert!(matches!(within(rig.events.recv()).await, AgentEvent::Exit));
                within_long(driven).await;
                let ClientLine::Hello { history_checkpoint, .. } =
                    from_line(&std::fs::read_to_string(&sent.0).unwrap()).unwrap()
                else {
                    panic!("not a hello");
                };
                assert_eq!(history_checkpoint.as_deref(), Some(if finished || retained { "stored" } else { "" }));
            }
        });
    }

    #[test]
    fn a_lost_connection_is_retried_at_once_unless_it_was_short_lived() {
        local(async {
            let status = to_line(&AgentLine::HostReply { id: u64::MAX - 1, result: Err("unsupported".into()) });
            let ready = to_line(&AgentLine::Event(WireEvent::CaughtUp));
            // Each connection ends on the first command it is sent.
            let script = format!("read _status; printf '%s\\n' '{status}' '{ready}'; read -r _command");
            let (conn, w, mut rig) = rig();
            drop(rig.lines);
            let (notices, _kept) = unbounded_channel();
            let driven = tokio::task::spawn_local(drive(link(&hello(WIRE), &script), who(), conn, w, notices));
            let at_once = "connection lost; reconnecting…";

            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
            assert_eq!(notice(&mut rig.events).await, at_once);
            caught_up(&mut rig.events).await;

            tokio::time::pause();
            tokio::time::advance(STABLE_CONNECTION).await;
            tokio::time::resume();
            rig.commands.send(Command::Retry).unwrap();
            assert_eq!(notice(&mut rig.events).await, at_once, "a stable connection is recovered at once");
            caught_up(&mut rig.events).await;

            rig.commands.send(Command::Retry).unwrap();
            assert_eq!(
                notice(&mut rig.events).await,
                "connection lost; reconnecting in 1s · /reconnect retries now, Ctrl-C quits",
                "a short-lived one is backed off"
            );

            rig.commands.send(Command::Exit).unwrap();
            within_long(driven).await;
        });
    }

    #[test]
    fn a_lost_connection_is_said_and_retried_with_a_doubling_pause_and_commands_wait() {
        local(async {
            let (conn, w, mut rig) = rig();
            drop(rig.lines);
            let (notices, _kept) = unbounded_channel();
            let command = "read _l; echo boom >&2; exit 3";
            let driven =
                tokio::task::spawn_local(drive(Link::new(&home(), command.into(), None), who(), conn, w, notices));

            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
            assert_eq!(notice(&mut rig.events).await, "connection lost; reconnecting…");
            let first = notice(&mut rig.events).await;
            assert!(
                first.contains("reconnecting failed (attempt 1):")
                    && first.contains("boom")
                    && first.ends_with("; trying again in 1s · /reconnect retries now, Ctrl-C quits"),
                "{first}"
            );
            rig.commands.send(Command::Retry).unwrap();
            assert_eq!(notice(&mut rig.events).await, "not connected: waiting to reconnect");
            let second = notice(&mut rig.events).await;
            assert!(
                second.contains("reconnecting failed (attempt 2):")
                    && second.ends_with("; trying again in 2s · /reconnect retries now, Ctrl-C quits"),
                "{second}"
            );

            rig.commands.send(Command::Exit).unwrap();
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Exit));
            driven.await.unwrap();
        });
    }

    #[test]
    fn reconnect_retries_only_unconfirmed_messages_and_sends_offline_input_in_order() {
        local(async {
            let file = Scratch::new("messages");
            let status = to_line(&AgentLine::HostReply { id: u64::MAX - 1, result: Err("unsupported".into()) });
            let exit = to_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Exit)));
            let script = format!(
                "read _status; printf '%s\\n' '{status}'; for i in 1 2 3; do IFS= read -r line || exit; printf '%s\\n' \"$line\" >> '{}'; done; printf '%s\\n' '{exit}'",
                file.0.display()
            );
            let (conn, w, mut rig) = rig();
            let (notices, _kept) = unbounded_channel();
            let marker = Scratch::new("messages-failed-once");
            let next = second_time_link(&marker, "first", &script);
            let driven = tokio::task::spawn_local(drive(next, who(), conn, w, notices));
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
            for id in 1..=2 {
                rig.commands.send(Command::Prompt("same".into())).unwrap();
                assert!(matches!(within(rig.sent.recv()).await, ClientLine::Message { id: got, .. } if got == id));
            }
            rig.lines.send(AgentLine::Receipt { id: 1, accepted: true }).unwrap();
            drop(rig.lines);
            assert!(notice(&mut rig.events).await.starts_with(RECONNECT_NOTICE));
            assert!(notice(&mut rig.events).await.starts_with("reconnecting failed (attempt 1):"));
            for cmd in [Command::Steer("next".into()), Command::FollowUp("last".into())] {
                rig.commands.send(cmd).unwrap();
                assert_eq!(notice(&mut rig.events).await, "Message queued until reconnect");
            }
            within_long(driven).await;
            let lines = std::fs::read_to_string(&file.0).unwrap();
            let messages: Vec<_> = lines.lines().map(|l| from_line::<ClientLine>(l).unwrap()).collect();
            assert!(
                matches!(&messages[..], [ClientLine::Message { id: 2, command: Command::Prompt(a) }, ClientLine::Message { id: 3, command: Command::Steer(b) }, ClientLine::Message { id: 4, command: Command::FollowUp(c) }] if a.text == "same" && b.text == "next" && c.text == "last")
            );
        });
    }

    #[test]
    fn reconnect_to_a_replacement_restores_unconfirmed_input_without_retrying_it() {
        local(async {
            let file = Scratch::new("replacement-messages");
            let status = to_line(&AgentLine::HostReply { id: u64::MAX - 1, result: Err("unsupported".into()) });
            let receipt = to_line(&AgentLine::Receipt { id: 2, accepted: true });
            let exit = to_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Exit)));
            let script = format!(
                "read _status; printf '%s\\n' '{status}'; IFS= read -r line || exit; printf '%s\\n' \"$line\" > '{}'; printf '%s\\n' '{receipt}' '{exit}'",
                file.0.display()
            );
            let (conn, w, mut rig) = rig();
            let (notices, _kept) = unbounded_channel();
            let replacement = link(&process_hello("replacement"), &script);
            let driven = tokio::task::spawn_local(drive(replacement, who(), conn, w, notices));
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
            rig.commands.send(Command::Prompt("uncertain".into())).unwrap();
            assert!(matches!(within(rig.sent.recv()).await, ClientLine::Message { id: 1, .. }));
            drop(rig.lines);
            assert!(notice(&mut rig.events).await.starts_with(RECONNECT_NOTICE));
            assert!(notice(&mut rig.events).await.starts_with("Delivery not confirmed"));
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::QueuedDropped(inputs)
                if inputs.len() == 1 && inputs[0].text == "uncertain"));
            rig.commands.send(Command::Prompt("new input".into())).unwrap();
            within_long(driven).await;
            let line = std::fs::read_to_string(&file.0).unwrap();
            assert!(matches!(from_line::<ClientLine>(line.trim()).unwrap(),
                ClientLine::Message { id: 2, command: Command::Prompt(input) } if input.text == "new input"));
        });
    }

    /// A link that answers a controller's hello `Busy` (an older agent with a controller) and an observer's
    /// with a hello, keeping every hello it reads in `file`, then stays up.
    fn older_agent(file: &Scratch) -> Link {
        let busy = to_line(&AgentLine::Busy { host: "alpha".into(), since: 42 });
        let hello = to_line(&hello(WIRE));
        let status = to_line(&AgentLine::HostReply { id: u64::MAX - 1, result: Err("unsupported".into()) });
        let script = format!(
            "IFS= read -r l; printf '%s\\n' \"$l\" >> '{}'; case \"$l\" in *observe*) printf '%s\\n' '{hello}'; read -r _ && printf '%s\\n' '{status}';; *) printf '%s\\n' '{busy}';; esac; cat >/dev/null",
            file.0.display()
        );
        Link::new(&home(), script, None)
    }

    fn hellos(file: &Scratch) -> Vec<(Role, bool, bool)> {
        std::fs::read_to_string(&file.0)
            .unwrap()
            .lines()
            .map(|l| match from_line::<ClientLine>(l).unwrap() {
                ClientLine::Hello { role, take, reconnect, .. } => (role, take, reconnect),
                _ => panic!("not a hello"),
            })
            .collect()
    }

    fn control() -> Join {
        Join {
            reconnect: false,
            take: false,
            role: Role::Control,
            attend: true,
            host_only: false,
            history: History::All,
            deferred_tools: false,
        }
    }

    #[test]
    fn a_busy_older_agent_is_watched_with_a_notice_and_never_taken() {
        local(async {
            let file = Scratch::new("hellos");
            let (notices, mut said) = unbounded_channel();
            let (conn, _) = connect_shared(&older_agent(&file), &notices, &who(), control()).await.ok().unwrap();
            assert_eq!((conn.role, conn.asked), (Role::Observe, Role::Control));
            let text = said.recv().await.unwrap();
            assert!(text.contains("restart the agent"), "{text}");
            assert_eq!(hellos(&file), [(Role::Control, false, false), (Role::Observe, false, false)]);
        });
    }

    #[test]
    fn a_passive_observer_is_not_given_a_controllers_hello() {
        local(async {
            let file = Scratch::new("hellos");
            let (notices, _said) = unbounded_channel();
            let join = Join { role: Role::Observe, ..control() };
            let (conn, _) = connect_shared(&older_agent(&file), &notices, &who(), join).await.ok().unwrap();
            assert_eq!((conn.role, conn.asked), (Role::Observe, Role::Observe));
            assert_eq!(hellos(&file), [(Role::Observe, false, false)]);
        });
    }

    #[test]
    fn a_reconnect_asks_for_control_again_and_never_takes_it() {
        local(async {
            let file = Scratch::new("hellos");
            let (conn, w, mut rig) = rig();
            drop(rig.lines);
            let (notices, mut said) = unbounded_channel();
            let driven = tokio::task::spawn_local(drive(older_agent(&file), who(), conn, w, notices));
            loop {
                if said.recv().await.unwrap().contains("restart the agent") {
                    break;
                }
            }
            assert!(!drain(&mut rig.events).iter().any(|t| t.contains("take")), "no question is asked");
            drop(rig.commands);
            within_long(driven).await;
            assert_eq!(hellos(&file), [(Role::Control, false, true), (Role::Observe, false, true)]);
        });
    }

    #[test]
    fn the_ui_terminal_says_by_notice_asks_by_event_and_wants_secrets_by_request() {
        local(async {
            let (notices, mut said) = unbounded_channel();
            let (events, mut ev) = unbounded_channel();
            let (secrets, mut wanted) = unbounded_channel();
            let mut term = UiTerminal { notices, events, secrets };
            assert!(term.interactive());
            term.say("hello");
            assert_eq!(said.recv().await.as_deref(), Some("hello"));

            let asked = tokio::task::spawn_local(async move {
                let yes = term.confirm("Encrypt it? [y/N] ").await;
                (yes, term.secret("passphrase: ").await)
            });
            let Some(AgentEvent::Ask { questions, reply }) = ev.recv().await else { panic!("no question") };
            assert_eq!((questions[0].question.as_str(), questions[0].confirm), ("Encrypt it?", true));
            reply.send(Some(vec![Answer::Options(vec!["Yes".into()])])).unwrap();
            let want = wanted.recv().await.unwrap();
            assert_eq!(want.prompt, "passphrase: ");
            want.reply.send(Some(Zeroizing::new("hunter2".into()))).unwrap();
            let (yes, secret) = asked.await.unwrap();
            assert!(yes);
            assert_eq!(secret.as_deref().map(String::as_str), Some("hunter2"));
        });
    }

    #[test]
    fn a_question_nobody_answers_is_declined() {
        local(async {
            let (notices, _said) = unbounded_channel();
            let (events, ev) = unbounded_channel();
            let (secrets, wanted) = unbounded_channel();
            let mut term = UiTerminal { notices, events, secrets };
            drop((ev, wanted));
            assert!(!term.confirm("Go on?").await);
            assert!(term.secret("passphrase: ").await.is_none());
        });
    }
}
