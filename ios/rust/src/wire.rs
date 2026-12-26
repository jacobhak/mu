//! One `mu attach --stdio` session over as many connections as it takes. A lost connection is retried a bounded
//! number of times without forcing control. Unreceipted messages are resent, in order and with the same IDs, only to
//! the same agent process on a connection that proves control; otherwise they are reported as uncertain.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::events::{AgentEvent, Command, StatusSnapshot, SubagentStatus, Timing};
use mu_base::message::{Image, UserInput};
use mu_base::models::Thinking;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope, PermissionMode};
use mu_base::request::{RequestUpdate, RequestWatch};
use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
use mu_base::wire::{
    AgentLine, CODEC_V1, ClientLine, Decoded, History, MIN_WIRE, RECEIPT_WIRE, REQUEST_WIRE, Role as WireRole,
    SNAPSHOT_PAGE, SNAPSHOT_WIRE, SnapshotPage, WIRE, WireCommand, WireEvent, decode_line, hello_range,
    negotiate_codec, negotiate_wire, to_line,
};
use mu_front::block::parts::skill_call;
use mu_front::host::schedule::{self, Request as ScheduleRequest, Row as ScheduleRow};
use mu_front::host::sessions::{Spend, SubagentRef, TREE_COST, TreeArgs};
use mu_front::host::work_inspection::{CHILD_TRANSCRIPT, CHILD_TRANSCRIPT_WIRE, ChildArgs};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use zeroize::Zeroizing;

use crate::branch::{Branch, Reply as BranchReply, RewindChoice};
use crate::live_host::{AttachedCall, AttachedRequests};
use crate::terminal;
use crate::tools::{Call, ToolRun, ToolStatus};
use crate::{Approval, Row, SecretPrompt, Snapshot, TranscriptImage};

mod requests;
#[cfg(test)]
pub(crate) use requests::{ArtifactRef, Question};
pub use requests::{ArtifactType, ReplyChoice, Request};
use requests::{Offered, plain};

/// A one-time secret typed for a command approval. Zeroized on drop; never printed.
pub struct SecretText(Zeroizing<String>);

impl SecretText {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }
}

pub enum Action {
    #[cfg(test)]
    Prompt(String),
    Approve(u64, bool),
    /// Allows approval `id` once with the secret it asked for.
    ApproveWithSecret(u64, SecretText),
    /// The app is leaving the foreground: detach, keep the readable state, and reconnect only on `Resume`.
    Suspend,
    Resume,
    Send {
        input: UserInput,
        steer: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Interrupt,
    ClearQueue,
    TakeNewestQueued(BranchReply<()>),
    AcknowledgeDrafts(u64),
    SessionCommand {
        command: Command,
        reply: BranchReply<()>,
    },
    Rename(String),
    /// No replies dismiss the request.
    Respond(u64, Vec<ReplyChoice>),
    Retry,
    RestartRequest(BranchReply<()>),
    DebugRequest(BranchReply<()>),
    ReadRequestLine(oneshot::Sender<Option<String>>),
    /// Stops the running job called so.
    StopJob(String),
    Schedule {
        request: ScheduleRequest,
        reply: ScheduleReply,
    },
    ChildTranscript {
        name: String,
        started_ms: i64,
        reply: oneshot::Sender<Result<Value, String>>,
    },
    AttachedHost(AttachedCall),
    SetModel(String),
    SetThinking(Thinking),
    /// The session's own permission mode, as `/permissions <mode>` sets it; allowed while a turn runs.
    SetPermissions(PermissionMode),
    /// `/permissions` with no argument: says the mode in the status line.
    ShowPermissions,
    /// `/<mode> [prompt]`: turns the mode on, then runs the prompt when there is one.
    EnterMode {
        name: String,
        prompt: Option<String>,
    },
    ExitMode,
    ForkSession(BranchReply<()>),
    ListRewind(BranchReply<Vec<RewindChoice>>),
    Rewind {
        id: String,
        reply: BranchReply<()>,
    },
    /// A page of stored history read for `upto`, the token the transcript was waiting on.
    Prepend {
        upto: String,
        events: Vec<AgentEvent>,
        earlier: Option<String>,
    },
    LoadSnapshotPage {
        upto: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// The output fetched for the row `id` while it waited on `token`.
    ToolResult {
        id: String,
        token: String,
        output: Box<mu_base::tool::ToolOutput>,
    },
    Terminal {
        op: terminal::Op,
        reply: BranchReply<()>,
    },
}

type ScheduleReply = oneshot::Sender<Result<Vec<ScheduleRow>, String>>;

pub(crate) fn snapshot_token(token: &str) -> bool {
    token.starts_with("snapshot:")
}

/// Longest line read from the agent; a longer one is skipped, not buffered.
const MAX_FRAME: usize = 4 << 20;
const HELLO_WAIT: Duration = Duration::from_secs(30);

/// The first wire with `ApprovalRequest::secret`.
const SECRET_WIRE: u32 = 36;
const MAX_SECRET_BYTES: usize = 4096;

/// Retry once immediately, then double the delay from `first` up to `max`. The count of `attempts` restarts only
/// after a connection stayed caught up for `stable`, or on resume, so a flapping link runs out of them.
#[derive(Clone, Copy)]
pub(crate) struct Retry {
    pub attempts: u32,
    pub first: Duration,
    pub max: Duration,
    pub stable: Duration,
}

pub(crate) const RETRY: Retry =
    Retry { attempts: 6, first: Duration::from_secs(1), max: Duration::from_secs(20), stable: Duration::from_secs(10) };

impl Retry {
    fn delay(&self, failures: u32) -> Duration {
        if failures <= 1 {
            return Duration::ZERO;
        }
        self.first.saturating_mul(1 << (failures - 2).min(16)).min(self.max)
    }
}

const WRITE_WAIT: Duration = Duration::from_secs(30);
const SPEND_POLL: Duration = Duration::from_secs(3);
const MAX_ROWS: usize = 5000;
/// Calls whose arguments are kept while they run.
const MAX_OPEN_CALLS: usize = 256;
const MAX_ROW_BYTES: usize = 256 << 10;
pub const MAX_PROMPT_BYTES: usize = 64 << 10;
const MAX_PASTE_RANGES: usize = 1024;
// A single draft must fit back through MAX_FRAME on take-back, including its envelope and image blob references.
const PASTE_FRAME_OVERHEAD: usize = 512;
const PASTE_FRAME_ERROR: &str = "message won't fit the 4 MiB connection limit; split the paste or remove attachments";
const TRANSCRIPT_BYTES: usize = 2 << 20;
pub(crate) const IMAGE_MAX: usize = 5 << 20;
/// Every snapshot copies the inline images, so only small ones travel in it, the newest first; the rest are loaded
/// by hash.
const INLINE_IMAGE_MAX: usize = 256 << 10;
const INLINE_IMAGES_MAX: usize = 1 << 20;
const MAX_ROW_IMAGES: usize = 16;
const CLIENT_MIN: u32 = if MIN_WIRE > RECEIPT_WIRE { MIN_WIRE } else { RECEIPT_WIRE };
/// An approval is offered only when its whole text fits here.
const MAX_APPROVAL_BYTES: usize = 16 << 10;
const MAX_JOBS: usize = 50;
const JOB_TAIL_BYTES: usize = 16 << 10;
const MAX_TODO_PHASES: usize = 20;
const MAX_TODO_TASKS: usize = 50;
const MAX_QUEUE: usize = 50;
const OLDER_NOT_SHOWN: &str =
    "Older history is not shown: this device keeps a bounded transcript. Read it from another client.";

fn validate_prompt_text(text: &str, pasted: &[Range<usize>]) -> Result<(), &'static str> {
    if !pasted.is_empty() && text.len() > MAX_FRAME {
        return Err(PASTE_FRAME_ERROR);
    }
    if pasted.len() > MAX_PASTE_RANGES {
        return Err("too many pasted blocks in one message");
    }
    let mut previous = 0;
    let mut inline = text.len();
    for range in pasted {
        if range.start < previous || range.start >= range.end || text.get(range.clone()).is_none() {
            return Err("invalid pasted text range");
        }
        previous = range.end;
        inline -= range.len();
    }
    if inline > MAX_PROMPT_BYTES {
        return Err("text outside pasted blocks exceeds 64 KiB");
    }
    Ok(())
}

fn validate_paste_frame(input: &UserInput) -> Result<(), &'static str> {
    if input.pasted.is_empty() {
        return Ok(());
    }
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.checked_sub(buf.len()).ok_or(std::io::ErrorKind::InvalidData)?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(MAX_FRAME - PASTE_FRAME_OVERHEAD), input).map_err(|_| PASTE_FRAME_ERROR)
}

fn typed_bash(input: &UserInput) -> Option<Command> {
    if input.literal
        || !input.pasted.is_empty()
        || !input.images.is_empty()
        || input.text.contains(['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'])
    {
        return None;
    }
    let text = input.text.trim().strip_prefix('!')?;
    let (cmd, include) = match text.strip_prefix('!') {
        Some(cmd) => (cmd.trim(), false),
        None => (text.trim(), true),
    };
    (!cmd.is_empty()).then(|| Command::Bash { cmd: cmd.into(), include })
}

/// Each call opens a new agent channel and writes the supplied hello as its first line.
pub(crate) async fn run<S, F, Fut>(
    connect: F,
    take: bool,
    actions: mpsc::Receiver<Action>,
    state: watch::Sender<Snapshot>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    F: FnMut(Vec<u8>) -> Fut + Send,
    Fut: Future<Output = Result<S>> + Send,
{
    run_with(connect, take, actions, state, MAX_FRAME, HELLO_WAIT, RETRY).await
}

/// A stored conversation shown from one page of history; later pages and tool outputs arrive as actions.
pub(crate) async fn run_cold(
    path: String,
    title: String,
    cwd: String,
    load: impl Future<Output = Result<mu_front::host::history::Page>>,
    mut actions: mpsc::Receiver<Action>,
    state: watch::Sender<Snapshot>,
) -> Result<()> {
    let mut model = Model::new();
    model.cold = true;
    model.publish(&state);
    let Wait::Done(page) = serving(load, &mut actions, &mut model, &state).await else { return Ok(()) };
    let page = page?;
    model.connected = true;
    model.cwd = cwd;
    model.agent_status = Some(StatusSnapshot {
        session_path: Some(path),
        title: Some(title).filter(|t| !t.is_empty()),
        ..Default::default()
    });
    model.earlier = page.earlier;
    for e in page.events {
        model.event(e);
    }
    model.open = false;
    model.ready = true;
    model.publish(&state);
    while let Some(action) = actions.recv().await {
        match action {
            Action::Suspend => model.link = Link::Paused,
            Action::Resume => model.link = Link::Live,
            Action::ReadRequestLine(reply) => {
                let _ = reply.send(None);
                continue;
            }
            action => {
                model.action(action);
            }
        }
        model.publish(&state);
    }
    Ok(())
}

/// Why a connection ended without ending the session.
enum Failure {
    /// The link broke or went silent: worth another connection.
    Lost(anyhow::Error),
    /// The peer refused or is not a mu agent of a usable wire: another connection would not help.
    Fatal(anyhow::Error),
    /// An older host: another client holds the session and this one may only observe.
    Busy,
}

enum Ended {
    Done,
    Suspended,
}

enum Wait<T> {
    Done(T),
    Closed,
    Suspend,
}

/// Waits for `work` while answering actions the way a session with no connection does.
async fn serving<T>(
    work: impl Future<Output = T>,
    actions: &mut mpsc::Receiver<Action>,
    model: &mut Model,
    state: &watch::Sender<Snapshot>,
) -> Wait<T> {
    tokio::pin!(work);
    loop {
        tokio::select! {
            out = &mut work => return Wait::Done(out),
            action = actions.recv() => match action {
                None => return Wait::Closed,
                Some(Action::Suspend) => return Wait::Suspend,
                Some(Action::ReadRequestLine(reply)) => { let _ = reply.send(None); }
                Some(action) => {
                    model.action(action);
                    model.publish(state);
                }
            },
        }
    }
}

async fn run_with<S, F, Fut>(
    mut connect: F,
    take: bool,
    mut actions: mpsc::Receiver<Action>,
    state: watch::Sender<Snapshot>,
    max_frame: usize,
    hello_wait: Duration,
    retry: Retry,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
    F: FnMut(Vec<u8>) -> Fut + Send,
    Fut: Future<Output = Result<S>> + Send,
{
    let mut model = Model::new();
    model.publish(&state);
    let mut role = WireRole::Control;
    let mut failures = 0u32;
    let result = loop {
        if model.link == Link::Paused {
            loop {
                match actions.recv().await {
                    None => break,
                    Some(Action::ReadRequestLine(reply)) => {
                        let _ = reply.send(None);
                    }
                    Some(Action::Resume) => {
                        failures = 0;
                        model.link = Link::Reconnecting { attempt: 0, max: retry.attempts };
                        model.publish(&state);
                        break;
                    }
                    Some(action) => {
                        model.action(action);
                        model.publish(&state);
                    }
                }
            }
            if model.link == Link::Paused {
                break Ok(());
            }
        }
        let hello = ClientLine::Hello {
            wire: WIRE,
            min_wire: Some(CLIENT_MIN),
            version: format!("mu-ios-spike {}", env!("CARGO_PKG_VERSION")),
            reconnect: model.was_connected,
            host: "mu-ios".into(),
            client: model.client.clone(),
            take: take && !model.was_connected && role == WireRole::Control,
            role,
            attend: true,
            host_only: false,
            history: History::Recent(0),
            snapshot: true,
            history_checkpoint: None,
            codec: Some(CODEC_V1.into()),
        };
        let mut line = to_line(&hello).into_bytes();
        line.push(b'\n');
        let failure = match serving(connect(line), &mut actions, &mut model, &state).await {
            Wait::Closed => break Ok(()),
            Wait::Suspend => {
                model.pause();
                model.publish(&state);
                continue;
            }
            Wait::Done(Err(e)) => Failure::Lost(e),
            Wait::Done(Ok(stream)) => {
                model.legacy_busy = role == WireRole::Observe;
                match drive(stream, &mut actions, &state, &mut model, max_frame, hello_wait).await {
                    Ok(Ended::Done) => break Ok(()),
                    Ok(Ended::Suspended) => {
                        role = WireRole::Control;
                        model.pause();
                        model.publish(&state);
                        continue;
                    }
                    Err(f) => {
                        if model.ready_since.is_some_and(|since| since.elapsed() >= retry.stable) {
                            failures = 0;
                        }
                        f
                    }
                }
            }
        };
        match failure {
            Failure::Fatal(e) => break Err(e),
            Failure::Busy if role == WireRole::Control => {
                role = WireRole::Observe;
                model.connection_lost();
                model.publish(&state);
            }
            Failure::Busy => break Err(anyhow!("the agent refused to share this conversation")),
            Failure::Lost(e) => {
                role = WireRole::Control;
                if !model.was_connected || failures >= retry.attempts {
                    break Err(e);
                }
                failures += 1;
                model.connection_lost();
                model.link = Link::Reconnecting { attempt: failures, max: retry.attempts };
                model.publish(&state);
                let delay = retry.delay(failures);
                if delay.is_zero() {
                    continue;
                }
                match serving(tokio::time::sleep(delay), &mut actions, &mut model, &state).await {
                    Wait::Closed => break Ok(()),
                    Wait::Suspend => {
                        model.pause();
                        model.publish(&state);
                    }
                    Wait::Done(()) => {}
                }
            }
        }
    };
    model.finish(result.as_ref().err().map(|e| format!("{e:#}")), &state);
    model.publish(&state);
    result
}

async fn drive(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send,
    actions: &mut mpsc::Receiver<Action>,
    state: &watch::Sender<Snapshot>,
    model: &mut Model,
    max_frame: usize,
    hello_wait: Duration,
) -> Result<Ended, Failure> {
    let (reader, writer) = tokio::io::split(stream);
    let mut lines = WireReader::new(reader, max_frame);
    let mut writer = WireWriter::new(writer);

    model.begin_connection();

    let answer = match serving(tokio::time::timeout(hello_wait, lines.next_frame()), actions, model, state).await {
        Wait::Done(answer) => answer,
        Wait::Closed => return Ok(Ended::Done),
        Wait::Suspend => {
            let _ = send(&mut writer, &ClientLine::Detach).await;
            return Ok(Ended::Suspended);
        }
    };
    let first = match answer
        .map_err(|_| Failure::Lost(anyhow!("no agent answered within {}s", hello_wait.as_secs())))?
        .map_err(|e| Failure::Lost(anyhow::Error::new(e).context("reading from the agent")))?
    {
        ReadFrame::Value(v) => v,
        ReadFrame::Bad(_) => return Err(Failure::Fatal(anyhow!("the stream is not from a mu agent"))),
        ReadFrame::Oversized => return Err(Failure::Fatal(anyhow!("the agent's first line is too large"))),
        ReadFrame::Eof => return Err(Failure::Lost(anyhow!("the stream ended before an agent answered"))),
    };
    let use_deflate = match decode_value(first) {
        Some(AgentLine::Hello { wire, min_wire, host, codec, .. }) => {
            let (min, max) = hello_range(wire, min_wire);
            let wire = negotiate_wire(min, max, CLIENT_MIN, WIRE).map_err(|m| Failure::Fatal(anyhow!("{m}")))?;
            let use_deflate = negotiate_codec(wire, codec.as_deref()).as_deref() == Some(CODEC_V1);
            let token = host["process_token"].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
            model.hello(wire, token);
            if let Some(cwd) = host["cwd"].as_str().filter(|cwd| !cwd.is_empty()) {
                model.cwd = cwd.to_owned();
            }
            use_deflate
        }
        Some(AgentLine::Busy { .. }) => return Err(Failure::Busy),
        Some(AgentLine::Error(e)) => return Err(Failure::Fatal(anyhow!("the agent refused the connection: {e}"))),
        _ => return Err(Failure::Fatal(anyhow!("the stream is not from a mu agent"))),
    };
    if use_deflate {
        lines.enable_deflate_v1(Direction::AgentToClient);
        writer.enable_deflate_v1();
    }
    model.connected = true;
    model.publish(state);

    let mut spend_tick = tokio::time::interval(SPEND_POLL);
    spend_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // First tick fires immediately; skip it so we only poll after SPEND_POLL.
    spend_tick.tick().await;
    let mut snapshot_dirty = false;

    loop {
        tokio::select! {
            frame = lines.next_frame() => {
                let was_ready = model.ready;
                let changed = match frame.context("reading from the agent").map_err(Failure::Lost)? {
                    ReadFrame::Eof => return Err(Failure::Lost(anyhow!("connection lost"))),
                    ReadFrame::Oversized => { model.skipped_oversized(); true }
                    ReadFrame::Bad(_) => { model.unreadable(); true }
                    ReadFrame::Value(v) => match decode_value(v) {
                        Some(AgentLine::HostReply { id, result }) => {
                            if let Some((_, reply)) = model.schedule_request.take_if(|(pending, _)| *pending == id) {
                                let rows = result.and_then(|rows| serde_json::from_value(rows)
                                    .map_err(|_| "The agent returned an invalid schedule".to_owned()));
                                let _ = reply.send(rows);
                                continue;
                            }
                            if let Some((_, reply)) = model.child_request.take_if(|(pending, _)| *pending == id) {
                                let _ = reply.send(result);
                                continue;
                            }
                            if model.spend_request == Some(id) {
                                model.spend_reply(id, result);
                            } else if let Some(reply) = model.attached.take_reply(id) {
                                let _ = reply.send(result);
                                continue;
                            } else if model.snapshot_reply(id, result, state) {
                                continue;
                            }
                            true
                        }
                        Some(AgentLine::Event(WireEvent::Event(e @ AgentEvent::Request(RequestUpdate::Progress)))) => {
                            model.event(e);
                            false
                        }
                        Some(line) => {
                            let (out, flow) = model.agent_line(line).map_err(Failure::Fatal)?;
                            for l in &out {
                                send(&mut writer, l).await.map_err(Failure::Lost)?;
                            }
                            if flow == Flow::Done {
                                return Ok(Ended::Done);
                            }
                            true
                        }
                        None => { model.unreadable(); true }
                    },
                };
                snapshot_dirty |= changed;
                if model.ready {
                    if let Some(line) = model.request_spend() {
                        send(&mut writer, &line).await.map_err(Failure::Lost)?;
                    }
                    if !was_ready || (snapshot_dirty && !lines.has_buffered()) {
                        model.publish(state);
                        snapshot_dirty = false;
                    }
                }
            }
            _ = spend_tick.tick(), if model.has_running_subagent() && model.spend_request.is_none() => {
                model.spend_dirty = true;
                if let Some(line) = model.request_spend() {
                    send(&mut writer, &line).await.map_err(Failure::Lost)?;
                }
            }
            action = actions.recv() => {
                let Some(action) = action else {
                    // Best effort: the session is over either way.
                    let _ = send(&mut writer, &ClientLine::Detach).await;
                    return Ok(Ended::Done);
                };
                if matches!(action, Action::Suspend) {
                    let _ = send(&mut writer, &ClientLine::Detach).await;
                    return Ok(Ended::Suspended);
                }
                let read_only = matches!(action, Action::ReadRequestLine(_));
                for l in model.action(action) {
                    send(&mut writer, &l).await.map_err(Failure::Lost)?;
                }
                if !read_only {
                    model.publish(state);
                    snapshot_dirty = false;
                }
            }
        }
    }
}

async fn send<W: AsyncWrite + Unpin>(w: &mut WireWriter<W>, line: &ClientLine) -> Result<()> {
    tokio::time::timeout(WRITE_WAIT, w.send_client_line(line))
        .await
        .map_err(|_| anyhow!("writing to the agent timed out"))?
        .context("writing to the agent")
}

/// `None`: malformed. A variant this build lacks reads as an ignored `Pushed`.
fn decode_value(value: serde_json::Value) -> Option<AgentLine> {
    match decode_line::<AgentLine>(value) {
        Decoded::Line(l) => Some(l),
        Decoded::Unknown => Some(AgentLine::Pushed { name: String::new(), data: serde_json::Value::Null }),
        Decoded::Malformed(_) => None,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Flow {
    Go,
    Done,
}

/// What a message was sent as, to send it again unchanged.
#[derive(Clone, Copy)]
enum Kind {
    Prompt,
    FollowUp,
    Steer,
}

struct Pending {
    shown: String,
    kind: Kind,
    input: UserInput,
}

impl Pending {
    fn line(&self, id: u64) -> ClientLine {
        let input = self.input.clone();
        let command = match self.kind {
            Kind::Prompt => Command::Prompt(input),
            Kind::FollowUp => Command::FollowUp(input),
            Kind::Steer => Command::Steer(input),
        };
        ClientLine::Message { id, command }
    }
}

struct Offer {
    text: String,
    secret: Option<SecretPrompt>,
}

struct PageRequest {
    id: u64,
    upto: String,
    reply: oneshot::Sender<Result<(), String>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Link {
    #[default]
    Live,
    Reconnecting {
        attempt: u32,
        max: u32,
    },
    Paused,
}

enum OpenCall {
    Preparing { call: Call, json: mu_front::partial_json::Partial, room: usize },
    Running(Call),
}

/// The calls whose rows hold back their output, by token (call ids repeat across turns), and the bytes they take
/// of the transcript's budget.
#[derive(Default)]
struct DeferredCalls {
    calls: BTreeMap<String, Call>,
    bytes: usize,
}

impl DeferredCalls {
    fn weight(token: &str, call: &Call) -> usize {
        token.len() + call.name.len() + call.args.to_string().len()
    }

    fn weigh(&self, token: &str) -> usize {
        self.calls.get(token).map_or(0, |call| Self::weight(token, call))
    }

    fn insert(&mut self, token: String, call: Call) {
        self.remove(&token);
        self.bytes += Self::weight(&token, &call);
        self.calls.insert(token, call);
    }

    fn remove(&mut self, token: &str) -> Option<Call> {
        let call = self.calls.remove(token)?;
        self.bytes -= Self::weight(token, &call);
        Some(call)
    }

    fn append(&mut self, other: Self) {
        for (token, call) in other.calls {
            self.insert(token, call);
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Default)]
struct Model {
    /// Stands for this client across connections.
    client: String,
    connection_generation: u64,
    link: Link,
    /// The wire negotiated on the current connection.
    wire: u32,
    token: Option<String>,
    /// A partial handshake must never change which process owns the outstanding messages.
    caught_up_token: Option<String>,
    /// An agent has answered a hello on some earlier connection.
    was_connected: bool,
    received_snapshot: bool,
    page_id: u64,
    page_request: Option<PageRequest>,
    schedule_request: Option<(u64, ScheduleReply)>,
    child_request: Option<(u64, oneshot::Sender<Result<Value, String>>)>,
    spend_request: Option<u64>,
    spend_dirty: bool,
    spend_unsupported: bool,
    spend_retries: u8,
    subagent_cost: f64,
    child_costs: BTreeMap<PathBuf, f64>,
    attached: AttachedRequests,
    /// Requests answered on a connection that dropped; whether the answer arrived is not known.
    dropped_answers: BTreeSet<u64>,
    rows: Vec<Row>,
    /// The last assistant or thinking row is still receiving chunks.
    open: bool,
    /// Calls that have started and not ended, for their results.
    calls: BTreeMap<String, OpenCall>,
    /// Live events of calls with no row here, which an older snapshot page may still hold as running.
    missed: BTreeMap<String, Vec<AgentEvent>>,
    connected: bool,
    control: bool,
    ready: bool,
    /// When this connection caught up.
    ready_since: Option<tokio::time::Instant>,
    running: bool,
    turn_started_ms: Option<i64>,
    compacting: bool,
    bytes: usize,
    ended: Option<String>,
    note: Option<String>,
    /// An older host admits one controller and refused this client: the explanation shown instead of the status.
    legacy_busy: bool,
    offered: BTreeMap<u64, Offer>,
    /// Asks and reviews, answered through `Action::Respond`.
    requests: BTreeMap<u64, Offered>,
    queue: Vec<String>,
    discard_pops: usize,
    take_pending: bool,
    last_take: u64,
    received_take: u64,
    draft_receipts: BTreeMap<u64, u64>,
    accepted_draft: Option<u64>,
    restored_drafts: Vec<crate::RestoredDraft>,
    last_draft: u64,
    cwd: String,
    jobs: Vec<SubagentStatus>,
    /// The newest lines of output of each running bash job, by name, oldest first.
    job_tail: BTreeMap<String, Vec<String>>,
    todo: Vec<mu_base::todo::Phase>,
    /// Approvals and requests this client has answered and the agent has not yet confirmed.
    answering: BTreeSet<u64>,
    /// Messages sent and not yet receipted.
    inflight: BTreeMap<u64, Pending>,
    last_id: u64,
    /// The host's row of the session, as last pushed on this connection.
    session_row: Option<crate::membership::SessionRow>,
    /// Reading stored history: there is no agent.
    cold: bool,
    /// The newest status the agent sent: model, thinking level and session file.
    agent_status: Option<StatusSnapshot>,
    branch: Branch,
    permissions: Option<PermissionMode>,
    /// The stored conversation goes on before the first row, up to this session entry.
    earlier: Option<String>,
    deferred_calls: DeferredCalls,
    history_preview: Option<String>,
    /// The last turn failed or was aborted and nothing has run since.
    failed: bool,
    request_watch: RequestWatch,
    /// First row of this HTTP attempt; older rows survive a request restart.
    attempt_start: Option<usize>,
    terminal: terminal::Pane,
}

impl Model {
    fn new() -> Self {
        Self { client: uuid::Uuid::new_v4().to_string(), ..Self::default() }
    }

    fn snapshot(&self) -> Snapshot {
        let approval = self.offered.iter().find(|(id, _)| !self.answering.contains(id)).map(|(id, o)| Approval {
            id: *id,
            text: o.text.clone(),
            secret: o.secret.clone(),
        });
        let request = self.requests.iter().find(|(id, _)| !self.answering.contains(id)).map(|(_, o)| o.view.clone());
        let status = self.agent_status.as_ref();
        let mut rows = self.rows.clone();
        let active: BTreeMap<_, _> = self.jobs.iter().filter(|j| j.state.is_active()).map(|j| (&j.name, j)).collect();
        for run in rows.iter_mut().filter_map(|row| row.tool.as_mut()) {
            // A requested task name is not necessarily the job ID assigned by the host.
            if run.activity == "delegate" {
                let mut jobs = self.jobs.iter().filter(|j| j.call.as_deref() == Some(&run.id));
                if let Some(job) = jobs.next()
                    && jobs.next().is_none()
                {
                    run.job = Some(job.name.clone());
                }
            }
            if let Some(job) = run.job.as_ref().and_then(|id| active.get(id)) {
                let state = if job.state == mu_base::events::SubagentState::Queued { "Queued" } else { "Running" };
                run.live_job = Some(state.into());
                run.live_job_started_ms =
                    job.started.duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| d.as_millis().try_into().ok());
            }
        }
        Snapshot {
            connection_generation: self.connection_generation,
            rows,
            reconnecting: matches!(self.link, Link::Reconnecting { .. }),
            paused: self.link == Link::Paused,
            approval,
            status: self.status(),
            control: self.control,
            ready: self.ready,
            running: self.running,
            turn_started_ms: self.turn_started_ms.filter(|_| self.running),
            compacting: self.compacting,
            sending: self.ready && (!self.inflight.is_empty() || !self.answering.is_empty()),
            queue: self.queue.clone(),
            request,
            jobs: self.job_lines(),
            model: status.map(|s| s.model_name.clone()).unwrap_or_default(),
            model_id: status.map(|s| s.model_id.clone()).unwrap_or_default(),
            reasoning: status.is_some_and(|s| s.reasoning),
            thinking: status.map(|s| s.thinking.clone()).unwrap_or_default(),
            persistent: status.is_some_and(|s| s.persistent),
            permissions: self.permissions.map(|m| m.as_str().to_owned()).unwrap_or_default(),
            mode: status.and_then(|s| s.mode.as_deref()).map(|m| plain(m, 60)).unwrap_or_default(),
            can_retry: self.failed && !self.running && self.ready && self.control,
            request_active: self.request_active(),
            session_path: status.and_then(|s| s.session_path.clone()).unwrap_or_default(),
            session_id: status
                .and_then(|s| s.session_path.as_deref())
                .map(std::path::Path::new)
                .map(mu_base::live::id_of)
                .unwrap_or_default(),
            title: status.and_then(|s| s.title.clone()).unwrap_or_default(),
            cwd: self.cwd.clone(),
            context_tokens: status.and_then(|s| s.context_tokens),
            context_window: status.map_or(0, |s| s.context_window),
            cost: status.map_or(0.0, |s| s.cost),
            subagent_cost: self.subagent_cost,
            pr_links: status.into_iter().flat_map(|s| &s.pr_links).map(crate::PrLinkRow::from).collect(),
            session_row: self.session_row.clone().filter(|row| {
                status
                    .and_then(|s| s.session_path.as_deref())
                    .is_some_and(|p| mu_base::live::id_of(std::path::Path::new(p)) == row.id)
            }),
            cold: self.cold,
            can_take_queued: self.ready
                && self.control
                && self.wire >= 45
                && !self.queue.is_empty()
                && !self.take_pending
                && self.discard_pops == 0,
            restored_drafts: self.restored_drafts.clone(),
            earlier: self.earlier.clone(),
            history_preview: self.history_preview.clone().filter(|_| {
                self.earlier.is_some()
                    && !self
                        .rows
                        .iter()
                        .any(|r| matches!(r.role.as_str(), "user" | "assistant") && !r.text.trim().is_empty())
            }),
            job_details: self.job_details(),
            todo: self.todo_view(),
            terminal: self.terminal.state(self.terminal_live()),
        }
    }

    fn request_active(&self) -> bool {
        self.ready
            && self.running
            && self.wire >= REQUEST_WIRE
            && self.request_watch.trace.as_ref().is_some_and(|t| t.live())
    }

    fn request_line(&self, now: Instant) -> Option<String> {
        if !self.request_active() {
            return None;
        }
        #[cfg(feature = "demo")]
        {
            static STALL_AFTER: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
            let stall_after = *STALL_AFTER.get_or_init(|| {
                std::env::var("MU_TEST_STALL_AFTER_MS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                    .filter(|&ms| ms > 0)
                    .map(Duration::from_millis)
                    .unwrap_or(mu_base::request::STALL_AFTER)
            });
            self.request_watch.line_with_stall_after(now, stall_after)
        }
        #[cfg(not(feature = "demo"))]
        {
            self.request_watch.line(now)
        }
    }

    fn clear_request_trace(&mut self) {
        self.request_watch.trace = None;
        self.attempt_start = None;
    }

    fn terminal_live(&self) -> terminal::Live {
        if self.ended.is_some() || self.link != Link::Live || !self.ready {
            terminal::Live::Offline
        } else if self.control {
            terminal::Live::Controller
        } else {
            terminal::Live::Observer
        }
    }

    /// Opens a read-only view of each running call on a terminal that no controller offered to this client.
    fn watch_terminals(&mut self) {
        if self.control {
            return;
        }
        for (id, call) in &self.calls {
            if let OpenCall::Running(call) = call
                && call.name == "bash"
                && call.args["pty"].as_bool() == Some(true)
                && let Some(run) = self.tool_index(id).and_then(|i| self.rows[i].tool.as_ref())
            {
                self.terminal.watch(id, clip(&run.title, 200), &run.output);
            }
        }
    }

    fn todo_view(&self) -> Vec<crate::TodoPhase> {
        use mu_base::todo::Status;
        self.todo
            .iter()
            .take(MAX_TODO_PHASES)
            .map(|p| crate::TodoPhase {
                name: plain(&p.name, 80),
                tasks: p
                    .tasks
                    .iter()
                    .take(MAX_TODO_TASKS)
                    .map(|t| crate::TodoTask {
                        content: plain(&t.content, 200),
                        status: match t.status {
                            Status::Pending => "pending",
                            Status::InProgress => "in_progress",
                            Status::Completed => "completed",
                            Status::Abandoned => "abandoned",
                            Status::Blocked => "blocked",
                        }
                        .into(),
                        blocker: t.blocker.as_deref().map(|b| plain(b, 160)).unwrap_or_default(),
                    })
                    .collect(),
            })
            .collect()
    }

    fn visible_jobs(jobs: &[SubagentStatus]) -> Vec<&SubagentStatus> {
        let mut ordered: Vec<_> = jobs.iter().collect();
        ordered.sort_by_key(|j| !j.state.is_active());
        ordered.truncate(MAX_JOBS);
        ordered
    }

    fn job_details(&self) -> Vec<crate::JobDetail> {
        Self::visible_jobs(&self.jobs)
            .into_iter()
            .map(|j| {
                let bash = j.kind == mu_base::events::JobKind::Bash;
                let tail = self.job_tail.get(&j.name).filter(|t| !t.is_empty());
                // Before the first output, a bash job's last line is its shortened command.
                let preview =
                    bash && (j.last == j.task || j.last.strip_suffix('…').is_some_and(|s| j.task.starts_with(s)));
                let output = tail.and_then(|t| t.last()).or_else(|| (!preview).then_some(&j.last));
                let since_epoch = j.started.duration_since(std::time::UNIX_EPOCH).ok();
                crate::JobDetail {
                    tail: tail.cloned().unwrap_or_default(),
                    result: j.result_line.as_deref().map(|r| plain(r, 240)).unwrap_or_default(),
                    name: plain(&j.name, 60),
                    kind: if bash { "bash".into() } else { plain(&j.agent, 40) },
                    is_subagent: !bash,
                    state: match j.state {
                        mu_base::events::SubagentState::Queued => "queued",
                        mu_base::events::SubagentState::Running => "running",
                        mu_base::events::SubagentState::Done => "done",
                        mu_base::events::SubagentState::Failed => "failed",
                    }
                    .into(),
                    task: plain(&j.task, 240),
                    output: output.map(|line| plain(line, 240)).unwrap_or_default(),
                    note: j.note.as_deref().map(|n| plain(n, 80)).unwrap_or_default(),
                    model: j.model.as_deref().map(|m| plain(m, 240)).unwrap_or_default(),
                    ports: j.ports.clone(),
                    tools: j.tools,
                    started: since_epoch.map_or(0, |d| d.as_secs() as i64),
                    started_ms: since_epoch.and_then(|d| d.as_millis().try_into().ok()),
                    duration_ms: j
                        .ended
                        .and_then(|end| end.duration_since(j.started).ok())
                        .and_then(|d| d.as_millis().try_into().ok()),
                    cost: (!bash)
                        .then(|| j.session.as_ref().and_then(|p| self.child_costs.get(p).copied()).filter(|c| *c > 0.0))
                        .flatten(),
                }
            })
            .collect()
    }

    fn job_lines(&self) -> Vec<String> {
        self.jobs
            .iter()
            .filter(|j| j.state.is_active())
            .take(MAX_JOBS)
            .map(|j| {
                let kind = if j.kind == mu_base::events::JobKind::Bash { "bash".into() } else { plain(&j.agent, 40) };
                let detail = self.job_tail.get(&j.name).and_then(|t| t.last()).unwrap_or(&j.last);
                let detail = if detail.is_empty() { &j.task } else { detail };
                format!("{kind} {}: {}", plain(&j.name, 60), plain(detail, 160))
            })
            .collect()
    }

    fn publish(&self, state: &watch::Sender<Snapshot>) {
        if self.ready || self.ended.is_some() {
            state.send_replace(self.snapshot());
            return;
        }
        // Catch-up is staged in the model. Change only the connection state until the whole tail is ready.
        let status = self.status();
        let reconnecting = matches!(self.link, Link::Reconnecting { .. });
        let paused = self.link == Link::Paused;
        let terminal = self.terminal.state(self.terminal_live());
        state.send_if_modified(|s| {
            if s.status == status
                && s.reconnecting == reconnecting
                && s.paused == paused
                && !s.ready
                && s.terminal == terminal
            {
                return false;
            }
            s.status = status;
            s.reconnecting = reconnecting;
            s.paused = paused;
            s.ready = false;
            s.control = false;
            s.running = false;
            s.compacting = false;
            s.sending = false;
            s.approval = None;
            s.request = None;
            s.can_retry = false;
            s.request_active = false;
            s.earlier = None;
            s.history_preview = None;
            s.terminal = terminal;
            true
        });
    }

    /// A new connection starts; what the last one showed stays readable until this one has caught up.
    fn begin_connection(&mut self) {
        self.connection_generation += 1;
        self.clear_request_trace();
        self.connected = false;
        self.ready = false;
        self.ready_since = None;
        self.control = false;
        self.running = false;
        self.turn_started_ms = None;
        self.compacting = false;
        self.open = false;
        self.calls.clear();
        self.deferred_calls.clear();
        self.missed.clear();
        self.received_snapshot = false;
        self.earlier = None;
        self.history_preview = None;
        self.rows.clear();
        self.bytes = 0;
        self.queue.clear();
        self.jobs.clear();
        self.job_tail.clear();
        self.todo.clear();
        self.offered.clear();
        self.requests.clear();
        self.answering.clear();
        self.agent_status = None;
        self.session_row = None;
        self.permissions = None;
        self.failed = false;
        self.token = None;
        self.spend_request = None;
        self.spend_dirty = false;
        self.spend_unsupported = false;
        self.spend_retries = 0;
        self.subagent_cost = 0.0;
        self.child_costs.clear();
    }

    fn hello(&mut self, wire: u32, token: Option<String>) {
        self.wire = wire;
        self.token = token;
        self.was_connected = true;
    }

    /// The connection is gone. Requests cannot be answered any more and are shown again only if the agent still
    /// has them; messages without a receipt wait for the next connection to decide.
    fn connection_lost(&mut self) {
        self.clear_request_trace();
        self.branch.disconnect();
        self.page_request = None;
        self.schedule_request = None;
        self.child_request = None;
        self.spend_request = None;
        self.spend_dirty = true;
        self.spend_unsupported = false;
        self.spend_retries = 0;
        self.attached.clear();
        self.rows.clear();
        self.bytes = 0;
        self.dropped_answers.extend(std::mem::take(&mut self.answering));
        self.connected = false;
        self.ready = false;
        self.control = false;
        self.running = false;
        self.turn_started_ms = None;
        self.compacting = false;
        self.open = false;
        self.calls.clear();
        self.deferred_calls.clear();
        self.missed.clear();
        self.offered.clear();
        self.requests.clear();
        self.queue.clear();
        self.jobs.clear();
        self.job_tail.clear();
        self.todo.clear();
        self.discard_pops = 0;
        self.terminal.connection_lost();
        if std::mem::take(&mut self.take_pending) {
            self.note =
                Some("Queue take-back was not confirmed. Check the conversation and queue before sending again".into());
        }
    }

    fn pause(&mut self) {
        self.connection_lost();
        self.link = Link::Paused;
        self.note = None;
    }

    /// The new connection has everything the agent sent. Decide the fate of each message without a receipt.
    fn caught_up(&mut self) -> Vec<ClientLine> {
        self.ready = true;
        self.spend_dirty = true;
        self.ready_since.get_or_insert_with(tokio::time::Instant::now);
        self.link = Link::Live;
        self.bytes = self.rows.iter().map(Row::weight).sum();
        for id in std::mem::take(&mut self.dropped_answers) {
            if !self.offered.contains_key(&id) && !self.requests.contains_key(&id) {
                self.row(
                    "notice",
                    format!(
                        "Request {id} was answered just as the connection dropped: check the conversation to see \
                         whether the agent received it"
                    ),
                );
            }
        }
        let rows = &self.rows;
        self.terminal.caught_up(|id| {
            let run = rows.iter().rev().find_map(|r| r.tool.as_ref().filter(|t| t.id == id))?;
            Some((run.status == ToolStatus::Running, run.output.clone()))
        });
        self.watch_terminals();
        let same_process = self.token.is_some() && self.token == self.caught_up_token;
        self.caught_up_token.clone_from(&self.token);
        let mut lines = Vec::new();
        if same_process
            && self.control
            && self.wire >= 45
            && let Some(id) = self.accepted_draft
        {
            lines.push(ClientLine::Command(WireCommand::Command(Command::AcceptQueuedDraft(id))));
        }
        if same_process && self.control && self.wire >= RECEIPT_WIRE {
            lines.extend(self.inflight.iter().map(|(id, p)| p.line(*id)));
        } else {
            self.uncertain();
        }
        lines
    }

    /// Reports every message without a receipt as possibly delivered. Nothing is sent again.
    fn uncertain(&mut self) {
        for p in std::mem::take(&mut self.inflight).into_values() {
            self.row(
                "notice",
                format!("Delivery not confirmed: check the conversation before resending: {}", clip(&p.shown, 200)),
            );
        }
    }

    fn status(&self) -> String {
        let base = if let Some(why) = &self.ended {
            format!("disconnected: {why}")
        } else if self.link == Link::Paused {
            "paused: app in background".into()
        } else if let Link::Reconnecting { attempt, max } = self.link {
            if attempt == 0 { "reconnecting".into() } else { format!("reconnecting (retry {attempt} of {max})") }
        } else if !self.connected {
            "connecting".into()
        } else if !self.ready {
            "catching up".into()
        } else if self.cold {
            "reading".into()
        } else if !self.control {
            "observing".into()
        } else if self.running {
            "working".into()
        } else {
            "idle".into()
        };
        match (&self.note, &self.ended) {
            (_, None) if self.ready && !self.control && self.legacy_busy => {
                "Older agent: restart the agent to send from here.".into()
            }
            (Some(n), None) => format!("{base}: {n}"),
            _ => base,
        }
    }

    fn row(&mut self, role: &str, text: impl Into<String>) {
        self.open = false;
        let mut text = text.into();
        truncate(&mut text);
        let mut row = Row::text(role, text);
        if role == "assistant" && self.cwd.starts_with('/') {
            row.source_cwd = Some(self.cwd.clone());
        }
        self.bytes += row.weight();
        self.rows.push(row);
        self.trim();
    }

    fn restore_draft(&mut self, input: UserInput) {
        let pasted = if input.command.is_none() && validate_prompt_text(&input.text, &input.pasted).is_ok() {
            input.pasted.into_iter().map(|r| crate::PasteRange { start: r.start as u32, end: r.end as u32 }).collect()
        } else {
            Vec::new()
        };
        self.last_draft += 1;
        self.restored_drafts.push(crate::RestoredDraft {
            id: self.last_draft,
            text: input.command.unwrap_or(input.text),
            pasted,
            images: input
                .images
                .into_iter()
                .map(|i| crate::TranscriptImage { blob: i.blob, data: STANDARD.decode(i.data).unwrap_or_default() })
                .collect(),
        });
    }

    fn user_row(&mut self, text: String, images: Vec<Image>) {
        self.row("user", text);
        if !images.is_empty()
            && let Some(row) = self.rows.last_mut()
        {
            self.bytes -= row.weight();
            row.images = images.into_iter().take(MAX_ROW_IMAGES).map(transcript_image).collect();
            self.bytes += row.weight();
            self.trim_images();
            self.trim();
        }
    }

    fn trim_images(&mut self) {
        let mut held = 0;
        for image in self.rows.iter_mut().rev().flat_map(|row| row.images.iter_mut().rev()) {
            held += image.data.len();
            if held > INLINE_IMAGES_MAX {
                image.data = Vec::new();
            }
        }
    }

    fn tool_row(&mut self, run: ToolRun) {
        self.open = false;
        let mut row = Row::text("tool", run.line());
        row.tool = Some(run);
        self.bytes += row.weight();
        self.rows.push(row);
        self.trim();
    }

    fn tool_index(&self, id: &str) -> Option<usize> {
        self.rows.iter().rposition(|r| r.tool.as_ref().is_some_and(|t| t.id == id))
    }

    /// Changes the row of the call `id`, if the transcript still has it; the newest rows are the likely ones.
    fn tool_update(&mut self, id: &str, change: impl FnOnce(&mut ToolRun)) -> bool {
        let Some(i) = self.tool_index(id) else {
            return false;
        };
        self.change_row(i, change);
        true
    }

    fn change_row(&mut self, i: usize, change: impl FnOnce(&mut ToolRun)) {
        let row = &mut self.rows[i];
        self.bytes -= row.weight();
        if let Some(run) = row.tool.as_mut() {
            change(run);
            row.text = run.line();
        }
        self.bytes += row.weight();
        self.trim();
    }

    fn tool_result(&mut self, id: &str, token: &str, output: &mu_base::tool::ToolOutput) {
        let waits = |r: &Row| r.tool.as_ref().is_some_and(|t| t.id == id && t.deferred.as_deref() == Some(token));
        if self.ready
            && let Some(i) = self.rows.iter().position(waits)
            && let Some(call) = self.deferred_calls.remove(token)
        {
            self.change_row(i, |run| run.finish(&call, output));
        }
    }

    fn timing_row(&mut self, role: &str, text: &str, started_ms: i64, duration_ms: u64) {
        self.row(role, text);
        if let Some(row) = self.rows.last_mut() {
            row.started_ms = Some(started_ms);
            row.duration_ms = Some(duration_ms);
        }
    }

    fn timing(&mut self, timing: Timing) {
        match timing {
            Timing::Turn { started_ms, duration_ms } => {
                if let Some(duration_ms) = duration_ms {
                    self.turn_started_ms = None;
                    self.timing_row("timing", "Turn", started_ms, duration_ms);
                } else {
                    self.turn_started_ms = Some(started_ms);
                }
            }
            Timing::Tool { ref id, started_ms, duration_ms } => {
                let index = self.tool_index(id);
                if let Some(i) = index {
                    self.rows[i].started_ms = Some(started_ms);
                    self.rows[i].duration_ms = duration_ms;
                }
                // An older page can replace the fallback ToolEnd row, so replay its timing too.
                if index.is_none() || self.missed.contains_key(id) {
                    self.miss(id.clone(), AgentEvent::Timing(timing));
                }
            }
            Timing::Job { name, started_ms, duration_ms } => {
                self.timing_row("jobTiming", &name, started_ms, duration_ms)
            }
        }
    }

    fn trim(&mut self) {
        let mut drop = 0;
        while self.rows.len() - drop > MAX_ROWS || self.bytes + self.deferred_calls.bytes > TRANSCRIPT_BYTES {
            self.bytes -= self.rows[drop].weight();
            if let Some(token) = self.rows[drop].tool.as_ref().and_then(|t| t.deferred.as_deref()) {
                self.deferred_calls.remove(token);
            }
            drop += 1;
        }
        self.attempt_start = self.attempt_start.map(|start| start.saturating_sub(drop));
        for row in self.rows.drain(..drop) {
            if let Some(run) = row.tool {
                self.calls.remove(&run.id);
            }
        }
    }

    fn text(&mut self, role: &str, chunk: &str) {
        if self.open
            && let Some(last) = self.rows.last_mut()
            && last.role == role
        {
            if last.text.len() <= MAX_ROW_BYTES {
                self.bytes -= last.text.len();
                last.text.push_str(chunk);
                truncate(&mut last.text);
                self.bytes += last.text.len();
                self.trim();
            }
            return;
        }
        if role == "thinking" && chunk.trim().is_empty() {
            return;
        }
        self.row(role, chunk);
        self.open = true;
    }

    fn skipped_oversized(&mut self) {
        self.row("notice", "skipped an oversized line from the agent");
    }

    fn unreadable(&mut self) {
        self.row("notice", "skipped an unreadable line from the agent");
    }

    fn finish(&mut self, error: Option<String>, state: &watch::Sender<Snapshot>) {
        self.clear_request_trace();
        self.branch.disconnect();
        self.ended = Some(error.unwrap_or_else(|| "session ended".into()));
        if !self.ready {
            self.rows.clone_from(&state.borrow().rows);
            self.bytes = self.rows.iter().map(Row::weight).sum();
            self.agent_status = None;
            self.permissions = None;
        }
        self.earlier = None;
        self.missed.clear();
        self.page_request = None;
        self.schedule_request = None;
        self.child_request = None;
        self.spend_request = None;
        self.spend_dirty = true;
        self.spend_unsupported = false;
        self.spend_retries = 0;
        self.attached.clear();
        self.link = Link::Live;
        self.ready = false;
        self.control = false;
        self.running = false;
        self.compacting = false;
        self.open = false;
        self.offered.clear();
        self.requests.clear();
        self.answering.clear();
        self.queue.clear();
        self.jobs.clear();
        self.job_tail.clear();
        self.todo.clear();
        self.terminal.ended_all("The session ended");
        self.uncertain();
    }

    fn action(&mut self, action: Action) -> Vec<ClientLine> {
        let line = match action {
            #[cfg(test)]
            Action::Prompt(text) => self.message(UserInput { text, literal: true, ..Default::default() }, false),
            Action::Send { input, steer, reply } => {
                let line = self.message(input, steer);
                let _ = reply.send(line.as_ref().map(|_| ()).ok_or_else(|| self.status()));
                line
            }
            Action::Approve(id, allow) => self.approve(id, allow),
            Action::ApproveWithSecret(id, secret) => self.approve_with_secret(id, secret),
            Action::Suspend | Action::Resume => None,
            Action::Interrupt => self.interrupt(),
            Action::ClearQueue => return self.clear_queue(),
            Action::TakeNewestQueued(reply) => {
                let command = if self.wire < 45 {
                    Err("Update and restart the host agent to take back a queued message".into())
                } else if !self.ready
                    || !self.control
                    || self.take_pending
                    || self.discard_pops > 0
                    || self.queue.is_empty()
                {
                    Err("No queued message can be taken back now".into())
                } else {
                    self.last_take += 1;
                    Ok(Command::TakeNewestQueued(self.last_take))
                };
                let line = Self::branch_command(command, reply);
                self.take_pending |= line.is_some();
                line
            }
            Action::AcknowledgeDrafts(through) => {
                self.restored_drafts.retain(|draft| draft.id > through);
                let keep = self.draft_receipts.split_off(&through.saturating_add(1));
                let receipts = std::mem::replace(&mut self.draft_receipts, keep);
                if let Some(id) = receipts.into_values().max() {
                    self.accepted_draft = Some(id);
                    if self.ready && self.control {
                        return vec![ClientLine::Command(WireCommand::Command(Command::AcceptQueuedDraft(id)))];
                    }
                }
                None
            }
            Action::SessionCommand { command, reply } => {
                let result = if !self.ready || !self.control {
                    Err("Not in control of a connected session".into())
                } else if matches!(command, Command::SetCwd(_)) && (self.running || self.compacting) {
                    Err("Finish or interrupt the running turn before changing directory".into())
                } else if matches!(command, Command::Handoff) && (self.running || self.compacting) {
                    Err("Finish or interrupt the running turn before handing off".into())
                } else if matches!(command, Command::Handoff) && self.wire < mu_base::wire::HANDOFF_WIRE {
                    Err("Update and restart the host agent to use /handoff --local".into())
                } else if matches!(command, Command::ReloadConfig) && self.wire < 35 {
                    Err("Update and restart the host agent to reload its configuration".into())
                } else {
                    Ok(command)
                };
                Self::branch_command(result, reply)
            }
            Action::Rename(title) => self.control_command(Command::Rename(title)),
            Action::Respond(id, replies) => self.respond(id, replies),
            Action::Retry => self.retry(),
            Action::RestartRequest(reply) => {
                let result = if !self.control || !self.request_active() {
                    Err("No active model request to abort and retry".into())
                } else {
                    Ok(Command::RestartRequest)
                };
                Self::branch_command(result, reply)
            }
            Action::DebugRequest(reply) => {
                let result = if !self.ready {
                    Err("Not connected to a session".into())
                } else if self.wire < REQUEST_WIRE {
                    Err("Update and restart the host agent to see request diagnostics".into())
                } else {
                    let report = self.request_watch.toggle_follow(Instant::now());
                    self.row("notice", report);
                    Ok(())
                };
                let _ = reply.send(result);
                None
            }
            Action::ReadRequestLine(reply) => {
                let _ = reply.send(self.request_line(Instant::now()));
                None
            }
            Action::StopJob(name) => self.stop_job(name),
            Action::Schedule { request, reply } => self.request_schedule(request, reply),
            Action::ChildTranscript { name, started_ms, reply } => self.request_child(name, started_ms, reply),
            Action::AttachedHost(request) => {
                self.attached.request(request, self.ready, self.control, self.wire, &mut self.page_id)
            }
            Action::SetModel(id) => self.control_command(Command::SetModel(id)),
            Action::SetThinking(level) => self.control_command(Command::SetThinking(level)),
            Action::SetPermissions(mode) => self.control_command(Command::SetPermissionMode(mode)),
            Action::ShowPermissions => {
                let mode = self.permissions.map_or("not reported yet", PermissionMode::as_str);
                self.note = Some(format!("permissions: {mode} (ask | edits | yolo)"));
                None
            }
            Action::EnterMode { name, prompt } => self.mode_command(Command::Mode { name, prompt }),
            Action::ExitMode => self.mode_command(Command::ExitMode),
            Action::ForkSession(reply) => {
                let result = self.branch_ready().map(|()| Command::Fork);
                Self::branch_command(result, reply)
            }
            Action::ListRewind(reply) => match self.rewind_ready() {
                Ok(()) => self.branch.list(reply).map(|c| ClientLine::Command(WireCommand::Command(c))),
                Err(error) => {
                    let _ = reply.send(Err(error));
                    None
                }
            },
            Action::Rewind { id, reply } => {
                let result = self.rewind_ready().and_then(|()| self.branch.rewind(id));
                Self::branch_command(result, reply)
            }
            Action::Prepend { upto, events, earlier } => {
                if self.has_earlier(&upto) && !snapshot_token(&upto) {
                    let mut page = Self::default();
                    for e in events {
                        page.event(e);
                    }
                    self.prepend(page, earlier);
                }
                None
            }
            Action::LoadSnapshotPage { upto, reply } => self.request_snapshot(upto, reply),
            Action::ToolResult { id, token, output } => {
                self.tool_result(&id, &token, &output);
                None
            }
            Action::Terminal { op, reply } => return self.terminal_op(op, reply),
        };
        line.into_iter().collect()
    }

    fn terminal_op(&mut self, op: terminal::Op, reply: BranchReply<()>) -> Vec<ClientLine> {
        let result = self.terminal.apply(op, self.terminal_live());
        let (lines, result) = match result {
            Ok(lines) => (lines, Ok(())),
            Err(e) => (Vec::new(), Err(e)),
        };
        let _ = reply.send(result);
        lines
    }

    fn branch_ready(&self) -> Result<(), String> {
        if !self.ready || !self.control {
            Err("Not in control of a connected session".into())
        } else if self.running || self.compacting || !self.inflight.is_empty() {
            Err("Finish or interrupt the running turn first".into())
        } else {
            Ok(())
        }
    }

    fn rewind_ready(&self) -> Result<(), String> {
        if self.wire < mu_base::events::REWIND_WIRE {
            return Err("Update and restart the host agent to rewind from this device".into());
        }
        self.branch_ready()
    }

    fn branch_command(command: Result<Command, String>, reply: BranchReply<()>) -> Option<ClientLine> {
        match command {
            Ok(command) => reply.send(Ok(())).ok().map(|()| ClientLine::Command(WireCommand::Command(command))),
            Err(error) => {
                let _ = reply.send(Err(error));
                None
            }
        }
    }

    fn stop_job(&mut self, name: String) -> Option<ClientLine> {
        if !self.jobs.iter().any(|j| j.name == name && j.state.is_active()) {
            self.note = Some("that job is not running".into());
            return None;
        }
        self.control_command(Command::KillJobs(Some(name)))
    }

    fn retry(&mut self) -> Option<ClientLine> {
        if !self.failed || self.running {
            self.note = Some("nothing to retry: the last turn did not fail or stop".into());
            return None;
        }
        self.control_command(Command::Retry)
    }

    fn request_child(
        &mut self,
        name: String,
        started_ms: i64,
        reply: oneshot::Sender<Result<Value, String>>,
    ) -> Option<ClientLine> {
        let error = if !self.ready {
            "Not connected to a session"
        } else if self.wire < CHILD_TRANSCRIPT_WIRE {
            "Update and restart the host agent to read child transcripts"
        } else if self.child_request.as_ref().is_some_and(|(_, p)| !p.is_closed()) {
            "A child transcript is already being read"
        } else {
            let mut matching = self.jobs.iter().filter(|j| {
                j.kind == mu_base::events::JobKind::Subagent
                    && ChildArgs::started_ms(j.started) == Some(started_ms)
                    && plain(&j.name, 60) == name
            });
            if let Some(job) = matching.next()
                && matching.next().is_none()
            {
                self.page_id += 1;
                let id = self.page_id;
                self.child_request = Some((id, reply));
                let args = json!(ChildArgs { name: job.name.clone(), started_ms });
                return Some(ClientLine::Host { id, call: CHILD_TRANSCRIPT.into(), args });
            }
            "This subagent is no longer listed"
        };
        let _ = reply.send(Err(error.into()));
        None
    }

    fn request_schedule(&mut self, request: ScheduleRequest, reply: ScheduleReply) -> Option<ClientLine> {
        if reply.is_closed() {
            return None;
        }
        let error = if !self.ready {
            "Not connected to a session"
        } else if self.wire < schedule::WIRE {
            "Update and restart the host agent to manage scheduled prompts"
        } else if request.mutates() && !self.control {
            schedule::OBSERVER_ERROR
        } else if self.schedule_request.as_ref().is_some_and(|(_, p)| !p.is_closed()) {
            "Another schedule request is still in progress"
        } else {
            self.page_id += 1;
            let id = self.page_id;
            self.schedule_request = Some((id, reply));
            return Some(ClientLine::Host { id, call: schedule::CALL.into(), args: json!(request) });
        };
        let _ = reply.send(Err(error.into()));
        None
    }

    fn has_earlier(&self, upto: &str) -> bool {
        self.ready && self.earlier.as_deref() == Some(upto)
    }

    fn has_running_subagent(&self) -> bool {
        self.ready
            && !self.spend_unsupported
            && self.jobs.iter().any(|j| {
                j.kind == mu_base::events::JobKind::Subagent
                    && j.state == mu_base::events::SubagentState::Running
                    && j.session.is_some()
            })
    }

    fn spend_args(&self) -> Option<TreeArgs> {
        let root = self.agent_status.as_ref().and_then(|s| s.session_path.as_deref()).map(PathBuf::from);
        let children: Vec<_> = self
            .jobs
            .iter()
            .filter(|j| j.kind == mu_base::events::JobKind::Subagent)
            .filter_map(|j| {
                Some(SubagentRef {
                    path: j.session.clone()?,
                    running: j.state == mu_base::events::SubagentState::Running,
                })
            })
            .collect();
        if root.is_none() && children.is_empty() {
            return None;
        }
        Some(TreeArgs { root, children })
    }

    fn request_spend(&mut self) -> Option<ClientLine> {
        if !self.ready || self.spend_unsupported || self.spend_request.is_some() || !self.spend_dirty {
            return None;
        }
        let args = self.spend_args()?;
        self.spend_dirty = false;
        self.page_id += 1;
        let id = self.page_id;
        self.spend_request = Some(id);
        Some(ClientLine::Host { id, call: TREE_COST.into(), args: json!(args) })
    }

    fn spend_reply(&mut self, id: u64, result: Result<Value, String>) -> bool {
        if self.spend_request != Some(id) {
            return false;
        }
        self.spend_request = None;
        match result {
            Ok(value) => {
                self.spend_retries = 0;
                let Ok(spend) = serde_json::from_value::<Spend>(value) else { return false };
                let costs: BTreeMap<_, _> = spend.costs.into_iter().collect();
                let changed = self.subagent_cost != spend.total || self.child_costs != costs;
                self.subagent_cost = spend.total;
                self.child_costs = costs;
                changed
            }
            Err(err) => {
                if err.contains("unknown") {
                    self.spend_unsupported = true;
                } else if err.contains("busy") && self.spend_retries < 2 {
                    self.spend_retries += 1;
                    self.spend_dirty = true;
                }
                false
            }
        }
    }

    fn request_snapshot(&mut self, upto: String, reply: oneshot::Sender<Result<(), String>>) -> Option<ClientLine> {
        let error = if !self.received_snapshot || !snapshot_token(&upto) || !self.has_earlier(&upto) {
            "The transcript changed while loading earlier history"
        } else if self.page_request.as_ref().is_some_and(|p| !p.reply.is_closed()) {
            "An earlier page is already being read"
        } else {
            self.page_id += 1;
            let id = self.page_id;
            let args = json!({ "upto": upto });
            self.page_request = Some(PageRequest { id, upto, reply });
            return Some(ClientLine::Host { id, call: SNAPSHOT_PAGE.into(), args });
        };
        let _ = reply.send(Err(error.into()));
        None
    }

    fn snapshot_reply(&mut self, id: u64, result: Result<Value, String>, state: &watch::Sender<Snapshot>) -> bool {
        let Some(pending) = self.page_request.take_if(|p| p.id == id) else { return false };
        if pending.reply.is_closed() {
            return false;
        }
        let result = if self.has_earlier(&pending.upto) {
            result.and_then(|data| {
                let page: SnapshotPage = serde_json::from_value(data).map_err(|e| e.to_string())?;
                let mut older = Self::default();
                older.snapshot_blocks(page.blocks);
                self.prepend(older, page.earlier);
                self.publish(state);
                Ok(())
            })
        } else {
            Err("The transcript changed while loading earlier history".into())
        };
        let published = result.is_ok();
        let _ = pending.reply.send(result);
        published
    }

    fn snapshot_blocks(&mut self, blocks: Vec<Vec<AgentEvent>>) {
        let live_cwd = self.cwd.clone();
        for block in blocks {
            self.open = false;
            for e in block {
                self.event(e);
            }
        }
        // A historical cwd can label the page's replies but must not change the live directory.
        self.open &= self.cwd == live_cwd;
        self.cwd = live_cwd;
    }

    /// Keeps a live event of a call that has no row, for the older snapshot page that may hold it.
    fn miss(&mut self, id: String, event: AgentEvent) {
        if !self.earlier.as_deref().is_some_and(snapshot_token)
            || (!self.missed.contains_key(&id) && self.missed.len() >= MAX_OPEN_CALLS)
        {
            return;
        }
        let events = self.missed.entry(id).or_default();
        match (events.last_mut(), event) {
            (Some(AgentEvent::ToolOutput { chunk: held, .. }), AgentEvent::ToolOutput { chunk, .. }) => {
                held.push_str(&chunk);
                let cut = held.ceil_char_boundary(held.len().saturating_sub(MAX_ROW_BYTES));
                held.drain(..cut);
            }
            (Some(AgentEvent::ToolCallDelta { json: held, .. }), AgentEvent::ToolCallDelta { json, .. }) => {
                if held.len() < crate::tools::INPUT_MAX {
                    held.push_str(&json);
                }
            }
            (_, event) => events.push(event),
        }
    }

    /// Puts older rows in front, or says why they cannot fit. A call the page still shows as running is brought up
    /// to date with what happened to it since the snapshot, and stays one row.
    fn prepend(&mut self, mut page: Self, earlier: Option<String>) {
        let running: Vec<String> = page
            .rows
            .iter()
            .filter_map(|r| r.tool.as_ref())
            .filter(|t| t.status == ToolStatus::Running)
            .map(|t| t.id.clone())
            .collect();
        let mut replaced = BTreeSet::new();
        for id in running {
            if let Some(events) = self.missed.remove(&id) {
                for e in events {
                    page.event(e);
                }
                replaced.insert(id);
            } else if self.rows.iter().any(|r| r.tool.as_ref().is_some_and(|t| t.id == id)) {
                // The row here saw the call start again: the page's one is stale.
                page.calls.remove(&id);
                page.rows.retain(|r| r.tool.as_ref().is_none_or(|t| t.id != id || t.status != ToolStatus::Running));
                page.bytes = page.rows.iter().map(Row::weight).sum();
            }
        }
        let stale = |r: &Row| r.tool.as_ref().is_some_and(|t| replaced.contains(&t.id));
        let (count, bytes, held) = self.rows.iter().filter(|r| stale(r)).fold((0, 0, 0), |(n, b, h), r| {
            let token = r.tool.as_ref().and_then(|t| t.deferred.as_deref());
            (n + 1, b + r.weight(), h + token.map_or(0, |t| self.deferred_calls.weigh(t)))
        });
        let total = self.bytes + self.deferred_calls.bytes - bytes - held + page.bytes + page.deferred_calls.bytes;
        if self.rows.len() - count + page.rows.len() >= MAX_ROWS || total > TRANSCRIPT_BYTES {
            self.earlier = None;
            self.missed.clear();
            self.bytes += OLDER_NOT_SHOWN.len();
            self.rows.insert(0, Row::text("notice", OLDER_NOT_SHOWN));
            self.attempt_start = self.attempt_start.map(|start| start + 1);
            return;
        }
        let mut i = 0;
        let mut removed_before_attempt = 0;
        self.rows.retain(|r| {
            let keep = !stale(r);
            if !keep && self.attempt_start.is_some_and(|start| i < start) {
                removed_before_attempt += 1;
            }
            i += 1;
            if !keep && let Some(token) = r.tool.as_ref().and_then(|t| t.deferred.as_deref()) {
                self.deferred_calls.remove(token);
            }
            keep
        });
        self.bytes = self.bytes - bytes + page.bytes;
        self.attempt_start = self.attempt_start.map(|start| start - removed_before_attempt + page.rows.len());
        self.rows.splice(0..0, page.rows);
        self.trim_images();
        for (id, call) in page.calls {
            if self.calls.len() < MAX_OPEN_CALLS {
                self.calls.entry(id).or_insert(call);
            }
        }
        self.deferred_calls.append(page.deferred_calls);
        self.earlier = earlier;
        if self.earlier.is_none() {
            self.missed.clear();
        }
    }

    fn control_command(&mut self, command: Command) -> Option<ClientLine> {
        if !self.ready || !self.control {
            self.note = Some("not sent: not in control of a ready session".into());
            return None;
        }
        Some(ClientLine::Command(WireCommand::Command(command)))
    }

    /// The agent refuses a mode switch while a turn runs; say so here instead of dropping it unseen.
    fn mode_command(&mut self, command: Command) -> Option<ClientLine> {
        if self.running {
            self.note = Some("not sent: finish or interrupt the running turn before changing mode".into());
            return None;
        }
        self.control_command(command)
    }

    fn interrupt(&mut self) -> Option<ClientLine> {
        if !self.running {
            self.note = Some("nothing is running".into());
            return None;
        }
        let withdraws = self.wire >= mu_base::events::WITHDRAW_WIRE;
        self.control_command(if withdraws { Command::Withdraw } else { Command::Cancel })
    }

    fn clear_queue(&mut self) -> Vec<ClientLine> {
        if self.queue.is_empty() {
            self.note = Some("the queue is empty".into());
            return Vec::new();
        }
        if self.take_pending || self.discard_pops != 0 {
            return Vec::new();
        }
        let n = self.queue.len();
        let lines: Vec<_> = (0..n).filter_map(|_| self.control_command(Command::PopQueue)).collect();
        self.discard_pops = lines.len();
        lines
    }

    fn respond(&mut self, id: u64, replies: Vec<ReplyChoice>) -> Option<ClientLine> {
        let Some(offered) = self.requests.get(&id).filter(|_| !self.answering.contains(&id)) else {
            self.note = Some(format!("request {id} is not pending"));
            return None;
        };
        let line = if replies.is_empty() { Ok(offered.dismiss(id)) } else { offered.answer(id, &replies) };
        match line {
            Ok(line) => {
                self.answering.insert(id);
                Some(line)
            }
            Err(why) => {
                self.note = Some(format!("not sent: {why}"));
                None
            }
        }
    }

    fn message(&mut self, input: UserInput, steer: bool) -> Option<ClientLine> {
        let text = &input.text;
        let refuse = if text.trim().is_empty() && input.images.is_empty() {
            Some("empty prompt")
        } else if let Err(why) = validate_prompt_text(text, &input.pasted).and_then(|()| validate_paste_frame(&input)) {
            Some(why)
        } else if self.link == Link::Paused {
            Some("the app is in the background")
        } else if matches!(self.link, Link::Reconnecting { .. }) && !self.ready {
            Some("reconnecting")
        } else if !self.ready {
            Some("still catching up")
        } else if !self.control {
            Some("another client controls the session")
        } else {
            None
        };
        if let Some(why) = refuse {
            self.note = Some(format!("not sent: {why}"));
            return None;
        }
        if let Some(command) = typed_bash(&input) {
            self.note = None;
            return Some(ClientLine::Command(WireCommand::Command(command)));
        }
        self.last_id += 1;
        let id = self.last_id;
        let shown = if text.trim().is_empty() { format!("[{} image(s)]", input.images.len()) } else { text.clone() };
        let kind = match (self.running, steer) {
            (false, _) => Kind::Prompt,
            (true, true) => Kind::Steer,
            (true, false) => Kind::FollowUp,
        };
        let pending = Pending { shown, kind, input };
        let line = pending.line(id);
        self.inflight.insert(id, pending);
        self.note = None;
        Some(line)
    }

    fn approve_with_secret(&mut self, id: u64, secret: SecretText) -> Option<ClientLine> {
        let asks = self.offered.get(&id).is_some_and(|o| o.secret.is_some());
        let text = secret.0.as_str();
        let problem = if !asks || self.answering.contains(&id) {
            Some(format!("approval {id} does not take a secret"))
        } else if text.is_empty() {
            Some("the secret is empty".into())
        } else if text.len() > MAX_SECRET_BYTES || text.chars().any(char::is_control) {
            Some("the secret is too long or has control characters".into())
        } else if !self.control || !self.ready {
            Some("not in control of a ready session".into())
        } else {
            None
        };
        if let Some(why) = problem {
            self.note = Some(format!("not sent: {why}"));
            return None;
        }
        self.answering.insert(id);
        let decision = ApprovalDecision::Allow {
            scope: ApprovalScope::Once,
            note: None,
            patterns: None,
            model: None,
            secret: Some(mu_common::secret::Secret::new(text.to_owned())),
        };
        Some(ClientLine::Command(WireCommand::Approval { id, decision }))
    }

    fn approve(&mut self, id: u64, allow: bool) -> Option<ClientLine> {
        if !self.offered.contains_key(&id) || self.answering.contains(&id) {
            self.note = Some(format!("approval {id} is not pending"));
            return None;
        }
        if allow && self.offered[&id].secret.is_some() {
            self.note = Some("not sent: this approval needs its secret".into());
            return None;
        }
        self.answering.insert(id);
        let decision = if allow {
            ApprovalDecision::Allow {
                scope: ApprovalScope::Once,
                note: None,
                patterns: None,
                model: None,
                secret: None,
            }
        } else {
            ApprovalDecision::Deny { note: None }
        };
        Some(ClientLine::Command(WireCommand::Approval { id, decision }))
    }

    fn agent_line(&mut self, line: AgentLine) -> Result<(Vec<ClientLine>, Flow)> {
        let mut out = Vec::new();
        let mut flow = Flow::Go;
        match line {
            AgentLine::Event(e) => flow = self.wire_event(e, &mut out),
            AgentLine::Receipt { id, accepted } => self.receipt(id, accepted),
            AgentLine::Pushed { name, data }
                if self.wire >= SNAPSHOT_WIRE && !self.ready && !self.received_snapshot && name == SNAPSHOT_PAGE =>
            {
                let page: SnapshotPage = serde_json::from_value(data).context("reading the transcript snapshot")?;
                self.history_preview = page.preview.map(|s| plain(&s, 320));
                self.snapshot_blocks(page.blocks);
                self.earlier = page.earlier;
                self.received_snapshot = true;
            }
            AgentLine::Pushed { name, data }
                if self.ready
                    && self.wire >= mu_base::events::REWIND_WIRE
                    && name == mu_base::events::REWIND_SNAPSHOT =>
            {
                let page = serde_json::from_value(data).context("reading the rewound transcript")?;
                self.replace_rewind(page);
            }
            AgentLine::Pushed { name, data }
                if self.wire >= mu_base::lifecycle::LIFECYCLE_WIRE && name == mu_base::lifecycle::SESSION_CHANGED =>
            {
                if let Ok(row) = serde_json::from_value(data) {
                    self.session_row = Some(crate::membership::convert(row));
                }
            }
            AgentLine::Error(e) => bail!("the agent reported an error: {e}"),
            AgentLine::Hello { .. }
            | AgentLine::Busy { .. }
            | AgentLine::HostReply { .. }
            | AgentLine::Pushed { .. }
            | AgentLine::TunnelLine { .. }
            | AgentLine::TunnelClose { .. } => {}
        }
        Ok((out, flow))
    }

    fn discard_attempt(&mut self) {
        let Some(start) = self.attempt_start else { return };
        let mut i = 0;
        self.rows.retain(|row| {
            let in_attempt = i >= start;
            i += 1;
            if !in_attempt {
                return true;
            }
            let partial_call =
                row.tool.as_ref().is_some_and(|t| matches!(self.calls.get(&t.id), Some(OpenCall::Preparing { .. })));
            let discard = partial_call || matches!(row.role.as_str(), "assistant" | "thinking");
            if discard {
                if let Some(t) = &row.tool {
                    self.calls.remove(&t.id);
                    self.missed.remove(&t.id);
                }
                self.bytes -= row.weight();
            }
            !discard
        });
        self.attempt_start = Some(self.rows.len());
        self.open = false;
    }

    fn replace_rewind(&mut self, page: SnapshotPage) {
        self.clear_request_trace();
        self.branch.invalidate();
        self.page_request = None;
        self.rows.clear();
        self.bytes = 0;
        self.open = false;
        self.calls.clear();
        self.deferred_calls.clear();
        self.missed.clear();
        self.note = None;
        self.earlier = page.earlier;
        self.history_preview = page.preview.map(|s| plain(&s, 320));
        self.received_snapshot = true;
        self.snapshot_blocks(page.blocks);
        self.open = false;
        self.running = false;
        self.turn_started_ms = None;
        self.compacting = false;
        self.failed = false;
    }

    fn receipt(&mut self, id: u64, accepted: bool) {
        let Some(pending) = self.inflight.remove(&id) else { return };
        if accepted {
            self.note = None;
        } else {
            self.row("notice", format!("The agent refused the message: {}", clip(&pending.shown, 200)));
            self.restore_draft(pending.input);
            self.note = Some("message refused".into());
        }
    }

    fn wire_event(&mut self, e: WireEvent, out: &mut Vec<ClientLine>) -> Flow {
        match e {
            WireEvent::Event(e @ AgentEvent::QueueTaken { id, .. }) => {
                let flow = self.event(e);
                if self.control && self.accepted_draft.is_some_and(|last| id <= last) {
                    out.push(ClientLine::Command(WireCommand::Command(Command::AcceptQueuedDraft(id))));
                }
                return flow;
            }
            WireEvent::Event(e) => return self.event(e),
            WireEvent::CaughtUp => out.extend(self.caught_up()),
            WireEvent::Pending { ids } => {
                self.terminal.pending(&ids, self.ready);
                self.offered.retain(|id, _| ids.contains(id));
                self.requests.retain(|id, _| ids.contains(id));
                self.answering.retain(|id| ids.contains(id));
            }
            WireEvent::Approve { id, request } => match offer(&request, self.wire >= SECRET_WIRE) {
                Ok(offer) => {
                    self.answering.remove(&id);
                    self.offered.insert(id, offer);
                }
                Err(why) => self.row(
                    "notice",
                    format!(
                        "Approval for {} not offered here ({why}): answer it from another client",
                        clip(&request.tool, 60)
                    ),
                ),
            },
            WireEvent::Answered { id, summary, host, answer, .. } => {
                self.offered.remove(&id);
                self.requests.remove(&id);
                self.answering.remove(&id);
                let by = if host.is_empty() { "a client" } else { host.as_str() };
                self.row(
                    "notice",
                    format!("{} answered: {} ({})", clip(by, 60), clip(&answer, 200), clip(&summary, 200)),
                );
            }
            WireEvent::Ask { id, questions } => match requests::offer_ask(id, questions) {
                Ok(o) => self.offer_request(id, o),
                Err(why) => self.row(
                    "notice",
                    format!("The agent asks a question not offered here ({why}): answer it from another client"),
                ),
            },
            WireEvent::Review { id, request } => match requests::offer_review(id, request) {
                Ok(o) => self.offer_request(id, o),
                Err(why) => self.row(
                    "notice",
                    format!("The agent asks for a review not offered here ({why}): answer it from another client"),
                ),
            },
            WireEvent::PtyOpen { id, tool } if self.control && self.wire >= terminal::PTY_WIRE => {
                let (title, seed) = self
                    .tool_index(&tool)
                    .and_then(|i| self.rows[i].tool.as_ref())
                    .map(|t| (clip(&t.title, 200), t.output.clone()))
                    .unwrap_or_default();
                out.extend(self.terminal.open(id, tool, title, &seed));
            }
            // Both fall back when the handle is dropped; only the controller may say so.
            WireEvent::PtyOpen { id, .. } | WireEvent::WebSetup { id } => {
                if self.control {
                    out.push(ClientLine::Command(WireCommand::Dropped { id }));
                }
            }
            WireEvent::Detached { reason } => {
                self.row("notice", format!("detached: {}", clip(&reason, 200)));
                self.control = false;
                self.note = Some("session taken by another client".into());
                return Flow::Done;
            }
            WireEvent::Demoted { host, .. } => {
                self.branch.invalidate();
                self.control = false;
                self.row("notice", format!("{} took control: this device now observes", clip(&host, 60)));
            }
        }
        Flow::Go
    }

    fn offer_request(&mut self, id: u64, o: Offered) {
        self.answering.remove(&id);
        self.requests.insert(id, o);
    }

    fn report_permissions(&mut self, mode: PermissionMode) {
        // Status and PermissionMode can confirm the same change on either side of a /permissions query.
        if self.permissions.replace(mode) != Some(mode)
            && self.note.as_deref().is_some_and(|n| n.starts_with("permissions: "))
        {
            self.note = None;
        }
    }

    fn event(&mut self, e: AgentEvent) -> Flow {
        self.event_at(e, Instant::now())
    }

    fn event_at(&mut self, e: AgentEvent, now: Instant) -> Flow {
        self.request_watch.on_event(&e, now);
        if let Some(compacting) = e.compaction_activity() {
            self.compacting = compacting;
        }
        match e {
            AgentEvent::Queue(q) => {
                let line = |i: &UserInput| match i.images.len() {
                    0 => plain(&i.text, 200),
                    n => format!("{} [+{n} image(s)]", plain(&i.text, 200)),
                };
                self.queue = q
                    .steer
                    .iter()
                    .map(|i| format!("Steer: {}", line(i)))
                    .chain(q.follow_up.iter().map(|i| format!("After turn: {}", line(i))))
                    .take(MAX_QUEUE)
                    .collect();
                if self.queue.is_empty() {
                    self.discard_pops = 0;
                }
            }
            AgentEvent::QueueTaken { id, input } => {
                self.take_pending = false;
                if id > self.received_take {
                    self.received_take = id;
                    if let Some(input) = input {
                        self.restore_draft(input);
                        self.draft_receipts.insert(self.last_draft, id);
                        self.note = None;
                    } else {
                        self.accepted_draft = Some(id);
                        self.note = Some("No queued message was returned; it may already be running".into());
                    }
                }
            }
            AgentEvent::QueuePopped(input) => {
                if self.discard_pops > 0 {
                    self.discard_pops -= 1;
                } else {
                    self.take_pending = false;
                    self.restore_draft(input);
                }
            }
            AgentEvent::QueuedDropped(inputs) => {
                for input in inputs {
                    self.restore_draft(input);
                }
            }
            AgentEvent::Cwd(path) => {
                let cwd = path.to_string_lossy();
                if self.cwd.as_str() != cwd.as_ref() {
                    self.open = false;
                    self.cwd = cwd.into_owned();
                }
            }
            AgentEvent::Jobs(jobs) => {
                fn subagents(list: &[SubagentStatus]) -> Vec<(&Option<PathBuf>, &mu_base::events::SubagentState)> {
                    list.iter()
                        .filter(|j| j.kind == mu_base::events::JobKind::Subagent)
                        .map(|j| (&j.session, &j.state))
                        .collect()
                }
                if subagents(&self.jobs) != subagents(&jobs) {
                    self.spend_dirty = true;
                }
                // Keep the last output on completion, but not when the agent reuses a job name.
                let visible = Self::visible_jobs(&jobs);
                self.job_tail.retain(|name, _| {
                    visible.iter().any(|j| {
                        &j.name == name
                            && self.jobs.iter().find(|old| &old.name == name).is_none_or(|old| old.started == j.started)
                    })
                });
                self.jobs = jobs;
            }
            AgentEvent::JobOutput { id, tail } => {
                let from = tail.ceil_char_boundary(tail.len().saturating_sub(JOB_TAIL_BYTES));
                let lines = tail[from..].lines().filter(|l| !l.trim().is_empty()).map(|l| plain(l, 200)).collect();
                if self.job_tail.len() < MAX_JOBS || self.job_tail.contains_key(&id) {
                    self.job_tail.insert(id, lines);
                }
            }
            AgentEvent::Todo(v) => self.todo = serde_json::from_value(v).unwrap_or_default(),
            AgentEvent::Earlier { upto } => self.earlier = Some(upto),
            AgentEvent::RewindPoints(points) => self.branch.points(points),
            AgentEvent::Status(s) => {
                if self.agent_status.as_ref().and_then(|old| old.session_path.as_deref()) != s.session_path.as_deref() {
                    if self.agent_status.is_some() {
                        self.branch.invalidate();
                        self.failed = false;
                    }
                    self.subagent_cost = 0.0;
                    self.child_costs.clear();
                    self.spend_request = None;
                    self.spend_dirty = true;
                }
                self.report_permissions(s.permissions);
                self.agent_status = Some(s);
            }
            AgentEvent::PermissionMode(m) => self.report_permissions(m),
            AgentEvent::Woken { jobs, notify } => {
                let why = match (jobs, notify) {
                    (true, true) => " · a finished job and a message",
                    (true, false) => " · a finished job",
                    (false, true) => " · a message",
                    (false, false) => "",
                };
                self.row("woken", format!("Turn started without a prompt{why}"));
            }
            AgentEvent::UserPrompt { text, command, images } => {
                self.failed = false;
                let shown = command.unwrap_or_else(|| match skill_call(&text) {
                    Some(call) if call.args.is_empty() => format!("/skill:{}", call.name),
                    Some(call) => format!("/skill:{} {}", call.name, call.args),
                    None => text,
                });
                self.user_row(shown, images)
            }
            AgentEvent::Thinking(t) => self.text("thinking", &crate::tools::strip(&t)),
            AgentEvent::Text(t) => {
                self.failed = false;
                self.text("assistant", &t)
            }
            AgentEvent::BlockEnd => self.open = false,
            AgentEvent::ToolCallStart { id, name, builtin } => {
                if self.calls.len() < MAX_OPEN_CALLS && id.len() + name.len() <= 1024 {
                    let call = Call::new(name, builtin, serde_json::Value::Null);
                    self.tool_row(ToolRun::preparing(id.clone(), &call));
                    let pending = OpenCall::Preparing { call, json: Default::default(), room: crate::tools::INPUT_MAX };
                    self.calls.insert(id, pending);
                }
            }
            AgentEvent::ToolCallDelta { id, json: chunk } => {
                if !self.calls.contains_key(&id) {
                    self.miss(id.clone(), AgentEvent::ToolCallDelta { id, json: chunk });
                } else if let Some(OpenCall::Preparing { call, json, room }) = self.calls.get_mut(&id)
                    && *room > 0
                {
                    json.push(&chunk[..chunk.floor_char_boundary((*room).min(chunk.len()))]);
                    *room = room.saturating_sub(chunk.len());
                    if let Some(args) = json.value() {
                        call.args = args;
                        let run = ToolRun::preparing(id.clone(), call);
                        self.tool_update(&id, |current| *current = run);
                    }
                }
            }
            AgentEvent::ToolStart { id, name, args, builtin } => {
                self.failed = false;
                let call = Call::new(name, builtin, args);
                let run = ToolRun::start(id.clone(), &call);
                let streamed = self.calls.remove(&id).is_some();
                self.missed.remove(&id);
                if self.calls.len() < MAX_OPEN_CALLS && id.len() + call.name.len() <= 1024 {
                    self.calls.insert(id.clone(), OpenCall::Running(call.retained(&run)));
                }
                if !streamed || !self.tool_update(&id, |current| *current = run.clone()) {
                    self.tool_row(run);
                }
                if self.ready {
                    self.watch_terminals();
                }
            }
            AgentEvent::PtyWaiting { id, waiting } => self.terminal.waiting(&id, waiting),
            AgentEvent::ToolOutput { id, chunk } => {
                self.terminal.output(&id, &chunk);
                if !self.tool_update(&id, |run| run.append(&chunk)) {
                    self.miss(id.clone(), AgentEvent::ToolOutput { id, chunk });
                }
            }
            AgentEvent::ToolSkipped { id } => {
                self.terminal.ended(&id, "The command was skipped");
                // The agent still sends ToolStart and ToolEnd for the skipped call.
                if !self.tool_update(&id, ToolRun::skipped) {
                    self.miss(id.clone(), AgentEvent::ToolSkipped { id });
                }
            }
            AgentEvent::ToolEnd { id, name, output } => {
                self.terminal.ended(&id, "The command finished");
                let call = match self.calls.remove(&id) {
                    Some(OpenCall::Running(call) | OpenCall::Preparing { call, .. }) => call,
                    None => Call::unseen(&name),
                };
                if let Some(token) = mu_base::wire::deferred_tool(&output) {
                    self.deferred_calls.insert(token.to_owned(), call.clone());
                }
                if !self.tool_update(&id, |run| run.finish(&call, &output)) {
                    let mut run = ToolRun::start(id.clone(), &call);
                    for e in self.missed.get(&id).into_iter().flatten() {
                        if let AgentEvent::ToolOutput { chunk, .. } = e {
                            run.append(chunk);
                        }
                    }
                    run.finish(&call, &output);
                    self.tool_row(run);
                    self.miss(id.clone(), AgentEvent::ToolEnd { id, name, output });
                }
            }
            AgentEvent::Request(RequestUpdate::Sent { .. }) => {
                self.attempt_start = Some(self.rows.len());
                self.open = false;
            }
            AgentEvent::Request(RequestUpdate::Restarted) => self.discard_attempt(),
            AgentEvent::Request(RequestUpdate::Ended) => self.attempt_start = None,
            AgentEvent::Request(_) => {}
            AgentEvent::Notice(n) if !n.is_empty() => self.row("notice", clip(&n, 1000)),
            AgentEvent::UsageLine { text } => self.row("usage", clip(&text, 1000)),
            AgentEvent::Error(e) => {
                self.failed = true;
                self.row("error", clip(&e, 2000))
            }
            AgentEvent::Retry { attempt, max_attempts, reason, .. } => {
                self.row("notice", format!("retrying ({attempt}/{max_attempts}): {}", clip(&reason, 200)));
            }
            AgentEvent::Timing(timing) => self.timing(timing),
            AgentEvent::TurnStart => {
                self.branch.invalidate();
                self.running = true;
                self.failed = false;
                // The synthesized running state follows the snapshot, which can include an open prose block.
                if self.ready || !self.received_snapshot {
                    self.open = false;
                }
            }
            AgentEvent::TurnEnd { aborted } => {
                self.attempt_start = None;
                if self.ready {
                    self.terminal.ended_all("The turn ended");
                }
                self.running = false;
                self.turn_started_ms = None;
                self.open = false;
                if aborted {
                    self.failed = true;
                    self.row("notice", "turn aborted");
                }
            }
            AgentEvent::Role { control, controller } => {
                if !control {
                    self.branch.invalidate();
                }
                self.control = control;
                if let Some(c) = controller.filter(|_| !control && !self.legacy_busy) {
                    self.row("notice", format!("{} controls this session: this device observes", clip(&c.host, 60)));
                }
            }
            AgentEvent::Exit => {
                self.row("notice", "the agent exited");
                return Flow::Done;
            }
            AgentEvent::Notice(_) => {}
            AgentEvent::Replay(_)
            | AgentEvent::HistoryCheckpoint
            | AgentEvent::ReplayRetained
            | AgentEvent::TurnMark { .. }
            // In-process only: the server pushes the row instead.
            | AgentEvent::Lifecycle => {}
            AgentEvent::ThinkingLevel(_) => {}
            AgentEvent::PtyOpen { .. } => {}
            AgentEvent::Failover { .. } | AgentEvent::FailoverEnd { .. } => {}
            AgentEvent::Thought { .. } => {}
            AgentEvent::Compacting | AgentEvent::Compacted { .. } => {}
            AgentEvent::JobsDelivered(_) => {}
            AgentEvent::Ask { .. }
            | AgentEvent::Approve { .. }
            | AgentEvent::WebSetup { .. }
            | AgentEvent::Review { .. }
            | AgentEvent::Answered { .. } => {}
            AgentEvent::PlanParked { .. } | AgentEvent::PlanList(_) => {}
            AgentEvent::TurnFailed => {}
            // A `rewind_snapshot` follows either.
            AgentEvent::Rewound | AgentEvent::Withdrawn => {}
            AgentEvent::To { .. } => {}
            // Only a headless subagent run sends these, to its parent.
            AgentEvent::ClaimCacheHead { .. } | AgentEvent::CacheHeadSettled { .. } => {}
        }
        Flow::Go
    }
}

/// Never offer an approval from a clipped or redacted preview.
fn offer(r: &ApprovalRequest, secrets: bool) -> Result<Offer, &'static str> {
    let secret = match r.secret.as_deref() {
        None => None,
        Some(_) if !secrets => return Err("it asks for a secret this agent's wire cannot take"),
        Some(s) => Some(secret_prompt(s)?),
    };
    if [&r.tool, &r.call_id, &r.title, &r.body].iter().any(|s| s.trim().is_empty()) {
        return Err("its details are incomplete");
    }
    let from = r.from.as_deref().unwrap_or("");
    if r.title.len() + r.reason.len() + r.body.len() + from.len() > MAX_APPROVAL_BYTES {
        return Err("it is too large to review here");
    }
    let hides = |c: char| hides(c) && !matches!(c, '\n' | '\t');
    if [&r.tool, &r.title, &r.reason, &r.body, &from.to_owned()].iter().any(|s| s.chars().any(hides)) {
        return Err("its text has hidden characters");
    }
    let mut text = String::new();
    if !from.is_empty() {
        text.push_str(&format!("From subagent {from}\n"));
    }
    if r.title == format!("{}: {}", r.tool, r.body) {
        text.push_str(&r.tool);
    } else {
        text.push_str(&r.title);
    }
    if !r.reason.trim().is_empty() {
        text.push('\n');
        text.push_str(&r.reason);
    }
    text.push_str("\n\n");
    text.push_str(&r.body);
    Ok(Offer { text, secret })
}

/// The label, variable and place a secret is for, shown beside its field: all of it must be readable as typed.
fn secret_prompt(s: &mu_base::permissions::SecretRequest) -> Result<SecretPrompt, &'static str> {
    let env_ok = !s.env.is_empty()
        && s.env.len() <= 64
        && !s.env.starts_with(|c: char| c.is_ascii_digit())
        && s.env.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !env_ok || s.label.trim().is_empty() {
        return Err("its secret request is incomplete");
    }
    if s.label.len() > 120 || s.cwd.len() > 400 || s.host.len() > 200 {
        return Err("its secret request is too large to review here");
    }
    if [&s.label, &s.cwd, &s.host].iter().any(|t| t.chars().any(hides)) {
        return Err("its secret request has hidden characters");
    }
    Ok(SecretPrompt { label: s.label.clone(), env: s.env.clone(), cwd: s.cwd.clone(), host: s.host.clone() })
}

/// Control and bidirectional or zero-width characters, which can make displayed text lie.
pub(crate) fn hides(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200B}'..='\u{200F}' | '\u{FEFF}')
}

fn truncate(text: &mut String) {
    if text.len() > MAX_ROW_BYTES {
        text.truncate(text.floor_char_boundary(MAX_ROW_BYTES));
        text.push_str("… [truncated]");
        text.shrink_to_fit();
    }
}

/// An image of a prompt as the transcript keeps it. The host names a stored image by the SHA-256 of its bytes, so one
/// that arrives inline can still be asked for once its bytes are dropped here.
fn transcript_image(image: Image) -> TranscriptImage {
    if let Some(hash) = mu_base::image::blob_hash(&image.data) {
        return TranscriptImage { blob: hash.to_owned(), data: Vec::new() };
    }
    if image.data.is_empty() {
        return TranscriptImage { blob: image.blob, data: Vec::new() };
    }
    let Some(data) = STANDARD.decode(&image.data).ok().filter(|d| d.len() <= IMAGE_MAX) else {
        return TranscriptImage::default();
    };
    let blob = mu_base::image::hash_of(&data);
    TranscriptImage { blob, data: if data.len() <= INLINE_IMAGE_MAX { data } else { Vec::new() } }
}

fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::permissions::SecretRequest;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::io::{DuplexStream, ReadHalf, WriteHalf};

    mod pty;

    const LIMIT: Duration = Duration::from_secs(5);

    async fn within<T>(f: impl Future<Output = T>) -> T {
        tokio::time::timeout(LIMIT, f).await.expect("timed out")
    }

    struct Fake {
        lines: tokio::io::Lines<BufReader<ReadHalf<DuplexStream>>>,
        writer: WriteHalf<DuplexStream>,
    }

    impl Fake {
        async fn recv(&mut self) -> ClientLine {
            let line = within(self.lines.next_line()).await.unwrap().expect("client closed");
            serde_json::from_str(&line).unwrap()
        }

        async fn raw(&mut self, bytes: &[u8]) {
            self.writer.write_all(bytes).await.unwrap();
            self.writer.flush().await.unwrap();
        }

        async fn send(&mut self, line: AgentLine) {
            let mut text = to_line(&line);
            text.push('\n');
            self.raw(text.as_bytes()).await;
        }

        async fn event(&mut self, e: AgentEvent) {
            self.send(AgentLine::Event(WireEvent::Event(e))).await;
        }

        async fn wire(&mut self, e: WireEvent) {
            self.send(AgentLine::Event(e)).await;
        }

        async fn snapshot(&mut self, blocks: Vec<Vec<AgentEvent>>, earlier: Option<&str>) {
            let page = SnapshotPage { blocks, earlier: earlier.map(str::to_owned), preview: None };
            let data = serde_json::to_value(page).unwrap();
            self.send(AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data }).await;
        }

        async fn hello(&mut self) {
            self.hello_as(SNAPSHOT_WIRE - 1, None).await;
        }

        /// A hello at `wire` from the agent process `token`; `None` and `""` say nothing about the process.
        async fn hello_as(&mut self, wire: u32, token: Option<&str>) {
            let host = token.map_or_else(|| serde_json::json!({}), |t| serde_json::json!({ "process_token": t }));
            self.send(AgentLine::Hello { wire, min_wire: Some(MIN_WIRE), version: "test".into(), host, codec: None })
                .await;
        }

        /// The catch-up of an idle session that this client controls.
        async fn control(&mut self) {
            self.event(AgentEvent::Role { control: true, controller: None }).await;
            self.wire(WireEvent::Pending { ids: vec![] }).await;
            self.wire(WireEvent::CaughtUp).await;
        }
    }

    impl Fake {
        fn new(far: DuplexStream) -> Self {
            let (r, writer) = tokio::io::split(far);
            Self { lines: BufReader::new(r).lines(), writer }
        }
    }

    #[tokio::test]
    async fn a_pushed_row_of_this_session_is_shown_and_others_are_ignored() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(mu_base::lifecycle::LIFECYCLE_WIRE, None).await;
        rig.agent
            .event(AgentEvent::Status(StatusSnapshot {
                session_path: Some("/s/t_abc.jsonl".into()),
                ..Default::default()
            }))
            .await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
        for id in ["other", "abc"] {
            let row = mu_base::lifecycle::SessionRow {
                id: id.into(),
                path: "/s/t_abc.jsonl".into(),
                title: format!("title {id}"),
                cwd: "/w".into(),
                modified: 1,
                group: mu_base::lifecycle::Group::Archived,
                observation: mu_base::lifecycle::Observation::Current {
                    row: mu_base::lifecycle::RowState::Archived {
                        holder: mu_base::lifecycle::Quiet::Dormant,
                        archive: mu_base::lifecycle::ArchiveToken(mu_base::lifecycle::Revision(2)),
                    },
                },
            };
            let data = serde_json::to_value(row).unwrap();
            rig.agent.send(AgentLine::Pushed { name: mu_base::lifecycle::SESSION_CHANGED.into(), data }).await;
        }
        let shown = rig.until(|s| s.session_row.is_some()).await;
        assert_eq!(shown.session_row.unwrap().title, "title abc");
        assert!(shown.control, "an archived session keeps its attachment");
    }

    #[test]
    fn lost_link_retries_immediately_then_backs_off() {
        let delays: Vec<_> = (1..=RETRY.attempts).map(|n| RETRY.delay(n).as_millis()).collect();
        assert_eq!(delays, [0, 1000, 2000, 4000, 8000, 16000]);
    }

    const NO_RETRY: Retry = Retry { attempts: 0, first: Duration::ZERO, max: Duration::ZERO, stable: Duration::MAX };
    const THREE_RETRIES: Retry =
        Retry { attempts: 3, first: Duration::ZERO, max: Duration::ZERO, stable: Duration::MAX };

    struct Rig {
        agent: Fake,
        actions: mpsc::Sender<Action>,
        state: watch::Receiver<Snapshot>,
        done: tokio::task::JoinHandle<Result<()>>,
        hello: ClientLine,
        /// The connections the client opens next, in order; closing it makes every further attempt fail.
        streams: Option<mpsc::UnboundedSender<DuplexStream>>,
    }

    impl Rig {
        async fn start(take: bool) -> Self {
            Self::start_with(take, MAX_FRAME, NO_RETRY).await
        }

        async fn start_with(take: bool, max_frame: usize, retry: Retry) -> Self {
            let (near, far) = tokio::io::duplex(1 << 16);
            let (actions, rx) = mpsc::channel(8);
            let (tx, state) = watch::channel(Snapshot::default());
            let (streams, queue) = mpsc::unbounded_channel();
            streams.send(near).unwrap();
            let queue = std::sync::Arc::new(tokio::sync::Mutex::new(queue));
            let connect = move |hello: Vec<u8>| {
                let queue = queue.clone();
                async move {
                    let mut stream = queue.lock().await.recv().await.ok_or_else(|| anyhow!("no route to the host"))?;
                    stream.write_all(&hello).await?;
                    Ok(stream)
                }
            };
            let done = tokio::spawn(run_with(connect, take, rx, tx, max_frame, HELLO_WAIT, retry));
            let mut agent = Fake::new(far);
            let hello = agent.recv().await;
            Self { agent, actions, state, done, hello, streams: Some(streams) }
        }

        /// A rig that reconnects up to three times at once.
        async fn retrying() -> Self {
            Self::start_with(false, MAX_FRAME, THREE_RETRIES).await
        }

        /// The agent's side of the connection drops.
        async fn drop_link(&mut self) {
            self.agent.writer.shutdown().await.unwrap();
        }

        /// The client's next connection; returns its hello.
        async fn reconnect(&mut self) -> ClientLine {
            let (near, far) = tokio::io::duplex(1 << 16);
            self.streams.as_ref().unwrap().send(near).unwrap();
            self.agent = Fake::new(far);
            self.agent.recv().await
        }

        async fn ready() -> Self {
            let mut rig = Self::start(false).await;
            rig.agent.hello().await;
            rig.agent.control().await;
            rig.until(|s| s.ready).await;
            rig
        }

        async fn until(&mut self, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
            within(self.state.wait_for(|s| f(s))).await.unwrap().clone()
        }

        async fn wire(&mut self, e: WireEvent) {
            self.agent.wire(e).await;
        }

        async fn send(&self, text: &str, images: Vec<Image>, steer: bool) -> Result<(), String> {
            self.send_input(UserInput { text: text.into(), images, literal: true, ..Default::default() }, steer).await
        }

        async fn send_input(&self, input: UserInput, steer: bool) -> Result<(), String> {
            let (reply, result) = oneshot::channel();
            self.act(Action::Send { input, steer, reply }).await;
            result.await.unwrap()
        }

        async fn act(&self, a: Action) {
            self.actions.send(a).await.unwrap();
        }

        async fn check_before_caught_up(&mut self) -> Snapshot {
            // Its response proves that the client reduced the preceding frames, with CaughtUp still withheld.
            self.wire(WireEvent::WebSetup { id: 2 }).await;
            assert!(matches!(self.agent.recv().await, ClientLine::Command(WireCommand::Dropped { id: 2 })));
            self.act(Action::Prompt("not yet".into())).await;
            self.until(|s| s.status.contains("not sent")).await
        }
    }

    fn request(body: &str) -> ApprovalRequest {
        ApprovalRequest {
            tool: "bash".into(),
            call_id: "c1".into(),
            title: "bash: ls".into(),
            reason: "needs approval".into(),
            body: body.into(),
            from: None,
            grant: None,
            models: vec![],
            secret: None,
        }
    }

    fn approval_decision(line: ClientLine) -> (u64, ApprovalDecision) {
        match line {
            ClientLine::Command(WireCommand::Approval { id, decision }) => (id, decision),
            _ => panic!("expected an approval"),
        }
    }

    fn roles(s: &Snapshot) -> Vec<(&str, &str)> {
        s.rows.iter().map(|r| (r.role.as_str(), r.text.as_str())).collect()
    }

    #[tokio::test]
    async fn hello_asks_for_control_without_force() {
        let rig = Rig::start(false).await;
        let ClientLine::Hello { wire, take, role, history, host_only, client, snapshot, .. } = &rig.hello else {
            panic!()
        };
        assert_eq!(*wire, WIRE);
        assert!(!*take && !*host_only && !client.is_empty());
        assert_eq!(*role, WireRole::Control);
        assert!(*snapshot);
        assert_eq!(*history, History::Recent(0));
        let rig = Rig::start(true).await;
        assert!(matches!(rig.hello, ClientLine::Hello { take: true, .. }));
    }

    #[tokio::test]
    async fn legacy_attach_shows_no_rows_or_paging_token_until_caught_up() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent.event(AgentEvent::Earlier { upto: "older".into() }).await;
        rig.agent.event(AgentEvent::user_prompt("recent question")).await;
        let s = rig.check_before_caught_up().await;
        assert!(!s.ready && s.rows.is_empty() && s.earlier.is_none());

        rig.agent.event(AgentEvent::Text("recent answer".into())).await;
        rig.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(roles(&s), [("user", "recent question"), ("assistant", "recent answer")]);
        assert_eq!(s.earlier.as_deref(), Some("older"));
    }

    #[tokio::test]
    async fn interrupted_legacy_attach_never_shows_an_incomplete_transcript() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        rig.agent.event(AgentEvent::user_prompt("incomplete")).await;
        rig.drop_link().await;
        assert!(within(rig.done).await.unwrap().is_err());
        assert!(rig.state.borrow().rows.is_empty());
    }

    #[tokio::test]
    async fn reconnect_replaces_the_screen_at_caught_up_and_continues_the_open_prose_block() {
        let mut rig = Rig::retrying().await;
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("same agent")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent.snapshot(vec![vec![AgentEvent::user_prompt("last screen")]], None).await;
        rig.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(roles(&s), [("user", "last screen")]);
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::Timing(Timing::Turn { started_ms: 1000, duration_ms: None })).await;
        let s = rig.until(|s| s.turn_started_ms == Some(1000)).await;
        assert!(s.running);

        rig.drop_link().await;
        let hello = rig.reconnect().await;
        assert!(matches!(
            hello,
            ClientLine::Hello { snapshot: true, history: History::Recent(0), reconnect: true, .. }
        ));
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("same agent")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent
            .snapshot(
                vec![
                    vec![AgentEvent::Text("earlier block".into()), AgentEvent::BlockEnd],
                    vec![AgentEvent::Text("in progress".into())],
                ],
                Some("snapshot:older"),
            )
            .await;
        rig.agent.event(AgentEvent::Timing(Timing::Turn { started_ms: 4000, duration_ms: None })).await;
        let s = rig.check_before_caught_up().await;
        assert!(s.reconnecting && !s.ready && s.earlier.is_none());
        assert_eq!(s.turn_started_ms, Some(1000), "keep the last known start for offline estimates");
        assert_eq!(roles(&s), [("user", "last screen")]);

        rig.agent.event(AgentEvent::TurnStart).await;
        rig.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert!(s.running && !s.reconnecting);
        assert_eq!(s.turn_started_ms, Some(4000), "the synthesized start must not lose the host timing");
        assert_eq!(s.earlier.as_deref(), Some("snapshot:older"));
        assert_eq!(roles(&s), [("assistant", "earlier block"), ("assistant", "in progress")]);

        rig.agent.event(AgentEvent::Text(" still".into())).await;
        let s = rig.until(|s| s.rows.last().is_some_and(|r| r.text == "in progress still")).await;
        assert_eq!(s.rows.len(), 2);

        rig.agent.event(AgentEvent::Timing(Timing::Turn { started_ms: 4000, duration_ms: Some(550) })).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        let s = rig.until(|s| !s.running).await;
        assert_eq!(s.turn_started_ms, None);
        assert_eq!(roles(&s)[2], ("timing", "Turn"));
        assert_eq!((s.rows[2].started_ms, s.rows[2].duration_ms), (Some(4000), Some(550)));
    }

    #[tokio::test]
    async fn snapshot_preview_is_not_a_row_and_disappears_when_the_message_arrives() {
        let mut rig = Rig::retrying().await;
        rig.agent.hello_as(SNAPSHOT_WIRE, None).await;
        let data =
            json!({"blocks": [[AgentEvent::Notice("working".into())]], "earlier": "e2", "preview": "You: prior"});
        rig.agent.send(AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data }).await;
        rig.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(roles(&s), [("notice", "working")]);
        assert_eq!(s.history_preview.as_deref(), Some("You: prior"));
        rig.act(Action::Prepend {
            upto: "e2".into(),
            events: vec![AgentEvent::user_prompt("prior")],
            earlier: Some("e1".into()),
        })
        .await;
        let s = rig.until(|s| s.earlier.as_deref() == Some("e1")).await;
        assert_eq!(roles(&s), [("user", "prior"), ("notice", "working")]);
        assert!(s.history_preview.is_none());
    }

    #[tokio::test]
    async fn snapshot_history_pages_on_the_attachment_without_control_or_replacing_live_rows() {
        let mut rig = Rig::retrying().await;
        rig.agent.hello_as(SNAPSHOT_WIRE, None).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.agent.snapshot(vec![vec![AgentEvent::user_prompt("latest")]], Some("snapshot:e2")).await;
        rig.wire(WireEvent::CaughtUp).await;
        rig.until(|s| s.ready && !s.control).await;

        let (reply, result) = oneshot::channel();
        rig.act(Action::LoadSnapshotPage { upto: "snapshot:e2".into(), reply }).await;
        let ClientLine::Host { id, call, args } = rig.agent.recv().await else { panic!("expected a page request") };
        assert_eq!(call, SNAPSHOT_PAGE);
        assert_eq!(args, json!({ "upto": "snapshot:e2" }));
        rig.agent.event(AgentEvent::Text("live answer".into())).await;
        let page = SnapshotPage {
            blocks: vec![vec![AgentEvent::user_prompt("prior")]],
            earlier: Some("snapshot:e1".into()),
            preview: None,
        };
        let data = serde_json::to_value(page).unwrap();
        rig.agent.send(AgentLine::HostReply { id, result: Ok(data) }).await;
        within(result).await.unwrap().unwrap();
        let s = rig.state.borrow().clone();
        assert_eq!(roles(&s), [("user", "prior"), ("user", "latest"), ("assistant", "live answer")]);
        assert_eq!(s.earlier.as_deref(), Some("snapshot:e1"));

        let (reply, result) = oneshot::channel();
        rig.act(Action::LoadSnapshotPage { upto: "snapshot:e2".into(), reply }).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("changed"));

        let (reply, result) = oneshot::channel();
        rig.act(Action::LoadSnapshotPage { upto: "snapshot:e1".into(), reply }).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Host { args, .. } if args["upto"] == "snapshot:e1"));
        rig.drop_link().await;
        assert!(within(result).await.is_err(), "the request cannot survive the connection that owns its cursor");
    }

    fn command_start(id: &str, command: &str) -> AgentEvent {
        AgentEvent::ToolStart { id: id.into(), name: "bash".into(), args: json!({"command": command}), builtin: true }
    }

    fn command_output(id: &str, chunk: &str) -> AgentEvent {
        AgentEvent::ToolOutput { id: id.into(), chunk: chunk.into() }
    }

    fn command_end(id: &str, text: &str) -> AgentEvent {
        AgentEvent::ToolEnd { id: id.into(), name: "bash".into(), output: mu_base::tool::ToolOutput::ok(text) }
    }

    fn command_timing(id: &str, started_ms: i64, duration_ms: Option<u64>) -> AgentEvent {
        AgentEvent::Timing(Timing::Tool { id: id.into(), started_ms, duration_ms })
    }

    /// Attached with the newest page only; the call `a` is on the older one.
    async fn attached_before_a_call() -> Rig {
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(SNAPSHOT_WIRE, None).await;
        rig.agent.snapshot(vec![vec![AgentEvent::user_prompt("latest")]], Some("snapshot:e1")).await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
        rig
    }

    async fn page_back(rig: &mut Rig, block: Vec<AgentEvent>) {
        let (reply, result) = oneshot::channel();
        rig.act(Action::LoadSnapshotPage { upto: "snapshot:e1".into(), reply }).await;
        let ClientLine::Host { id, .. } = rig.agent.recv().await else { panic!("expected a page request") };
        let page = SnapshotPage { blocks: vec![block], earlier: None, preview: None };
        rig.agent.send(AgentLine::HostReply { id, result: Ok(serde_json::to_value(page).unwrap()) }).await;
        within(result).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn relative_source_references_keep_their_cwd_after_cd_and_paging() {
        let mut rig = Rig::start(false).await;
        let reference = || AgentEvent::Text("src/main.rs:6".into());
        rig.agent.hello_as(SNAPSHOT_WIRE, None).await;
        rig.agent.event(AgentEvent::Cwd("/first".into())).await;
        rig.agent.snapshot(vec![vec![AgentEvent::Cwd("/stored".into()), reference()]], Some("snapshot:e1")).await;
        rig.agent.control().await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(s.cwd, "/first", "the snapshot must not change the live directory");

        rig.agent.event(reference()).await;
        rig.agent.event(AgentEvent::BlockEnd).await;
        rig.agent.event(AgentEvent::Cwd("/second".into())).await;
        rig.agent.event(reference()).await;
        rig.until(|s| s.rows.len() == 3).await;
        page_back(&mut rig, vec![AgentEvent::Cwd("/earlier".into()), reference()]).await;
        let s = rig.state.borrow().clone();
        let paths: Vec<_> = s
            .rows
            .iter()
            .map(|r| {
                assert_eq!(r.text, "src/main.rs:6");
                let cwd = r.source_cwd.as_deref().unwrap_or(&s.cwd);
                crate::highlight::preview_path("src/main.rs".into(), cwd.into()).unwrap()
            })
            .collect();
        assert_eq!(paths, ["/earlier/src/main.rs", "/stored/src/main.rs", "/first/src/main.rs", "/second/src/main.rs"]);
        assert_eq!(s.cwd, "/second", "paging back does not change the live directory");
    }

    fn only_tool(s: &Snapshot) -> &ToolRun {
        let tools: Vec<_> = s.rows.iter().filter_map(|r| r.tool.as_ref()).collect();
        assert_eq!(tools.len(), 1, "{:?}", roles(s));
        tools[0]
    }

    #[tokio::test]
    async fn a_call_on_an_older_page_keeps_what_arrived_before_paging_back() {
        let mut rig = attached_before_a_call().await;
        rig.agent.event(command_output("a", "two\n")).await;
        rig.agent.event(command_output("a", "three\n")).await;
        rig.agent.event(AgentEvent::Text("after output".into())).await;
        rig.until(|s| s.rows.last().is_some_and(|r| r.text == "after output")).await;
        page_back(&mut rig, vec![command_start("a", "make all"), command_output("a", "one\n")]).await;
        let s = rig.state.borrow().clone();
        let run = only_tool(&s);
        assert_eq!((run.status, run.output.as_str()), (ToolStatus::Running, "one\ntwo\nthree\n"));
        assert_eq!(s.rows[0].role, "tool", "the call stays where it started");

        rig.agent.event(command_end("a", "")).await;
        let s = rig.until(|s| s.rows[0].tool.as_ref().is_some_and(|t| t.status == ToolStatus::Done)).await;
        assert_eq!(only_tool(&s).output, "one\ntwo\nthree\n");
    }

    #[tokio::test]
    async fn a_call_that_ended_before_paging_back_merges_into_its_older_row() {
        let mut rig = attached_before_a_call().await;
        rig.agent.event(command_output("a", "two\n")).await;
        rig.agent.event(command_end("a", "")).await;
        rig.agent.event(command_timing("a", 1000, Some(500))).await;
        let s = rig.until(|s| s.rows.last().is_some_and(|r| r.duration_ms == Some(500))).await;
        assert_eq!((only_tool(&s).status, only_tool(&s).output.as_str()), (ToolStatus::Done, "two\n"));

        page_back(
            &mut rig,
            vec![command_start("a", "make all"), command_timing("a", 1000, None), command_output("a", "one\n")],
        )
        .await;
        let s = rig.state.borrow().clone();
        let run = only_tool(&s);
        assert_eq!((run.status, run.title.as_str()), (ToolStatus::Done, "make all"));
        assert_eq!(run.output, "one\ntwo\n");
        assert_eq!(s.rows.len(), 2);
        assert_eq!((s.rows[0].started_ms, s.rows[0].duration_ms), (Some(1000), Some(500)));
    }

    /// A finished command as a host that holds the output back sends it, its token `token`.
    fn held_command(id: &str, command: &str, token: &str) -> Vec<AgentEvent> {
        let mut events = vec![command_start(id, command), command_output(id, "streamed"), command_end(id, "full")];
        mu_base::wire::compact_tools(&mut events, |_, _| token.into());
        events
    }

    #[tokio::test]
    async fn held_outputs_load_out_of_order_over_the_attachment_without_control() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(WIRE, None).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        // Call ids repeat across turns: the token is what tells the two rows apart.
        let mut block = held_command("a", "make all", "snapshot:t1");
        block.extend(held_command("a", "make check", "snapshot:t2"));
        rig.agent.snapshot(vec![block], None).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        let held: Vec<_> = s.rows.iter().filter_map(|r| r.tool.as_ref()).collect();
        assert_eq!(
            held.iter().map(|t| t.deferred.as_deref()).collect::<Vec<_>>(),
            [Some("snapshot:t1"), Some("snapshot:t2")]
        );
        assert!(held.iter().all(|t| t.detail && t.output.is_empty() && t.status == ToolStatus::Done));

        let mut asked = Vec::new();
        let mut replies = Vec::new();
        for token in ["snapshot:t1", "snapshot:t2"] {
            let (reply, result) = oneshot::channel();
            let call = crate::live_host::AttachedCall::ToolResult { token: token.into(), reply };
            rig.act(Action::AttachedHost(call)).await;
            let ClientLine::Host { id, call, args } = rig.agent.recv().await else { panic!("expected a request") };
            assert_eq!((call.as_str(), args), (SNAPSHOT_PAGE, json!({ "tool": token })));
            asked.push(id);
            replies.push(result);
        }
        for i in [1, 0] {
            let data = serde_json::to_value(mu_base::tool::ToolOutput::ok(format!("output {i}"))).unwrap();
            rig.agent.send(AgentLine::HostReply { id: asked[i], result: Ok(data) }).await;
        }
        for result in replies {
            within(result).await.unwrap().unwrap();
        }

        let loaded = |token: &str, text: &str| Action::ToolResult {
            id: "a".into(),
            token: token.into(),
            output: Box::new(mu_base::tool::ToolOutput::ok(text)),
        };
        rig.act(loaded("snapshot:stale", "stale")).await;
        rig.act(loaded("snapshot:t2", "second")).await;
        let s = rig.until(|s| s.rows[1].tool.as_ref().is_some_and(|t| t.deferred.is_none())).await;
        let tools: Vec<_> = s.rows.iter().filter_map(|r| r.tool.as_ref()).collect();
        assert_eq!((tools[0].output.as_str(), tools[0].deferred.as_deref()), ("", Some("snapshot:t1")));
        assert_eq!(tools[0].loaded_token, None);
        assert_eq!((tools[1].output.as_str(), tools[1].title.as_str()), ("second", "make check"));
        assert_eq!(tools[1].loaded_token.as_deref(), Some("snapshot:t2"));
        rig.act(loaded("snapshot:t1", "first")).await;
        let s = rig.until(|s| s.rows[0].tool.as_ref().is_some_and(|t| t.deferred.is_none())).await;
        let tools: Vec<_> = s.rows.iter().filter_map(|r| r.tool.as_ref()).collect();
        assert_eq!(tools[0].output, "first");
        assert_eq!(
            tools.iter().map(|t| t.loaded_token.as_deref()).collect::<Vec<_>>(),
            [Some("snapshot:t1"), Some("snapshot:t2")]
        );
    }

    #[test]
    fn the_arguments_kept_for_held_outputs_count_against_the_transcript() {
        let mut model = Model::new();
        let args = json!({"pattern": "x", "path": "p".repeat(5 << 10)});
        for i in 0..600 {
            let mut events = vec![
                AgentEvent::ToolStart { id: "a".into(), name: "grep".into(), args: args.clone(), builtin: true },
                AgentEvent::ToolEnd { id: "a".into(), name: "grep".into(), output: mu_base::tool::ToolOutput::ok("x") },
            ];
            mu_base::wire::compact_tools(&mut events, |_, _| format!("snapshot:t{i}"));
            for e in events {
                model.event(e);
            }
        }
        let held: Vec<_> = model.rows.iter().filter_map(|r| r.tool.as_ref()?.deferred.as_deref()).collect();
        assert!(held.len() < 600 && held.len() * (5 << 10) <= TRANSCRIPT_BYTES, "{} rows held", held.len());
        assert_eq!(held.last(), Some(&"snapshot:t599"));
        assert!(model.bytes + model.deferred_calls.bytes <= TRANSCRIPT_BYTES);
        assert_eq!(held.len(), model.deferred_calls.calls.len(), "a trimmed row's call is dropped with it");
    }

    #[tokio::test]
    async fn a_call_paged_in_while_running_takes_its_live_output_and_end() {
        let mut rig = attached_before_a_call().await;
        page_back(&mut rig, vec![command_start("a", "make all"), command_output("a", "one\n")]).await;
        rig.agent.event(command_output("a", "two\n")).await;
        rig.agent.event(command_end("a", "")).await;
        let s = rig.until(|s| s.rows[0].tool.as_ref().is_some_and(|t| t.status == ToolStatus::Done)).await;
        let run = only_tool(&s);
        assert_eq!((run.title.as_str(), run.output.as_str()), ("make all", "one\ntwo\n"));
        assert_eq!(s.rows.len(), 2);
    }

    #[tokio::test]
    async fn a_call_that_starts_after_attaching_replaces_its_preparing_row_on_the_older_page() {
        let mut rig = attached_before_a_call().await;
        rig.agent.event(command_start("a", "make all")).await;
        rig.agent.event(command_timing("a", 1000, None)).await;
        rig.until(|s| s.rows.last().is_some_and(|r| r.started_ms == Some(1000))).await;
        let preparing = AgentEvent::ToolCallStart { id: "a".into(), name: "bash".into(), builtin: true };
        page_back(&mut rig, vec![preparing]).await;
        let s = rig.state.borrow().clone();
        assert_eq!(only_tool(&s).title, "make all");
        assert_eq!((s.rows[1].started_ms, s.rows[1].duration_ms), (Some(1000), None));
        rig.agent.event(command_end("a", "made")).await;
        let s = rig.until(|s| s.rows.iter().any(|r| r.tool.as_ref().is_some_and(|t| t.output == "made"))).await;
        assert_eq!(only_tool(&s).status, ToolStatus::Done);
        assert_eq!(s.rows[1].duration_ms, None, "a result without timing does not get an estimated duration");
    }

    #[test]
    fn a_prompts_images_reach_its_row_inline_when_small_and_by_hash_otherwise() {
        let prompt = |images| AgentEvent::UserPrompt { text: "see".into(), images, command: None };
        let image =
            |data: &[u8]| Image { data: STANDARD.encode(data), mime_type: "image/png".into(), ..Image::default() };
        let hash = "a".repeat(64);
        let mut model = Model::new();
        model.event(prompt(vec![
            image(b"abc"),
            image(&vec![1; INLINE_IMAGE_MAX + 1]),
            Image { blob: hash.clone(), bytes: 9, mime_type: "image/png".into(), ..Image::default() },
            Image { data: format!("blob:sha256:{hash}"), mime_type: "image/png".into(), ..Image::default() },
        ]));
        let images = model.snapshot().rows[0].images.clone();
        assert_eq!(images[0].data, b"abc");
        assert_eq!(images[0].blob, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(images[1].data.is_empty() && images[1].blob.len() == 64);
        for by_hash in &images[2..] {
            assert_eq!(by_hash, &TranscriptImage { blob: hash.clone(), data: Vec::new() });
        }
    }

    #[test]
    fn inline_image_bytes_are_bounded_across_the_transcript_oldest_dropped_first() {
        let data = STANDARD.encode(vec![1; INLINE_IMAGE_MAX]);
        let mut model = Model::new();
        let count = INLINE_IMAGES_MAX / INLINE_IMAGE_MAX + 1;
        for n in 0..count {
            let images = vec![Image { data: data.clone(), mime_type: "image/png".into(), ..Image::default() }];
            model.event(AgentEvent::UserPrompt { text: n.to_string(), images, command: None });
        }
        let rows = model.snapshot().rows;
        assert_eq!(rows.len(), count, "image bytes do not push rows out");
        assert!(rows[0].images[0].data.is_empty() && !rows[0].images[0].blob.is_empty());
        assert!(rows[1..].iter().all(|r| r.images[0].data.len() == INLINE_IMAGE_MAX));
    }

    #[test]
    fn bounds_long_rows_and_keeps_recent_text_on_character_boundaries() {
        let mut model = Model::default();
        for _ in 0..10 {
            model.row("user", "🚀".repeat(MAX_ROW_BYTES / 4));
        }
        model.text("assistant", "hi");
        model.text("assistant", &"🚀".repeat(MAX_ROW_BYTES / 4));
        let view = model.snapshot();
        assert!(view.rows.iter().map(|r| r.text.len()).sum::<usize>() <= TRANSCRIPT_BYTES);
        assert!(view.rows.last().unwrap().text.ends_with("[truncated]"));
    }

    #[tokio::test]
    async fn an_older_busy_host_opens_as_an_observer_with_the_conversation_and_a_restart_hint() {
        let mut rig = Rig::start_with(false, MAX_FRAME, THREE_RETRIES).await;
        assert!(matches!(rig.hello, ClientLine::Hello { take: false, role: WireRole::Control, .. }));
        rig.agent.send(AgentLine::Busy { host: "laptop".into(), since: 7 }).await;
        let hello = rig.reconnect().await;
        assert!(matches!(hello, ClientLine::Hello { take: false, reconnect: false, role: WireRole::Observe, .. }));
        rig.agent.hello_as(WIRE, Some("p")).await;
        let controller =
            mu_base::live::ClientInfo { host: "laptop".into(), since: 7, client_id: None, observer: false };
        rig.agent.event(AgentEvent::Role { control: false, controller: Some(controller) }).await;
        rig.agent.event(AgentEvent::Text("live".into())).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert!(!s.control && s.rows.iter().any(|r| r.text == "live"), "{:?}", s.rows);
        assert!(s.status.contains("restart the agent to send"), "{}", s.status);
        assert!(!s.status.contains("observing") && !s.status.contains("take"), "{}", s.status);
        assert!(!s.rows.iter().any(|r| r.role == "notice"), "no second banner: {:?}", s.rows);
        rig.act(Action::Prompt("blocked".into())).await;
        let s = rig.until(|s| s.status.contains("restart the agent")).await;
        assert!(!s.status.contains("not sent"), "one explanation, shown once: {}", s.status);
        rig.drop_link().await;
        let hello = rig.reconnect().await;
        assert!(matches!(hello, ClientLine::Hello { role: WireRole::Control, take: false, .. }));
        ready_at(&mut rig, Some("updated")).await;
        rig.act(Action::Prompt("after restart".into())).await;
        sent_message(&mut rig).await;
    }

    #[tokio::test]
    async fn a_busy_answer_to_an_observer_is_an_error() {
        let mut rig = Rig::start_with(false, MAX_FRAME, THREE_RETRIES).await;
        rig.agent.send(AgentLine::Busy { host: "laptop".into(), since: 7 }).await;
        rig.reconnect().await;
        rig.agent.send(AgentLine::Busy { host: "laptop".into(), since: 7 }).await;
        let err = within(rig.done).await.unwrap().unwrap_err().to_string();
        assert!(err.contains("refused to share"), "{err}");
    }

    #[tokio::test]
    async fn refuses_a_peer_without_a_common_wire() {
        let mut rig = Rig::start(false).await;
        rig.agent
            .send(AgentLine::Hello {
                wire: 3,
                min_wire: Some(3),
                version: "old".into(),
                host: serde_json::json!({}),
                codec: None,
            })
            .await;
        assert!(within(rig.done).await.unwrap().unwrap_err().to_string().contains("behind"));
    }

    #[tokio::test]
    async fn negotiates_deflate_v1_codec_and_exchanges_compressed_events_and_commands() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (sr, sw) = tokio::io::split(server_io);
        let mut agent_in = WireReader::new(sr, 4 * 1024 * 1024);
        let mut agent_out = WireWriter::new(sw);

        let (actions_tx, mut actions_rx) = mpsc::channel(16);
        let (state_tx, mut state_rx) = watch::channel(Snapshot::default());
        let mut model = Model::new();
        let driver = tokio::spawn(async move {
            drive(client_io, &mut actions_rx, &state_tx, &mut model, 4 * 1024 * 1024, Duration::from_secs(5)).await
        });

        // `drive` expects the client hello to be sent before calling it; reply with a plain-JSON agent hello
        // negotiating `deflate-v1`, then switch both ends to compressed framing.
        agent_out
            .send_line(&AgentLine::Hello {
                wire: WIRE,
                min_wire: Some(MIN_WIRE),
                version: "test".into(),
                host: json!({"cwd": "/work"}),
                codec: Some(CODEC_V1.into()),
            })
            .await
            .unwrap();
        agent_out.enable_deflate_v1();
        agent_in.enable_deflate_v1(Direction::ClientToAgent);

        agent_out
            .send_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Role { control: true, controller: None })))
            .await
            .unwrap();
        agent_out.send_line(&AgentLine::Event(WireEvent::CaughtUp)).await.unwrap();
        agent_out
            .send_line(&AgentLine::Event(WireEvent::Event(AgentEvent::Text("compressed hello".into()))))
            .await
            .unwrap();
        agent_out.send_line(&AgentLine::Event(WireEvent::Event(AgentEvent::BlockEnd))).await.unwrap();

        within(async {
            while !state_rx.borrow().rows.iter().any(|r| r.text.contains("compressed hello")) {
                state_rx.changed().await.unwrap();
            }
        })
        .await;

        drop(actions_tx);
        let ReadFrame::Value(v) = within(agent_in.next_frame()).await.unwrap() else {
            panic!("expected compressed detach")
        };
        assert!(matches!(serde_json::from_value::<ClientLine>(v).unwrap(), ClientLine::Detach));
        assert!(matches!(within(driver).await.unwrap(), Ok(Ended::Done)));
    }

    #[tokio::test]
    async fn streams_text_in_place_and_echoes_prompts() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent.event(AgentEvent::user_prompt("earlier")).await;
        rig.agent.event(AgentEvent::Text("old ".into())).await;
        rig.agent.event(AgentEvent::Text("reply".into())).await;
        let s = rig.state.borrow().clone();
        assert!(!s.ready, "not ready before the catch-up ends");
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(roles(&s), [("user", "earlier"), ("assistant", "old reply")]);
        assert!(s.control && s.status == "idle");
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::Text("par".into())).await;
        rig.agent.event(AgentEvent::Text("tial".into())).await;
        let s = rig.until(|s| s.rows.last().is_some_and(|r| r.text == "partial")).await;
        assert_eq!(s.rows.len(), 3, "partial text joins the open row");
        assert_eq!(s.status, "working");
        rig.agent.event(AgentEvent::BlockEnd).await;
        rig.agent.event(AgentEvent::Text("new".into())).await;
        let s = rig.until(|s| s.rows.len() == 4).await;
        assert_eq!(s.rows[3].text, "new");
    }

    #[test]
    fn streamed_calls_keep_one_identity_and_only_show_user_facing_text() {
        let mut model = Model::new();
        model.event(AgentEvent::UserPrompt {
            text: "private command expansion".into(),
            images: vec![],
            command: Some("/check".into()),
        });
        model.event(AgentEvent::ToolCallStart { id: "a".into(), name: "bash".into(), builtin: true });
        model.event(AgentEvent::ToolCallDelta { id: "a".into(), json: r#"{"command":"cargo te"#.into() });
        assert_eq!(roles(&model.snapshot()), [("user", "/check"), ("tool", "Run cargo te")]);
        model.event(AgentEvent::ToolStart {
            id: "a".into(),
            name: "bash".into(),
            args: serde_json::json!({"command":"cargo test"}),
            builtin: true,
        });
        model.event(AgentEvent::ToolOutput { id: "a".into(), chunk: "building".into() });
        assert_eq!(model.snapshot().rows[1].tool.as_ref().unwrap().output, "building");
        model.event(AgentEvent::ToolEnd {
            id: "a".into(),
            name: "bash".into(),
            output: mu_base::tool::ToolOutput::ok("passed"),
        });
        let snapshot = model.snapshot();
        assert_eq!(roles(&snapshot), [("user", "/check"), ("tool", "Ran cargo test")]);
        let run = snapshot.rows[1].tool.as_ref().unwrap();
        assert_eq!((run.id.as_str(), run.output.as_str()), ("a", "passed"));
    }

    #[test]
    fn steering_past_a_streamed_call_matches_replay() {
        let mut live = Model::new();
        let mut replay = Model::new();
        live.event(AgentEvent::ToolCallStart { id: "a".into(), name: "write".into(), builtin: true });
        live.event(AgentEvent::ToolSkipped { id: "a".into() });
        for model in [&mut live, &mut replay] {
            model.event(AgentEvent::ToolStart {
                id: "a".into(),
                name: "write".into(),
                args: serde_json::json!({"path":"README.md"}),
                builtin: true,
            });
            model.event(AgentEvent::ToolEnd {
                id: "a".into(),
                name: "write".into(),
                output: mu_base::tool::ToolOutput::err("Skipped: the user sent a new message"),
            });
            model.event(AgentEvent::UserPrompt { text: "Full send".into(), images: vec![], command: None });
        }
        assert_eq!(roles(&live.snapshot()), roles(&replay.snapshot()));
    }

    #[test]
    fn a_usage_line_is_a_row_under_the_reply() {
        let mut model = Model::default();
        model.event(AgentEvent::Text("done".into()));
        model.event(AgentEvent::UsageLine { text: "4.0s · 3K tok this turn".into() });
        let rows = model.snapshot().rows;
        let shown: Vec<_> = rows.iter().map(|r| (r.role.as_str(), r.text.as_str())).collect();
        assert_eq!(shown, [("assistant", "done"), ("usage", "4.0s · 3K tok this turn")]);
    }

    #[test]
    fn a_long_running_tool_finishes_in_place_after_other_work() {
        let mut model = Model::default();
        model.event(AgentEvent::ToolStart {
            id: "long".into(),
            name: "bash".into(),
            args: serde_json::json!({"command":"cargo test"}),
            builtin: true,
        });
        for _ in 0..500 {
            model.event(AgentEvent::Notice("progress".into()));
        }
        model.event(AgentEvent::ToolEnd {
            id: "long".into(),
            name: "bash".into(),
            output: mu_base::tool::ToolOutput::ok("passed"),
        });
        let snapshot = model.snapshot();
        let tools: Vec<_> = snapshot.rows.iter().filter_map(|row| row.tool.as_ref()).collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].input, "cargo test");
        assert_eq!(tools[0].output, "passed");
    }

    #[test]
    fn thinking_chunks_are_one_row_until_something_else_arrives() {
        let mut model = Model::new();
        for chunk in ["first\n", "second"] {
            model.event(AgentEvent::Thinking(chunk.into()));
        }
        model.event(AgentEvent::Text("answer".into()));
        model.event(AgentEvent::Thinking("again".into()));
        model.event(AgentEvent::BlockEnd);
        model.event(AgentEvent::Thinking("later".into()));
        let s = model.snapshot();
        assert_eq!(
            roles(&s),
            [("thinking", "first\nsecond"), ("assistant", "answer"), ("thinking", "again"), ("thinking", "later")]
        );
        assert!(s.rows.iter().all(|r| r.tool.is_none()));
    }

    #[test]
    fn a_skill_prompt_shows_the_skill_and_its_arguments_not_its_text() {
        let mut model = Model::new();
        let skill = "<skill name=\"steward\" path=\"/x/SKILL.md\">\n# Body\n\nmore\n</skill>";
        model.event(AgentEvent::user_prompt(skill));
        model.event(AgentEvent::user_prompt(format!("{skill}\n\nnext keyboard")));
        model.event(AgentEvent::user_prompt("plain"));
        let s = model.snapshot();
        assert_eq!(
            roles(&s),
            [("user", "/skill:steward"), ("user", "/skill:steward next keyboard"), ("user", "plain")]
        );
    }

    #[tokio::test]
    async fn a_tool_call_is_one_row_that_gets_its_output_and_outcome() {
        use mu_base::tool::ToolOutput;
        let mut rig = Rig::ready().await;
        let start = |id: &str| AgentEvent::ToolStart {
            id: id.into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "cargo test\nls"}),
            builtin: true,
        };
        rig.agent.event(start("a")).await;
        rig.agent.event(AgentEvent::ToolOutput { id: "a".into(), chunk: "\u{1b}[32mcompiling\u{1b}[0m".into() }).await;
        let s =
            rig.until(|s| s.rows.last().is_some_and(|r| r.tool.as_ref().is_some_and(|t| !t.output.is_empty()))).await;
        let run = s.rows[0].tool.clone().unwrap();
        assert_eq!((run.status, run.output.as_str()), (crate::tools::ToolStatus::Running, "compiling"));
        assert_eq!(s.rows[0].text, "Run cargo test");
        assert_eq!((run.label.as_str(), run.activity.as_str(), run.facts.as_str()), ("Run", "command", "Running"));
        let mut output = ToolOutput::ok("");
        output.text = "{\"ok\":false,\"errors\":[\"x\"]}".into();
        output.is_error = true;
        rig.agent.event(AgentEvent::ToolEnd { id: "a".into(), name: "bash".into(), output }).await;
        rig.agent.event(start("b")).await;
        let s = rig.until(|s| s.rows.len() == 2).await;
        let run = s.rows[0].tool.clone().unwrap();
        assert_eq!(run.status, crate::tools::ToolStatus::Failed);
        assert_eq!(run.output, "ok: false\nerrors: [x]");
        assert_eq!(run.input, "cargo test\nls");
        assert_eq!(s.rows[1].tool.as_ref().unwrap().status, crate::tools::ToolStatus::Running);
    }

    #[tokio::test]
    async fn prompt_is_sent_once_and_receipted() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Prompt("hi".into())).await;
        let ClientLine::Message { id, command: Command::Prompt(input) } = rig.agent.recv().await else { panic!() };
        assert_eq!(input.text, "hi");
        let s = rig.until(|s| s.sending).await;
        assert_eq!(s.status, "idle");
        assert!(s.rows.is_empty(), "the echo comes from the agent");
        rig.agent.send(AgentLine::Receipt { id, accepted: true }).await;
        rig.agent.event(AgentEvent::user_prompt("hi")).await;
        let s = rig.until(|s| !s.rows.is_empty()).await;
        assert_eq!(s.status, "idle");
        assert!(!s.sending);
        assert_eq!(roles(&s), [("user", "hi")]);
        drop(rig.actions);
        assert!(matches!(rig.agent.recv().await, ClientLine::Detach));
        within(rig.done).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn typed_bang_runs_bash_but_literal_and_multiline_bang_send_prompts() {
        let mut rig = Rig::ready().await;
        for (text, include) in [("!printf hello", true), ("!!printf hello", false)] {
            rig.send_input(text.into(), true).await.unwrap();
            let ClientLine::Command(WireCommand::Command(Command::Bash { cmd, include: sent })) =
                rig.agent.recv().await
            else {
                panic!("typed bang did not send Bash");
            };
            assert_eq!(cmd, "printf hello");
            assert_eq!(sent, include);
        }
        for input in [
            UserInput { text: "!!printf hello".into(), literal: true, ..Default::default() },
            UserInput::from("!printf hello\nprintf again"),
        ] {
            let text = input.text.clone();
            rig.send_input(input, true).await.unwrap();
            let ClientLine::Message { command: Command::Prompt(sent), .. } = rig.agent.recv().await else {
                panic!("literal or multiline bang did not send a prompt");
            };
            assert_eq!(sent.text, text);
        }
    }

    fn pasted_input(text: String) -> UserInput {
        UserInput { pasted: std::iter::once(0..text.len()).collect(), text, ..Default::default() }
    }

    #[tokio::test]
    async fn a_large_bang_paste_sends_its_utf8_span_in_a_prompt() {
        let line = format!("{}é\n", "x".repeat(99));
        let block = format!("!!{}", line.repeat(2001));
        let text = format!("{block}End of log");
        for wire in [50, 51] {
            let mut rig = Rig::start(false).await;
            rig.agent.hello_as(wire, Some("paste-test")).await;
            rig.agent.control().await;
            rig.until(|s| s.ready).await;
            let mut input = pasted_input(block.clone());
            input.text = text.clone();
            rig.send_input(input, true).await.unwrap();
            let ClientLine::Message { command: Command::Prompt(sent), .. } = rig.agent.recv().await else {
                panic!("paste was not a prompt on wire {wire}");
            };
            assert_eq!(sent.text, text);
            assert_eq!(sent.pasted.as_slice(), std::slice::from_ref(&(0..block.len())));
        }
    }

    #[test]
    fn prompt_size_validation_keeps_inline_text_and_paste_ranges_bounded() {
        let block = "é".repeat(MAX_PROMPT_BYTES / 2 + 1);
        assert!(validate_prompt_text(&block, &[]).is_err());
        assert!(validate_prompt_text(&block, std::slice::from_ref(&(0..2))).is_ok());
        assert!(validate_prompt_text(&block, std::slice::from_ref(&(1..block.len()))).is_err());
        assert!(validate_prompt_text(&block, &[0..4, 2..block.len()]).is_err());
        assert!(validate_prompt_text(&block, std::slice::from_ref(&(0..block.len() + 1))).is_err());
        assert!(validate_prompt_text(&block, std::slice::from_ref(&(0..block.len()))).is_ok());
        let spans: Vec<_> = (0..=MAX_PASTE_RANGES).map(|i| i * 2..(i + 1) * 2).collect();
        assert!(validate_prompt_text(&block, &spans).is_err());
        let too_large = pasted_input("x".repeat(MAX_FRAME + 1));
        assert_eq!(validate_prompt_text(&too_large.text, &too_large.pasted), Err(PASTE_FRAME_ERROR));
    }

    #[test]
    fn pasted_frame_budget_accounts_for_json_escaping_and_images() {
        let mut model = Model::new();
        model.ready = true;
        model.control = true;
        let near_limit = pasted_input("x".repeat(MAX_FRAME - PASTE_FRAME_OVERHEAD - 128));
        let line = model.message(near_limit.clone(), false).unwrap();
        assert!(to_line(&line).len() < MAX_FRAME);
        let end = near_limit.text.len() as u32;
        let taken =
            AgentLine::Event(WireEvent::Event(AgentEvent::QueueTaken { id: u64::MAX, input: Some(near_limit) }));
        let frame = to_line(&taken);
        assert!(frame.len() <= MAX_FRAME);
        model.agent_line(decode_value(serde_json::from_slice(frame.as_bytes()).unwrap()).unwrap()).unwrap();
        assert_eq!(model.snapshot().restored_drafts[0].pasted, [crate::PasteRange { start: 0, end }]);

        let mut escaped = pasted_input("\u{1b}".repeat(300 << 10));
        assert!(model.message(escaped.clone(), false).is_some());
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(2 << 20, 0);
        escaped.images = requests::encode_images(vec![png]).unwrap();
        assert!(model.message(escaped, false).is_none());
        assert!(model.status().contains(PASTE_FRAME_ERROR));
    }

    #[tokio::test]
    async fn a_prompt_during_a_turn_is_a_follow_up() {
        let mut rig = Rig::ready().await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.status == "working").await;
        rig.act(Action::Prompt("next".into())).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Message { command: Command::FollowUp(_), .. }));
    }

    #[tokio::test]
    async fn refused_receipt_is_reported_and_not_resent() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Prompt("hi".into())).await;
        let ClientLine::Message { id, .. } = rig.agent.recv().await else { panic!() };
        rig.agent.send(AgentLine::Receipt { id, accepted: false }).await;
        let s = rig.until(|s| s.status.contains("refused")).await;
        assert!(s.rows.iter().any(|r| r.text.contains("refused the message: hi")));
        assert_eq!(s.restored_drafts[0].text, "hi");
    }

    #[tokio::test]
    async fn a_lost_connection_marks_unreceipted_prompts_uncertain_without_resending() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Prompt("one".into())).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Message { .. }));
        rig.agent.writer.shutdown().await.unwrap();
        let err = within(rig.done).await.unwrap().unwrap_err().to_string();
        assert!(err.contains("connection lost"), "{err}");
        let s = rig.state.borrow().clone();
        assert!(
            s.rows
                .iter()
                .any(|r| r.role == "notice" && r.text.contains("Delivery not confirmed") && r.text.contains("one"))
        );
        assert!(s.status.starts_with("disconnected") && !s.ready && !s.control);
        assert!(within(rig.agent.lines.next_line()).await.unwrap().is_none(), "nothing was sent again");
    }

    #[tokio::test]
    async fn approval_is_offered_answered_once_and_cleared_on_answered() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 9, request: request("ls -la") }).await;
        let s = rig.until(|s| s.approval.is_some()).await;
        let a = s.approval.unwrap();
        assert_eq!(a.id, 9);
        assert!(a.text.contains("bash: ls") && a.text.contains("ls -la"));

        rig.act(Action::Approve(9, true)).await;
        let (id, decision) = approval_decision(rig.agent.recv().await);
        assert_eq!(id, 9);
        let ApprovalDecision::Allow { scope, note, patterns, model, secret } = decision else { panic!() };
        assert!(
            scope == ApprovalScope::Once && note.is_none() && patterns.is_none() && model.is_none() && secret.is_none()
        );
        rig.until(|s| s.approval.is_none()).await;

        rig.act(Action::Approve(9, false)).await;
        rig.until(|s| s.status.contains("not pending")).await;
        rig.agent
            .wire(WireEvent::Answered {
                id: 9,
                approval: true,
                summary: "bash: ls".into(),
                host: "mu-ios".into(),
                answer: "allow once".into(),
            })
            .await;
        let s = rig.until(|s| s.rows.iter().any(|r| r.text.contains("answered"))).await;
        assert!(s.approval.is_none());
    }

    #[tokio::test]
    async fn deny_sends_a_plain_denial() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 2, request: request("rm x") }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.act(Action::Approve(2, false)).await;
        let (_, decision) = approval_decision(rig.agent.recv().await);
        assert!(matches!(decision, ApprovalDecision::Deny { note: None }));
    }

    #[tokio::test]
    async fn answered_elsewhere_clears_a_pending_approval() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 4, request: request("ls") }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.wire(WireEvent::Answered {
            id: 4,
            approval: true,
            summary: String::new(),
            host: "laptop".into(),
            answer: "deny".into(),
        })
        .await;
        let s = rig.until(|s| s.approval.is_none()).await;
        assert!(s.rows.iter().any(|r| r.text.contains("laptop answered")));
    }

    #[tokio::test]
    async fn unsafe_approvals_are_not_offered_and_cannot_be_answered() {
        // A secret needs wire 36: an agent on 35 cannot take one.
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(35, None).await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
        let mut secret = request("gh auth login");
        secret.secret = Some(Box::new(SecretRequest {
            label: "token".into(),
            env: "GH_TOKEN".into(),
            cwd: String::new(),
            host: String::new(),
        }));
        let mut bidi = request("echo \u{202E}hi");
        bidi.title = "bash: echo".into();
        let cases = [
            (1, secret),
            (2, request("  ")),
            (3, request(&"x".repeat(MAX_APPROVAL_BYTES + 1))),
            (4, bidi),
            (5, request("a\u{1b}[2Jb")),
        ];
        for (id, r) in cases {
            rig.wire(WireEvent::Approve { id, request: r }).await;
        }
        let s = rig.until(|s| s.rows.len() == 5).await;
        assert!(s.approval.is_none());
        assert!(s.rows.iter().all(|r| r.text.contains("not offered")));
        rig.act(Action::Approve(1, true)).await;
        rig.until(|s| s.status.contains("not pending")).await;
        rig.act(Action::Prompt("probe".into())).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Message { .. }), "no approval line was sent first");
    }

    #[tokio::test]
    async fn pending_list_drops_approvals_answered_elsewhere_during_catch_up() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 6, request: request("ls") }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.wire(WireEvent::Pending { ids: vec![] }).await;
        rig.until(|s| s.approval.is_none()).await;
    }

    #[tokio::test]
    async fn demotion_turns_into_observing_and_blocks_prompts_but_not_approvals() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Demoted { host: "laptop".into(), since: 1 }).await;
        let s = rig.until(|s| !s.control).await;
        assert_eq!(s.status, "observing");
        rig.act(Action::Prompt("hi".into())).await;
        rig.until(|s| s.status.contains("not sent")).await;
        rig.wire(WireEvent::Approve { id: 3, request: request("ls") }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.act(Action::Approve(3, false)).await;
        assert_eq!(approval_decision(rig.agent.recv().await).0, 3, "no prompt line came before it");
    }

    #[tokio::test]
    async fn observer_join_stays_observing() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        let controller = mu_base::live::ClientInfo { host: "desk".into(), since: 1, client_id: None, observer: false };
        rig.agent.event(AgentEvent::Role { control: false, controller: Some(controller) }).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert!(!s.control && s.status == "observing");
    }

    #[tokio::test]
    async fn oversized_and_garbage_lines_are_skipped() {
        let mut rig = Rig::start_with(false, 1024, NO_RETRY).await;
        rig.agent.hello().await;
        rig.agent.raw(&[b'x'; 5000]).await;
        rig.agent.raw(b"\nnot json\n{\"nope\":1}\n").await;
        rig.agent.event(AgentEvent::Text("ok".into())).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(s.rows.iter().filter(|r| r.text.contains("skipped")).count(), 2);
        assert_eq!(s.rows.last().unwrap().text, "ok");
    }

    #[tokio::test]
    async fn detach_and_exit_end_the_session_cleanly() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Detached { reason: "taken by laptop".into() }).await;
        within(rig.done).await.unwrap().unwrap();
        let s = rig.state.borrow().clone();
        assert!(s.rows.iter().any(|r| r.text.contains("taken by laptop")) && !s.control);

        let mut rig = Rig::ready().await;
        rig.agent.event(AgentEvent::Exit).await;
        within(rig.done).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn unsupported_requests_get_no_decision_and_a_web_setup_falls_back() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Ask { id: 1, questions: vec![] }).await;
        rig.wire(WireEvent::WebSetup { id: 2 }).await;
        let s = rig.until(|s| s.rows.iter().any(|r| r.text.contains("asks a question"))).await;
        assert!(s.request.is_none());
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Dropped { id: 2 })));
    }

    fn input(text: &str) -> mu_base::message::UserInput {
        text.into()
    }

    fn ask(labels: &[&str], multi: bool, skippable: bool) -> mu_base::events::AskQuestion {
        use mu_base::events::{AskOption, AskQuestion};
        AskQuestion {
            question: "Which?".into(),
            context: Some("why".into()),
            header: Some("Pick".into()),
            options: labels
                .iter()
                .map(|l| AskOption { label: (*l).into(), description: None, preview: None, kind: None, artifact: None })
                .collect(),
            multi,
            recommended: None,
            confirm: false,
            skippable,
        }
    }

    fn review(content: &str, actions: Vec<mu_base::events::ActionSpec>) -> mu_base::events::ReviewRequest {
        mu_base::events::ReviewRequest {
            header: "Plan review".into(),
            title: "Plan".into(),
            uri: None,
            file: None,
            content: content.into(),
            note: None,
            actions,
            default: 0,
            models: false,
            cancel_turn: false,
            cancel_notice: String::new(),
        }
    }

    fn action(id: &str, input: mu_base::events::ActionInput, disabled: bool) -> mu_base::events::ActionSpec {
        mu_base::events::ActionSpec {
            id: id.into(),
            label: id.into(),
            disabled,
            input,
            keeps_context: false,
            approves: id == "approve",
        }
    }

    fn reply(indices: &[u32], text: &str) -> ReplyChoice {
        ReplyChoice { indices: indices.to_vec(), text: text.into() }
    }

    #[tokio::test]
    async fn steer_follow_up_and_images_depend_on_the_turn() {
        let mut rig = Rig::ready().await;
        let png = mu_base::message::Image { data: "AAAA".into(), mime_type: "image/png".into(), ..Default::default() };
        rig.send("look", vec![png], true).await.unwrap();
        let ClientLine::Message { id, command: Command::Prompt(i) } = rig.agent.recv().await else { panic!() };
        assert!(i.text == "look" && i.images.len() == 1 && i.images[0].mime_type == "image/png");
        rig.agent.send(AgentLine::Receipt { id, accepted: true }).await;
        rig.agent.event(AgentEvent::TurnStart).await;
        let s = rig.until(|s| s.running).await;
        assert_eq!(s.status, "working");
        rig.send("left", vec![], true).await.unwrap();
        assert!(matches!(rig.agent.recv().await, ClientLine::Message { command: Command::Steer(_), .. }));
        rig.send("later", vec![], false).await.unwrap();
        assert!(matches!(rig.agent.recv().await, ClientLine::Message { command: Command::FollowUp(_), .. }));
        assert!(rig.send(" ", vec![], false).await.unwrap_err().contains("empty prompt"));
        rig.until(|s| s.status.contains("empty prompt")).await;
    }

    #[tokio::test]
    async fn compaction_activity_is_distinct_from_the_running_turn() {
        let mut rig = Rig::ready().await;
        rig.agent.event(AgentEvent::TurnMark { leaf: Some("previous reply".into()) }).await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::user_prompt("continue")).await;
        let s = rig.until(|s| !s.rows.is_empty()).await;
        assert!(s.running && !s.compacting);

        rig.agent.event(AgentEvent::Compacting).await;
        let s = rig.until(|s| s.compacting).await;
        assert!(s.running);
        assert_eq!(roles(&s), [("user", "continue")]);

        rig.agent.event(AgentEvent::Compacted { before: 318_000, after: 12_000 }).await;
        assert!(rig.until(|s| !s.compacting).await.running);

        rig.agent.event(AgentEvent::Compacting).await;
        rig.until(|s| s.compacting).await;
        rig.agent.event(AgentEvent::Error("compaction failed: summary provider unavailable".into())).await;
        assert!(rig.until(|s| !s.compacting).await.running);

        rig.agent.event(AgentEvent::Compacting).await;
        rig.until(|s| s.compacting).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: true }).await;
        assert!(!rig.until(|s| !s.running).await.compacting);
    }

    #[tokio::test]
    async fn reconnect_restores_idle_autocompaction_from_the_host_snapshot() {
        let mut rig = Rig::retrying().await;
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("same agent")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent.snapshot(Vec::new(), None).await;
        rig.wire(WireEvent::CaughtUp).await;
        assert!(!rig.until(|s| s.ready).await.compacting);
        rig.drop_link().await;

        let mut host = mu_base::catchup::Catchup::new();
        host.event(AgentEvent::TurnMark { leaf: Some("previous reply".into()) });
        host.event(AgentEvent::TurnStart);
        host.event(AgentEvent::Compacting);

        assert!(matches!(rig.reconnect().await, ClientLine::Hello { snapshot: true, reconnect: true, .. }));
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("same agent")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        let history = vec![AgentEvent::Text("previous reply".into()), AgentEvent::BlockEnd];
        rig.agent.snapshot(host.snapshot_blocks(history), None).await;
        for mut line in host.snapshot_state(false) {
            line.push('\n');
            rig.agent.raw(line.as_bytes()).await;
        }
        let s = rig.until(|s| s.ready).await;
        assert!(s.running && s.compacting);
        assert_eq!(roles(&s), [("assistant", "previous reply")]);
    }

    #[tokio::test]
    async fn interrupt_cancels_only_a_running_turn() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Interrupt).await;
        rig.until(|s| s.status.contains("nothing is running")).await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.running).await;
        rig.act(Action::Interrupt).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::Cancel))));
        rig.agent.event(AgentEvent::TurnEnd { aborted: true }).await;
        rig.until(|s| !s.running).await;
    }

    #[tokio::test]
    async fn a_withdrawn_prompt_leaves_the_transcript_and_returns_as_a_draft() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(WIRE, None).await;
        rig.agent.snapshot(Vec::new(), None).await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
        let prompt = "check the attached photo";
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::user_prompt(prompt)).await;
        rig.until(|s| s.running && s.rows.iter().any(|r| r.text == prompt)).await;
        rig.act(Action::Interrupt).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::Withdraw))));
        rig.agent.event(AgentEvent::Withdrawn).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: true }).await;
        rig.agent
            .send(AgentLine::Pushed {
                name: mu_base::events::REWIND_SNAPSHOT.into(),
                data: json!({"blocks": [[AgentEvent::Text("earlier reply".into())]], "earlier": null}),
            })
            .await;
        let image =
            mu_base::message::Image { data: "aGk=".into(), mime_type: "image/png".into(), ..Default::default() };
        let draft = UserInput { text: prompt.into(), images: vec![image], ..Default::default() };
        rig.agent.event(AgentEvent::QueuePopped(draft)).await;
        let s = rig.until(|s| !s.restored_drafts.is_empty()).await;
        assert!(!s.running);
        assert_eq!(roles(&s), [("assistant", "earlier reply")]);
        assert_eq!(s.restored_drafts[0].text, prompt);
        assert_eq!(s.restored_drafts[0].images[0].data, b"hi");
    }

    #[tokio::test]
    async fn queue_is_listed_and_cleared_one_pop_per_entry() {
        use mu_base::events::QueueState;
        let mut rig = Rig::ready().await;
        rig.act(Action::ClearQueue).await;
        rig.until(|s| s.status.contains("queue is empty")).await;
        let q = QueueState { steer: vec![input("steer\nnow")], follow_up: vec![input("later"), input("last")] };
        rig.agent.event(AgentEvent::Queue(q)).await;
        let s = rig.until(|s| s.queue.len() == 3).await;
        assert_eq!(s.queue, ["Steer: steer now", "After turn: later", "After turn: last"]);
        rig.act(Action::ClearQueue).await;
        for _ in 0..3 {
            assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::PopQueue))));
        }
        rig.agent.event(AgentEvent::Queue(QueueState::default())).await;
        rig.until(|s| s.queue.is_empty()).await;
    }

    #[tokio::test]
    async fn rename_is_sent_by_the_controller_only() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Rename("New name".into())).await;
        let ClientLine::Command(WireCommand::Command(Command::Rename(t))) = rig.agent.recv().await else { panic!() };
        assert_eq!(t, "New name");
        rig.wire(WireEvent::Demoted { host: "laptop".into(), since: 1 }).await;
        rig.until(|s| !s.control).await;
        rig.act(Action::Rename("x".into())).await;
        rig.until(|s| s.status.contains("not in control")).await;
    }

    #[tokio::test]
    async fn an_ask_is_shown_answered_once_and_validated() {
        let mut rig = Rig::ready().await;
        let qs = vec![ask(&["a", "b"], true, false), ask(&["x"], false, true)];
        rig.wire(WireEvent::Ask { id: 7, questions: qs }).await;
        let s = rig.until(|s| s.request.is_some()).await;
        let r = s.request.unwrap();
        assert_eq!((r.id, r.title.as_str()), (7, "Pick"));
        assert_eq!(
            r.questions[0],
            Question {
                header: "Pick".into(),
                context: "why".into(),
                text: "Which?".into(),
                options: vec!["a".into(), "b".into()],
                multi: true,
                skippable: false,
                artifacts: vec![None, None]
            }
        );
        assert!(r.questions[1].skippable);

        rig.act(Action::Respond(7, vec![reply(&[5], ""), reply(&[], "")])).await;
        rig.until(|s| s.status.contains("not sent")).await;
        rig.act(Action::Respond(7, vec![reply(&[1, 0], "go"), reply(&[], "")])).await;
        let ClientLine::Command(WireCommand::Answer { id: 7, answers: Some(a) }) = rig.agent.recv().await else {
            panic!("the invalid answer was not sent first")
        };
        assert!(
            matches!(&a[0], mu_base::events::Answer::Noted { picks, note } if picks == &["b", "a"] && note == "go")
        );
        assert!(matches!(a[1], mu_base::events::Answer::Skipped));
        rig.until(|s| s.request.is_none()).await;
        rig.act(Action::Respond(7, vec![])).await;
        rig.until(|s| s.status.contains("not pending")).await;
    }

    #[tokio::test]
    async fn a_request_can_be_dismissed_and_answered_elsewhere() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Ask { id: 1, questions: vec![ask(&["a"], false, false)] }).await;
        rig.until(|s| s.request.is_some()).await;
        rig.act(Action::Respond(1, vec![])).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Answer { id: 1, answers: None })));
        rig.wire(WireEvent::Ask { id: 2, questions: vec![ask(&["a"], false, false)] }).await;
        rig.until(|s| s.request.as_ref().is_some_and(|r| r.id == 2)).await;
        rig.wire(WireEvent::Answered {
            id: 2,
            approval: false,
            summary: String::new(),
            host: "laptop".into(),
            answer: "a".into(),
        })
        .await;
        rig.until(|s| s.request.is_none()).await;
    }

    #[tokio::test]
    async fn a_review_shows_the_whole_plan_and_decides_by_action() {
        use mu_base::events::ActionInput::{None as NoText, Required};
        let mut rig = Rig::ready().await;
        let actions =
            vec![action("approve", NoText, false), action("revise", Required, false), action("off", NoText, true)];
        rig.wire(WireEvent::Review { id: 3, request: review("# Plan\n1. do it", actions) }).await;
        let s = rig.until(|s| s.request.is_some()).await;
        let r = s.request.unwrap();
        assert_eq!(r.title, "Plan review: Plan");
        assert_eq!(r.questions[0].text, "# Plan\n1. do it");
        assert_eq!(r.questions[0].options, ["approve", "revise (needs text)", "off (unavailable)"]);

        for bad in [reply(&[1], ""), reply(&[2], ""), reply(&[0, 1], "")] {
            rig.act(Action::Respond(3, vec![bad])).await;
        }
        rig.act(Action::Respond(3, vec![reply(&[1], "shorter")])).await;
        let ClientLine::Command(WireCommand::Decided { id: 3, choice }) = rig.agent.recv().await else {
            panic!("only the valid choice is sent")
        };
        assert!(choice.id == "revise" && choice.text.as_deref() == Some("shorter") && choice.model.is_none());
    }

    #[tokio::test]
    async fn a_review_that_cannot_be_read_in_full_is_not_offered() {
        use mu_base::events::ActionInput::None as NoText;
        let mut rig = Rig::ready().await;
        let actions = || vec![action("approve", NoText, false)];
        rig.wire(WireEvent::Review { id: 1, request: review("plan \u{202E}txet", actions()) }).await;
        rig.wire(WireEvent::Review { id: 2, request: review(&"x".repeat(100 << 10), actions()) }).await;
        rig.wire(WireEvent::Review { id: 3, request: review("  ", actions()) }).await;
        let s = rig.until(|s| s.rows.len() == 3).await;
        assert!(s.request.is_none() && s.rows.iter().all(|r| r.text.contains("not offered")));
        rig.act(Action::Respond(1, vec![reply(&[0], "")])).await;
        rig.until(|s| s.status.contains("not pending")).await;
    }

    #[tokio::test]
    async fn todo_and_job_output_follow_the_agent_and_a_job_can_be_stopped() {
        use mu_base::events::{JobKind, SubagentState};
        let mut rig = Rig::ready().await;
        let todo = serde_json::json!([
            {"name": "Build", "tasks": [
                {"content": "compile", "status": "completed"},
                {"content": "test", "status": "in_progress"},
                {"content": "ship", "status": "blocked", "blocker": "needs review"}]}]);
        rig.agent.event(AgentEvent::Todo(todo)).await;
        let s = rig.until(|s| !s.todo.is_empty()).await;
        let statuses: Vec<_> = s.todo[0].tasks.iter().map(|t| t.status.as_str()).collect();
        assert_eq!(statuses, ["completed", "in_progress", "blocked"]);
        assert_eq!(s.todo[0].tasks[2].blocker, "needs review");
        rig.agent.event(AgentEvent::Todo(serde_json::json!([]))).await;
        rig.until(|s| s.todo.is_empty()).await;

        rig.act(Action::StopJob("j1".into())).await;
        rig.until(|s| s.status.contains("not running")).await;
        let job = SubagentStatus {
            name: "j1".into(),
            agent: "bash".into(),
            tools: 0,
            last: "x".into(),
            state: SubagentState::Running,
            kind: JobKind::Bash,
            cwd: Default::default(),
            task: "serve".into(),
            started: std::time::SystemTime::UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: vec![],
            call: None,
            result_line: Some("done".into()),
        };
        rig.agent.event(AgentEvent::Jobs(vec![job])).await;
        rig.agent.event(AgentEvent::JobOutput { id: "j1".into(), tail: "one\n\ntwo\nthree\n".into() }).await;
        let s = rig.until(|s| s.job_details.first().is_some_and(|j| j.tail.len() == 3)).await;
        assert_eq!(s.job_details[0].tail, ["one", "two", "three"]);
        assert_eq!(s.job_details[0].result, "done");
        rig.act(Action::StopJob("j1".into())).await;
        assert!(matches!(
            rig.agent.recv().await,
            ClientLine::Command(WireCommand::Command(Command::KillJobs(Some(name)))) if name == "j1"
        ));
    }

    #[tokio::test]
    async fn observer_reads_a_child_by_job_identity_and_gets_later_model_updates() {
        use mu_base::events::{JobKind, SubagentState};
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(WIRE, None).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.wire(WireEvent::CaughtUp).await;
        let mut job = SubagentStatus {
            name: "review".into(),
            agent: "reviewer".into(),
            tools: 0,
            last: String::new(),
            kind: JobKind::Subagent,
            cwd: "/project".into(),
            task: String::new(),
            state: SubagentState::Running,
            started: std::time::UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: Some("/host-only-child-path.jsonl".into()),
            model: Some("review · demo/primary".into()),
            ports: vec![],
            call: None,
            result_line: None,
        };
        rig.agent.event(AgentEvent::Jobs(vec![job.clone()])).await;
        let initial = rig.until(|s| s.ready && !s.job_details.is_empty()).await;
        assert!(!initial.control);
        assert_eq!(initial.job_details[0].model, "review · demo/primary");
        assert!(matches!(rig.agent.recv().await, ClientLine::Host { call, .. } if call == TREE_COST));
        let (reply, result) = oneshot::channel();
        rig.act(Action::ChildTranscript { name: "review".into(), started_ms: 0, reply }).await;
        let ClientLine::Host { id, call, args } = rig.agent.recv().await else { panic!("expected a child read") };
        assert_eq!(call, CHILD_TRANSCRIPT);
        assert_eq!(args, json!({"name":"review","started_ms":0}));
        let data = json!({"available":true,"truncated":false,"rows":[{"role":"assistant","text":"Cache verified."}]});
        rig.agent.send(AgentLine::HostReply { id, result: Ok(data.clone()) }).await;
        assert_eq!(within(result).await.unwrap().unwrap(), data);
        job.model = Some("review · demo/fallback".into());
        rig.agent.event(AgentEvent::Jobs(vec![job])).await;
        let updated = rig.until(|s| s.job_details[0].model == "review · demo/fallback").await;
        assert!(!updated.control);
        let (reply, result) = oneshot::channel();
        rig.act(Action::ChildTranscript { name: "/host-only-child-path.jsonl".into(), started_ms: 0, reply }).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("no longer listed"));
    }

    #[tokio::test]
    async fn job_output_survives_completion_but_not_name_reuse() {
        use mu_base::events::{JobKind, SubagentState};
        let job = |name: &str, state| SubagentStatus {
            name: name.into(),
            agent: "worker".into(),
            tools: 0,
            last: "starting".into(),
            state,
            kind: JobKind::Bash,
            cwd: Default::default(),
            task: "cargo test".into(),
            started: std::time::SystemTime::UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: vec![],
            call: None,
            result_line: None,
        };
        let mut rig = Rig::ready().await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent
            .event(AgentEvent::ToolStart {
                id: "wait1".into(),
                name: "wait".into(),
                args: serde_json::json!({"ids":["j1"]}),
                builtin: true,
            })
            .await;
        let mut build = job("j1", SubagentState::Running);
        build.started += Duration::from_millis(1234);
        let mut worker = job("j2", SubagentState::Running);
        worker.kind = JobKind::Subagent;
        worker.started += Duration::from_millis(1375);
        let jobs = vec![job("older", SubagentState::Done), build.clone(), worker.clone()];
        rig.agent.event(AgentEvent::Jobs(jobs)).await;
        let waiting = rig.until(|s| !s.jobs.is_empty()).await;
        assert!(waiting.running);
        assert_eq!(waiting.status, "working");
        assert_eq!(only_tool(&waiting).status, crate::tools::ToolStatus::Running);
        rig.agent
            .event(AgentEvent::ToolEnd {
                id: "wait1".into(),
                name: "wait".into(),
                output: mu_base::tool::ToolOutput::ok("Timed out"),
            })
            .await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        let s = rig.until(|s| !s.running).await;
        assert_eq!(s.status, "idle");
        assert_eq!(s.jobs, ["bash j1: starting", "worker j2: starting"]);
        let poll = s.rows.last().unwrap().tool.as_ref().unwrap();
        assert_eq!(poll.status, crate::tools::ToolStatus::Done);
        assert_eq!(poll.live_job.as_deref(), Some("Running"));
        assert_eq!(poll.live_job_started_ms, Some(1234));
        let details: Vec<_> =
            s.job_details.iter().map(|j| (j.name.as_str(), j.kind.as_str(), j.state.as_str())).collect();
        assert_eq!(details, [("j1", "bash", "running"), ("j2", "worker", "running"), ("older", "bash", "done")]);
        assert_eq!(s.job_details[0].task, "cargo test");
        assert_eq!(s.job_details[0].started, 1);
        assert_eq!((s.job_details[0].started_ms, s.job_details[0].duration_ms), (Some(1234), None));
        assert_eq!((s.job_details[1].started_ms, s.job_details[1].duration_ms), (Some(1375), None));
        assert_eq!(s.job_details[2].duration_ms, None);
        let mut lines = (1..=64).map(|i| format!("retained line {i}")).collect::<Vec<_>>();
        lines.extend(["a".into(), "\u{1b}[2Jlast line".into()]);
        let output = lines.join("\n") + "\n\n";
        rig.agent.event(AgentEvent::JobOutput { id: "j1".into(), tail: output }).await;
        let s = rig.until(|s| s.jobs.first().is_some_and(|j| j.contains("last line"))).await;
        assert_eq!(s.jobs, ["bash j1: [2Jlast line", "worker j2: starting"]);
        build.state = SubagentState::Done;
        build.ended = Some(build.started + Duration::from_millis(451));
        worker.state = SubagentState::Failed;
        worker.ended = Some(worker.started + Duration::from_millis(1690));
        rig.agent.event(AgentEvent::Jobs(vec![build, worker])).await;
        rig.agent
            .event(AgentEvent::Timing(Timing::Job { name: "j2".into(), started_ms: 1375, duration_ms: 1690 }))
            .await;
        let s = rig.until(|s| s.rows.last().is_some_and(|r| r.role == "jobTiming")).await;
        assert!(s.jobs.is_empty());
        *lines.last_mut().unwrap() = "[2Jlast line".into();
        assert_eq!(s.job_details[0].tail, lines);
        assert_eq!(s.job_details[0].duration_ms, Some(451));
        assert_eq!(s.job_details[1].duration_ms, Some(1690));
        assert!(only_tool(&s).live_job.is_none());
        assert_eq!(roles(&s)[1], ("jobTiming", "j2"));
        assert_eq!((s.rows[1].started_ms, s.rows[1].duration_ms), (Some(1375), Some(1690)));
        let mut next = job("j1", SubagentState::Running);
        next.started += std::time::Duration::from_secs(1);
        next.task = format!("cargo test {}", "very_long_test_name".repeat(10));
        next.last = mu_base::text::truncate_text(&next.task, 120);
        rig.agent.event(AgentEvent::Jobs(vec![next])).await;
        let s = rig.until(|s| !s.jobs.is_empty()).await;
        assert!(s.job_details[0].tail.is_empty());
        assert!(s.job_details[0].output.is_empty(), "the initial command preview is not output");
    }

    #[tokio::test]
    async fn silence_after_connecting_times_out() {
        let (near, _far) = tokio::io::duplex(1024);
        let (_tx, rx) = mpsc::channel(1);
        let (state, _rx) = watch::channel(Snapshot::default());
        let mut once = Some(near);
        let connect = move |hello: Vec<u8>| {
            let stream = once.take();
            async move {
                let mut stream = stream.ok_or_else(|| anyhow!("used twice"))?;
                stream.write_all(&hello).await?;
                Ok(stream)
            }
        };
        let err =
            run_with(connect, false, rx, state, MAX_FRAME, Duration::from_millis(50), NO_RETRY).await.unwrap_err();
        assert!(err.to_string().contains("no agent answered"));
    }

    fn status(thinking: &str, reasoning: bool) -> AgentEvent {
        AgentEvent::Status(StatusSnapshot {
            model_id: "anthropic/claude-sonnet-5-5".into(),
            model_name: "Sonnet".into(),
            reasoning,
            thinking: thinking.into(),
            session_path: Some("/s/one.jsonl".into()),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn older_history_goes_in_front_once_for_the_token_it_was_read_for() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        for e in [
            AgentEvent::Earlier { upto: "e5".into() },
            status("high", true),
            AgentEvent::user_prompt("recent question"),
            AgentEvent::Text("recent answer".into()),
        ] {
            rig.agent.event(e).await;
        }
        rig.agent.control().await;
        let s = rig.until(|s| s.ready).await;
        assert_eq!(s.earlier.as_deref(), Some("e5"));
        assert_eq!((s.model.as_str(), s.thinking.as_str(), s.reasoning), ("Sonnet", "high", true));
        assert_eq!(s.session_path, "/s/one.jsonl");
        assert_eq!(roles(&s), [("user", "recent question"), ("assistant", "recent answer")]);

        let page = |upto: &str, text: &str, earlier: Option<&str>| Action::Prepend {
            upto: upto.into(),
            events: vec![
                AgentEvent::user_prompt(format!("{text} question")),
                AgentEvent::Text(format!("{text} answer")),
            ],
            earlier: earlier.map(String::from),
        };
        rig.act(page("e1", "stale", None)).await;
        rig.act(page("e5", "older", Some("e2"))).await;
        let s = rig.until(|s| s.rows.len() == 4).await;
        assert_eq!(s.earlier.as_deref(), Some("e2"));
        assert_eq!(
            roles(&s),
            [
                ("user", "older question"),
                ("assistant", "older answer"),
                ("user", "recent question"),
                ("assistant", "recent answer")
            ],
            "the page for another token was dropped"
        );
        // A page repeats nothing: its token was consumed.
        rig.act(page("e5", "older", Some("e2"))).await;
        rig.act(page("e2", "oldest", None)).await;
        let s = rig.until(|s| s.rows.len() == 6).await;
        assert_eq!(s.earlier, None);
        assert_eq!(s.rows[0].text, "oldest question");
        // Streaming goes on below the prepended rows.
        rig.agent.event(AgentEvent::Text(" more".into())).await;
        let s = rig.until(|s| s.rows.last().is_some_and(|r| r.text.ends_with(" more"))).await;
        assert_eq!(s.rows.len(), 6);
    }

    #[tokio::test]
    async fn an_observer_pages_and_a_page_that_does_not_fit_says_so_instead_of_growing_the_transcript() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello().await;
        rig.agent.event(AgentEvent::Earlier { upto: "e5".into() }).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        rig.until(|s| s.ready && !s.control).await;
        let big = || AgentEvent::user_prompt("x".repeat(200 << 10));
        rig.act(Action::Prepend { upto: "e5".into(), events: vec![big()], earlier: Some("e3".into()) }).await;
        rig.until(|s| s.rows.len() == 1).await;
        let events: Vec<_> = (0..10).map(|_| big()).collect();
        rig.act(Action::Prepend { upto: "e3".into(), events, earlier: Some("e1".into()) }).await;
        let s = rig.until(|s| s.rows.first().is_some_and(|r| r.text.starts_with("Older history is not shown"))).await;
        assert_eq!((s.earlier, s.rows.len()), (None, 2));
    }

    #[tokio::test]
    async fn request_retry_replaces_partial_output_without_restarting_the_turn() {
        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(REQUEST_WIRE, Some("same")).await;
        rig.agent.control().await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::user_prompt("hello")).await;
        rig.agent.event(AgentEvent::Text("earlier reply".into())).await;
        rig.agent.event(AgentEvent::Request(RequestUpdate::Sent { model: "m".into() })).await;
        rig.agent.event(AgentEvent::Thinking("abandoned thought".into())).await;
        rig.agent.event(AgentEvent::Text("abandoned answer".into())).await;
        rig.agent.event(AgentEvent::ToolCallStart { id: "old".into(), name: "bash".into(), builtin: true }).await;
        let partial = rig.until(|s| s.rows.iter().any(|r| r.tool.is_some())).await;
        assert!(partial.request_active && partial.running && !partial.can_retry);
        let (reply, result) = oneshot::channel();
        rig.act(Action::ReadRequestLine(reply)).await;
        assert_eq!(within(result).await.unwrap(), None);
        assert!(!rig.state.has_changed().unwrap(), "sampling the clock must not publish a transcript snapshot");

        let (reply, result) = oneshot::channel();
        rig.act(Action::RestartRequest(reply)).await;
        within(result).await.unwrap().unwrap();
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::RestartRequest))));
        rig.agent.event(AgentEvent::Request(RequestUpdate::Restarted)).await;
        rig.agent.event(AgentEvent::Text("new answer".into())).await;
        rig.agent.event(AgentEvent::Request(RequestUpdate::Ended)).await;
        rig.agent.event(AgentEvent::Notice("Request: 1 retry (restarted by you)".into())).await;
        let s = rig.until(|s| s.rows.iter().any(|r| r.text.starts_with("Request: 1 retry"))).await;
        assert!(!s.request_active && s.running && !s.can_retry);
        assert_eq!(
            s.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["hello", "earlier reply", "new answer", "Request: 1 retry (restarted by you)"],
        );

        let (reply, result) = oneshot::channel();
        rig.act(Action::RestartRequest(reply)).await;
        assert!(within(result).await.unwrap().is_err(), "a running turn without a request cannot restart");
    }

    #[test]
    fn request_status_uses_its_own_clock_and_follows_without_waiting_for_more_events() {
        let mut model = Model { wire: REQUEST_WIRE, ready: true, control: true, running: true, ..Default::default() };
        let t = Instant::now();
        model.event_at(AgentEvent::Request(RequestUpdate::Sent { model: "m".into() }), t);
        let at = |s| t + Duration::from_secs(s);
        assert!(model.snapshot().request_active);
        assert_eq!(model.request_line(at(19)), None);
        assert_eq!(model.request_line(at(20)).as_deref(), Some("m · waiting for a response 20s"));
        model.event_at(AgentEvent::Request(RequestUpdate::Headers { status: 200 }), at(21));
        assert_eq!(model.request_line(at(22)).as_deref(), Some("m · 200 · waiting for the first event 1s"));
        model.event_at(AgentEvent::Request(RequestUpdate::Progress), at(23));
        assert_eq!(model.request_line(at(24)), None);

        let (reply, result) = oneshot::channel();
        assert!(model.action(Action::DebugRequest(reply)).is_empty());
        assert!(result.blocking_recv().unwrap().is_ok());
        let debug = &model.snapshot().rows[0].text;
        assert!(debug.contains("Following requests") && debug.contains("headers 200"), "{debug}");
        assert_eq!(model.request_line(at(24)).as_deref(), Some("m · receiving"));
        let (reply, result) = oneshot::channel();
        model.action(Action::DebugRequest(reply));
        assert!(result.blocking_recv().unwrap().is_ok());
        assert_eq!(model.request_line(at(24)), None);
        assert_eq!(model.snapshot().rows.last().unwrap().text, "Stopped following requests");

        model.control = false;
        let (reply, result) = oneshot::channel();
        assert!(model.action(Action::RestartRequest(reply)).is_empty());
        assert!(result.blocking_recv().unwrap().is_err(), "observers cannot restart the request");
        model.control = true;
        model.wire = REQUEST_WIRE - 1;
        assert!(!model.snapshot().request_active);
        let (reply, result) = oneshot::channel();
        assert!(model.action(Action::RestartRequest(reply)).is_empty());
        assert!(result.blocking_recv().unwrap().is_err(), "older peers never receive RestartRequest");
    }

    #[tokio::test]
    async fn retry_is_offered_after_a_failed_or_aborted_turn_and_sent_as_the_agents_own_command() {
        let mut rig = Rig::ready().await;
        rig.act(Action::Retry).await;
        rig.until(|s| s.status.contains("nothing to retry")).await;
        assert!(!rig.state.borrow().can_retry);

        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::Error("provider overloaded".into())).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        let s = rig.until(|s| s.can_retry).await;
        assert!(!s.running);
        rig.act(Action::Retry).await;
        let ClientLine::Command(WireCommand::Command(Command::Retry)) = rig.agent.recv().await else {
            panic!("the refused retry was sent, or the real one was not")
        };

        rig.agent.event(AgentEvent::TurnStart).await;
        let s = rig.until(|s| s.running).await;
        assert!(!s.can_retry, "a running turn is not retried");
        rig.agent.event(AgentEvent::Text("partial".into())).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: true }).await;
        rig.until(|s| s.can_retry).await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::Text("done".into())).await;
        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        rig.until(|s| !s.running && !s.can_retry).await;
    }

    #[tokio::test]
    async fn status_keeps_the_worktree_as_the_inspection_directory() {
        let mut rig = Rig::ready().await;
        rig.agent.event(AgentEvent::Cwd("/work/branch".into())).await;
        let status = StatusSnapshot {
            local_dir: Some("/home/user/.mu/local/session".into()),
            permissions: PermissionMode::Ask,
            ..Default::default()
        };
        rig.agent.event(AgentEvent::Status(status)).await;
        assert_eq!(rig.until(|s| s.permissions == "ask").await.cwd, "/work/branch");
    }

    #[test]
    fn permissions_query_survives_confirmation_of_the_mode_already_shown_by_status() {
        let mut model = Model::default();
        model.event(AgentEvent::Status(StatusSnapshot { permissions: PermissionMode::Edits, ..Default::default() }));
        model.action(Action::ShowPermissions);
        model.event(AgentEvent::PermissionMode(PermissionMode::Edits));
        assert!(model.snapshot().status.ends_with("permissions: edits (ask | edits | yolo)"));
        model.event(AgentEvent::Status(StatusSnapshot { permissions: PermissionMode::Ask, ..Default::default() }));
        assert!(!model.snapshot().status.contains("permissions: edits"));
    }

    #[tokio::test]
    async fn settings_permissions_follow_the_agent_and_can_change_while_a_turn_runs() {
        let mut rig = Rig::ready().await;
        assert_eq!(rig.until(|s| s.ready).await.permissions, "");
        let st = StatusSnapshot { permissions: PermissionMode::Ask, ..Default::default() };
        rig.agent.event(AgentEvent::Status(st)).await;
        rig.until(|s| s.permissions == "ask").await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.running).await;
        rig.act(Action::SetPermissions(PermissionMode::Edits)).await;
        assert!(matches!(
            rig.agent.recv().await,
            ClientLine::Command(WireCommand::Command(Command::SetPermissionMode(PermissionMode::Edits)))
        ));
        assert_eq!(rig.until(|s| s.running).await.permissions, "ask", "the agent's event decides, not the request");
        rig.agent.event(AgentEvent::PermissionMode(PermissionMode::Edits)).await;
        rig.until(|s| s.permissions == "edits").await;
        rig.act(Action::ShowPermissions).await;
        rig.until(|s| s.status.contains("permissions: edits (ask | edits | yolo)")).await;
    }

    #[tokio::test]
    async fn model_and_thinking_commands_need_control_and_follow_the_agents_status() {
        let mut rig = Rig::ready().await;
        rig.agent.event(status("low", true)).await;
        rig.until(|s| s.thinking == "low").await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Host { call, .. } if call == TREE_COST));
        rig.act(Action::SetThinking(Thinking::High)).await;
        rig.act(Action::SetModel("local/tiny".into())).await;
        assert!(matches!(
            rig.agent.recv().await,
            ClientLine::Command(WireCommand::Command(Command::SetThinking(Thinking::High)))
        ));
        assert!(matches!(
            rig.agent.recv().await,
            ClientLine::Command(WireCommand::Command(Command::SetModel(m))) if m == "local/tiny"
        ));
        rig.agent.event(status("high", false)).await;
        let s = rig.until(|s| s.thinking == "high").await;
        assert!(!s.reasoning, "the agent's own status decides whether thinking exists");

        rig.wire(WireEvent::Demoted { host: "laptop".into(), since: 1 }).await;
        rig.until(|s| !s.control).await;
        rig.act(Action::SetModel("other/model".into())).await;
        rig.until(|s| s.status.contains("not in control")).await;
        rig.act(Action::Rename("x".into())).await;
        rig.until(|s| s.status.contains("not in control")).await;
    }

    #[tokio::test]
    async fn a_mode_is_the_agents_own_command_and_waits_for_an_idle_turn() {
        let mut rig = Rig::ready().await;
        rig.act(Action::EnterMode { name: "plan".into(), prompt: Some("go".into()) }).await;
        rig.act(Action::ExitMode).await;
        assert!(matches!(
            rig.agent.recv().await,
            ClientLine::Command(WireCommand::Command(Command::Mode { name, prompt })) if name == "plan" && prompt.as_deref() == Some("go")
        ));
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::ExitMode))));
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.running).await;
        rig.act(Action::ExitMode).await;
        rig.until(|s| s.status.contains("running turn")).await;
    }

    #[tokio::test]
    async fn branch_commands_are_typed_and_need_an_idle_controller() {
        let mut rig = Rig::ready().await;
        let (reply, result) = oneshot::channel();
        rig.act(Action::ForkSession(reply)).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::Fork))));
        assert_eq!(within(result).await.unwrap(), Ok(()));

        let (reply, result) = oneshot::channel();
        rig.act(Action::ListRewind(reply)).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("Update and restart"));

        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.running).await;
        let (reply, result) = oneshot::channel();
        rig.act(Action::ForkSession(reply)).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("running turn"));

        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.until(|s| !s.control && !s.running).await;
        let (reply, result) = oneshot::channel();
        rig.act(Action::ForkSession(reply)).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("Not in control"));
    }

    #[tokio::test]
    async fn rewind_selects_a_host_point_and_replaces_the_transcript_and_history_cursor() {
        use mu_base::events::{REWIND_SNAPSHOT, RewindPoint};

        let mut rig = Rig::start(false).await;
        rig.agent.hello_as(WIRE, None).await;
        rig.agent.snapshot(vec![vec![AgentEvent::user_prompt("abandoned")]], Some("snapshot:before")).await;
        rig.agent.control().await;
        rig.until(|s| s.ready && s.earlier.as_deref() == Some("snapshot:before")).await;
        let (reply, result) = oneshot::channel();
        rig.act(Action::ListRewind(reply)).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::ListRewind))));
        rig.agent
            .event(AgentEvent::RewindPoints(vec![
                RewindPoint { id: "old-prompt".into(), text: "An older question".into(), reply: false },
                RewindPoint { id: "old-reply".into(), text: "An older answer".into(), reply: true },
            ]))
            .await;
        let choices = within(result).await.unwrap().unwrap();
        assert_eq!(
            choices.iter().map(|p| (p.id.as_str(), p.reply)).collect::<Vec<_>>(),
            [("old-reply", true), ("old-prompt", false),]
        );

        let (reply, result) = oneshot::channel();
        rig.act(Action::Rewind { id: choices[0].id.clone(), reply }).await;
        assert!(
            matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Command(Command::Rewind(id))) if id == "old-reply")
        );
        assert_eq!(within(result).await.unwrap(), Ok(()));
        assert_eq!(rig.state.borrow().rows[0].text, "abandoned", "only the agent can confirm a reset");

        rig.agent
            .send(AgentLine::Pushed {
                name: REWIND_SNAPSHOT.into(),
                data: json!({"blocks": [[AgentEvent::Text("An older answer".into())]], "earlier": "snapshot:after"}),
            })
            .await;
        let reset = rig.until(|s| s.earlier.as_deref() == Some("snapshot:after")).await;
        assert!(reset.ready && reset.control && !reset.running);
        assert_eq!(reset.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["An older answer"]);

        let (reply, result) = oneshot::channel();
        rig.act(Action::Rewind { id: choices[1].id.clone(), reply }).await;
        assert!(within(result).await.unwrap().unwrap_err().contains("conversation changed"));
    }

    #[tokio::test]
    async fn an_ask_names_the_artifacts_of_its_options_without_their_bytes() {
        use mu_base::events::{Artifact, ArtifactKind};
        let mut rig = Rig::ready().await;
        let mut q = ask(&["image", "page", "file", "plain"], false, false);
        let art = |kind, target: &str, blob: &str, bytes| {
            Some(Artifact { kind, target: target.into(), blob: blob.into(), bytes, mime_type: String::new() })
        };
        q.options[0].artifact = art(ArtifactKind::Image, "/srv/a.png", "h1", 10);
        q.options[1].artifact = art(ArtifactKind::Link, "https://example.com/p", "", 0);
        q.options[2].artifact = art(ArtifactKind::Link, "/srv/out.html", "", 0);
        rig.wire(WireEvent::Ask { id: 8, questions: vec![q] }).await;
        let s = rig.until(|s| s.request.is_some()).await;
        let a = &s.request.unwrap().questions[0].artifacts;
        let kinds: Vec<_> = a.iter().map(|a| a.as_ref().map(|a| (a.kind, a.name.as_str()))).collect();
        assert_eq!(
            kinds,
            [
                Some((ArtifactType::Image, "a.png")),
                Some((ArtifactType::Web, "https://example.com/p")),
                Some((ArtifactType::Remote, "out.html")),
                None
            ]
        );
    }

    const SYNTHETIC_SECRET: &str = "synthetic-disposable-value-0042";

    fn secret_request() -> ApprovalRequest {
        let mut r = request("gh auth status");
        r.secret = Some(Box::new(SecretRequest {
            label: "Test token".into(),
            env: "TEST_TOKEN".into(),
            cwd: "/work".into(),
            host: "devbox".into(),
        }));
        r
    }

    async fn ready_at(rig: &mut Rig, token: Option<&str>) {
        rig.agent.hello_as(WIRE, token).await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
    }

    async fn sent_message(rig: &mut Rig) -> (u64, String) {
        let ClientLine::Message { id, command } = rig.agent.recv().await else { panic!("expected a message") };
        let (Command::Prompt(i) | Command::FollowUp(i) | Command::Steer(i)) = command else { panic!() };
        (id, i.text)
    }

    fn hello_of(line: &ClientLine) -> (bool, bool, String, WireRole) {
        let ClientLine::Hello { reconnect, take, client, role, .. } = line else { panic!("expected a hello") };
        (*reconnect, *take, client.clone(), *role)
    }

    #[tokio::test]
    async fn a_dropped_link_keeps_the_transcript_and_resends_unreceipted_messages_in_order_to_the_same_process() {
        let mut rig = Rig::retrying().await;
        let (_, _, client, _) = hello_of(&rig.hello);
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("proc-1")).await;
        rig.agent.snapshot(Vec::new(), None).await;
        rig.agent.control().await;
        let generation = rig.until(|s| s.ready).await.connection_generation;
        rig.act(Action::Prompt("first".into())).await;
        let (id, _) = sent_message(&mut rig).await;
        rig.agent.send(AgentLine::Receipt { id, accepted: true }).await;
        rig.agent.event(AgentEvent::user_prompt("first")).await;
        let s = rig.until(|s| roles(s) == [("user", "first")]).await;
        assert_eq!(s.connection_generation, generation);

        rig.act(Action::Prompt("second".into())).await;
        rig.act(Action::Prompt("third".into())).await;
        let pending = [sent_message(&mut rig).await, sent_message(&mut rig).await];
        rig.drop_link().await;

        let s = rig.until(|s| s.reconnecting).await;
        assert!(s.status.starts_with("reconnecting") && !s.ready && !s.control);
        assert_eq!(roles(&s), [("user", "first")]);

        let current =
            || ["first", "second", "third"].into_iter().map(|text| vec![AgentEvent::user_prompt(text)]).collect();
        let hello = rig.reconnect().await;
        assert_eq!(hello_of(&hello), (true, false, client, WireRole::Control));
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("proc-1")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        rig.agent.snapshot(current(), None).await;
        let s = rig.check_before_caught_up().await;
        assert!(s.reconnecting && !s.ready && !s.control);
        assert_eq!(roles(&s), [("user", "first")], "the agent's newer transcript is staged until CaughtUp");
        rig.wire(WireEvent::CaughtUp).await;
        for (id, text) in pending {
            assert_eq!(sent_message(&mut rig).await, (id, text));
            rig.agent.send(AgentLine::Receipt { id, accepted: true }).await;
        }
        let s = rig.until(|s| s.ready && s.status == "idle").await;
        assert!(!s.reconnecting && s.control);
        assert_ne!(s.connection_generation, generation);
        assert_eq!(roles(&s), [("user", "first"), ("user", "second"), ("user", "third")]);

        // Receipted messages are never sent again, on any later connection.
        rig.drop_link().await;
        rig.reconnect().await;
        rig.agent.hello_as(SNAPSHOT_WIRE, Some("proc-1")).await;
        rig.agent.snapshot(current(), None).await;
        rig.agent.control().await;
        rig.until(|s| s.ready).await;
        rig.act(Action::Prompt("fourth".into())).await;
        let (fourth, text) = sent_message(&mut rig).await;
        assert_eq!((fourth, text.as_str()), (4, "fourth"));
    }

    #[tokio::test]
    async fn every_unreceipted_message_is_resent_in_order_with_its_own_kind_and_id() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.act(Action::Prompt("a".into())).await;
        sent_message(&mut rig).await;
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.until(|s| s.running).await;
        rig.act(Action::Prompt("b".into())).await;
        rig.send("c", vec![], true).await.unwrap();
        for _ in 0..2 {
            sent_message(&mut rig).await;
        }
        rig.drop_link().await;
        rig.reconnect().await;
        ready_at(&mut rig, Some("p")).await;
        let mut seen = Vec::new();
        for _ in 0..3 {
            let ClientLine::Message { id, command } = rig.agent.recv().await else { panic!() };
            let kind = match command {
                Command::Prompt(_) => "prompt",
                Command::FollowUp(_) => "follow-up",
                Command::Steer(_) => "steer",
                _ => "other",
            };
            seen.push((id, kind));
        }
        assert_eq!(seen, [(1, "prompt"), (2, "follow-up"), (3, "steer")]);
    }

    #[tokio::test]
    async fn another_process_or_no_token_reports_uncertainty_and_sends_nothing() {
        for (before, after) in
            [(Some("proc-1"), Some("proc-2")), (None, None), (Some("proc-1"), Some("")), (Some(""), Some(""))]
        {
            let mut rig = Rig::retrying().await;
            ready_at(&mut rig, before).await;
            rig.act(Action::Prompt("lost one".into())).await;
            sent_message(&mut rig).await;
            rig.drop_link().await;
            rig.reconnect().await;
            ready_at(&mut rig, after).await;
            let s = rig.until(|s| s.rows.iter().any(|r| r.text.contains("Delivery not confirmed"))).await;
            assert!(s.rows.iter().any(|r| r.text.contains("lost one")), "{before:?} {after:?}");
            rig.act(Action::Prompt("fresh".into())).await;
            let (id, text) = sent_message(&mut rig).await;
            assert_eq!((id, text.as_str()), (2, "fresh"), "the next line is a new message, not the old one");
        }
    }

    #[tokio::test]
    async fn a_partial_handshake_cannot_transfer_pending_messages_to_another_process() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("original")).await;
        rig.act(Action::Prompt("only for original".into())).await;
        sent_message(&mut rig).await;
        rig.drop_link().await;
        rig.reconnect().await;
        rig.agent.hello_as(WIRE, Some("replacement")).await;
        rig.drop_link().await;
        rig.reconnect().await;
        ready_at(&mut rig, Some("replacement")).await;
        rig.act(Action::Prompt("fresh".into())).await;
        assert_eq!(sent_message(&mut rig).await.1, "fresh");
        rig.until(|s| s.rows.iter().any(|r| r.text.contains("Delivery not confirmed"))).await;
    }

    #[tokio::test]
    async fn an_observer_after_reconnecting_never_resends() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.act(Action::Prompt("held".into())).await;
        sent_message(&mut rig).await;
        rig.drop_link().await;
        rig.reconnect().await;
        rig.agent.hello_as(WIRE, Some("p")).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.agent.wire(WireEvent::Pending { ids: vec![] }).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert!(
            !s.control && s.rows.iter().any(|r| r.text.contains("Delivery not confirmed") && r.text.contains("held"))
        );
        rig.act(Action::Prompt("blocked".into())).await;
        rig.until(|s| s.status.contains("not sent")).await;
    }

    #[tokio::test]
    async fn an_older_host_that_gained_a_controller_while_away_comes_back_as_an_observer() {
        let mut rig = Rig::start_with(true, MAX_FRAME, THREE_RETRIES).await;
        assert!(matches!(rig.hello, ClientLine::Hello { take: true, .. }), "the first attach was confirmed");
        ready_at(&mut rig, Some("p")).await;
        rig.act(Action::Prompt("pending".into())).await;
        sent_message(&mut rig).await;
        rig.drop_link().await;
        let hello = rig.reconnect().await;
        assert!(matches!(hello, ClientLine::Hello { take: false, reconnect: true, role: WireRole::Control, .. }));
        rig.agent.send(AgentLine::Busy { host: "laptop".into(), since: 7 }).await;
        let hello = rig.reconnect().await;
        assert!(matches!(hello, ClientLine::Hello { take: false, reconnect: true, role: WireRole::Observe, .. }));
        rig.agent.hello_as(WIRE, Some("p")).await;
        rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
        rig.agent.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready).await;
        assert!(!s.control && s.status.contains("restart the agent to send"), "{}", s.status);
        assert!(s.rows.iter().any(|r| r.text.contains("Delivery not confirmed") && r.text.contains("pending")));
    }

    #[tokio::test]
    async fn retries_are_bounded_and_the_final_state_is_readable_with_uncertain_delivery() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.agent.event(AgentEvent::user_prompt("kept")).await;
        rig.act(Action::Prompt("unsure".into())).await;
        sent_message(&mut rig).await;
        rig.until(|s| s.rows.len() == 1).await;
        rig.streams = None;
        rig.drop_link().await;
        let err = within(rig.done).await.unwrap().unwrap_err().to_string();
        assert!(err.contains("no route"), "{err}");
        let s = rig.state.borrow().clone();
        assert!(s.status.starts_with("disconnected") && !s.reconnecting && !s.ready);
        assert!(s.rows.iter().any(|r| r.text == "kept"), "the last transcript is still shown");
        assert!(s.rows.iter().any(|r| r.text.contains("Delivery not confirmed") && r.text.contains("unsure")));
    }

    async fn drop_and_catch_up(rig: &mut Rig) {
        rig.drop_link().await;
        rig.reconnect().await;
        ready_at(rig, Some("p")).await;
    }

    #[tokio::test]
    async fn a_link_that_keeps_dropping_after_catching_up_runs_out_of_retries() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        for _ in 0..THREE_RETRIES.attempts {
            drop_and_catch_up(&mut rig).await;
        }
        rig.drop_link().await;
        let err = within(rig.done).await.unwrap().unwrap_err().to_string();
        assert!(err.contains("connection lost"), "{err}");
    }

    #[tokio::test]
    async fn a_stable_connection_or_a_resume_restores_the_retries() {
        let stable = Retry { stable: Duration::ZERO, ..THREE_RETRIES };
        let mut rig = Rig::start_with(false, MAX_FRAME, stable).await;
        ready_at(&mut rig, Some("p")).await;
        for _ in 0..=THREE_RETRIES.attempts {
            drop_and_catch_up(&mut rig).await;
        }

        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        for _ in 0..THREE_RETRIES.attempts {
            drop_and_catch_up(&mut rig).await;
        }
        rig.act(Action::Suspend).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Detach));
        rig.until(|s| s.paused).await;
        rig.act(Action::Resume).await;
        rig.reconnect().await;
        ready_at(&mut rig, Some("p")).await;
        for _ in 0..THREE_RETRIES.attempts {
            drop_and_catch_up(&mut rig).await;
        }
    }

    #[tokio::test]
    async fn a_refusal_is_not_retried() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.drop_link().await;
        rig.reconnect().await;
        rig.agent.send(AgentLine::Error("no such session".into())).await;
        let err = within(rig.done).await.unwrap().unwrap_err().to_string();
        assert!(err.contains("no such session"), "{err}");
    }

    #[tokio::test]
    async fn requests_are_reconciled_after_a_drop_and_never_answered_again() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.wire(WireEvent::Approve { id: 9, request: request("ls") }).await;
        rig.wire(WireEvent::Approve { id: 10, request: request("pwd") }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.act(Action::Approve(9, true)).await;
        approval_decision(rig.agent.recv().await);
        rig.drop_link().await;
        let s = rig.until(|s| s.reconnecting).await;
        assert!(s.approval.is_none(), "an approval cannot be answered on a connection that is gone");
        rig.reconnect().await;
        rig.agent.hello_as(WIRE, Some("p")).await;
        rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
        // Only 10 is still pending: 9 may or may not have been received before the drop.
        rig.wire(WireEvent::Approve { id: 10, request: request("pwd") }).await;
        rig.wire(WireEvent::Pending { ids: vec![10] }).await;
        rig.wire(WireEvent::CaughtUp).await;
        let s = rig.until(|s| s.ready && s.approval.is_some()).await;
        assert_eq!(s.approval.unwrap().id, 10);
        assert!(s.rows.iter().any(|r| r.text.contains("Request 9 was answered just as the connection dropped")));
        rig.act(Action::Approve(10, false)).await;
        let (id, _) = approval_decision(rig.agent.recv().await);
        assert_eq!(id, 10, "request 9 was not answered again");
    }

    #[tokio::test]
    async fn suspending_while_waiting_for_hello_does_not_wait_for_the_host() {
        let mut rig = Rig::retrying().await;
        rig.act(Action::Suspend).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Detach));
        rig.until(|s| s.paused).await;
        rig.act(Action::Resume).await;
        assert!(matches!(rig.reconnect().await, ClientLine::Hello { take: false, .. }));
    }

    #[tokio::test]
    async fn suspending_detaches_keeps_the_screen_and_reconnects_only_on_resume() {
        let mut rig = Rig::retrying().await;
        ready_at(&mut rig, Some("p")).await;
        rig.agent.event(AgentEvent::user_prompt("visible")).await;
        rig.act(Action::Prompt("sent".into())).await;
        sent_message(&mut rig).await;
        rig.act(Action::Suspend).await;
        assert!(matches!(rig.agent.recv().await, ClientLine::Detach));
        let s = rig.until(|s| s.paused).await;
        assert!(s.rows.iter().any(|r| r.text == "visible") && !s.ready && !s.control);
        assert!(rig.send("typed while away", vec![], false).await.unwrap_err().contains("background"));
        rig.until(|s| s.status.contains("background")).await;
        rig.act(Action::Resume).await;
        let hello = rig.reconnect().await;
        assert!(matches!(hello, ClientLine::Hello { reconnect: true, take: false, role: WireRole::Control, .. }));
        rig.agent.hello_as(WIRE, Some("p")).await;
        rig.agent.control().await;
        let (id, text) = sent_message(&mut rig).await;
        assert_eq!((id, text.as_str()), (1, "sent"), "the message without a receipt, once");
        let s = rig.until(|s| s.ready && !s.paused).await;
        assert!(s.control);
    }

    #[tokio::test]
    async fn a_command_secret_is_masked_sent_once_in_the_decision_and_never_kept() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 5, request: secret_request() }).await;
        let s = rig.until(|s| s.approval.is_some()).await;
        let a = s.approval.unwrap();
        let prompt = a.secret.unwrap();
        assert_eq!((prompt.label.as_str(), prompt.env.as_str()), ("Test token", "TEST_TOKEN"));
        assert_eq!((prompt.cwd.as_str(), prompt.host.as_str()), ("/work", "devbox"));

        rig.act(Action::Approve(5, true)).await;
        rig.until(|s| s.status.contains("needs its secret")).await;
        rig.act(Action::ApproveWithSecret(5, SecretText::new(String::new()))).await;
        rig.until(|s| s.status.contains("secret is empty")).await;
        rig.act(Action::ApproveWithSecret(5, SecretText::new("a\nb".into()))).await;
        rig.until(|s| s.status.contains("control characters")).await;
        rig.act(Action::ApproveWithSecret(5, SecretText::new(SYNTHETIC_SECRET.into()))).await;
        let (id, decision) = approval_decision(rig.agent.recv().await);
        assert_eq!(id, 5);
        let ApprovalDecision::Allow { scope: ApprovalScope::Once, secret: Some(secret), .. } = decision else {
            panic!("expected an allow with a secret")
        };
        assert_eq!(secret.expose(), SYNTHETIC_SECRET);
        let s = rig.until(|s| s.approval.is_none()).await;
        rig.act(Action::ApproveWithSecret(5, SecretText::new(SYNTHETIC_SECRET.into()))).await;
        let s2 = rig.until(|s| s.status.contains("does not take a secret")).await;
        for shown in [format!("{s:?}"), format!("{s2:?}")] {
            assert!(!shown.contains(SYNTHETIC_SECRET), "the secret leaked into the state the UI reads");
        }
    }

    #[tokio::test]
    async fn a_denied_secret_approval_sends_no_secret() {
        let mut rig = Rig::ready().await;
        rig.wire(WireEvent::Approve { id: 5, request: secret_request() }).await;
        rig.until(|s| s.approval.is_some()).await;
        rig.act(Action::Approve(5, false)).await;
        let (_, decision) = approval_decision(rig.agent.recv().await);
        assert!(matches!(decision, ApprovalDecision::Deny { note: None }));
    }

    #[tokio::test]
    async fn a_secret_request_with_a_hidden_or_malformed_part_is_not_offered() {
        let mut rig = Rig::ready().await;
        for (id, label, env) in
            [(1, "Tok\u{202E}en", "OK"), (2, "Token", "BAD NAME"), (3, "Token", "1ABC"), (4, " ", "OK")]
        {
            let mut r = secret_request();
            r.secret = Some(Box::new(SecretRequest {
                label: label.into(),
                env: env.into(),
                cwd: String::new(),
                host: String::new(),
            }));
            rig.wire(WireEvent::Approve { id, request: r }).await;
        }
        let s = rig.until(|s| s.rows.len() == 4).await;
        assert!(s.approval.is_none() && s.rows.iter().all(|r| r.text.contains("not offered")));
    }

    #[tokio::test]
    async fn tree_cost_updates_snapshot_and_subagent_job_costs() {
        let mut rig = Rig::ready().await;
        let child_path = PathBuf::from("/tmp/child-a.jsonl");
        let child = SubagentStatus {
            name: "ClientPhase".into(),
            agent: "task".into(),
            tools: 3,
            last: "cargo test".into(),
            state: mu_base::events::SubagentState::Running,
            kind: mu_base::events::JobKind::Subagent,
            cwd: PathBuf::from("/repo"),
            task: "implement client".into(),
            started: std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            ended: None,
            delivered: false,
            note: None,
            session: Some(child_path.clone()),
            model: Some("task · openai-chatgpt/gpt-5.4".into()),
            ports: vec![],
            call: None,
            result_line: None,
        };
        rig.agent.event(AgentEvent::Jobs(vec![child.clone()])).await;
        let ClientLine::Host { id, call, args } = rig.agent.recv().await else {
            panic!("expected tree_cost request");
        };
        assert_eq!(call, TREE_COST);
        let parsed: TreeArgs = serde_json::from_value(args).unwrap();
        assert_eq!(parsed.children, vec![SubagentRef { path: child_path.clone(), running: true }]);

        let spend = Spend { total: 0.64, costs: vec![(child_path.clone(), 0.42)] };
        rig.agent.send(AgentLine::HostReply { id, result: Ok(serde_json::to_value(spend).unwrap()) }).await;
        let s = rig.until(|s| (s.subagent_cost - 0.64).abs() < 1e-9).await;
        assert_eq!(s.job_details.len(), 1);
        assert_eq!(s.job_details[0].cost, Some(0.42));

        let mut done = child;
        done.state = mu_base::events::SubagentState::Done;
        done.ended = Some(done.started + Duration::from_secs(90));
        rig.agent.event(AgentEvent::Jobs(vec![done])).await;
        let ClientLine::Host { id, call, args } = rig.agent.recv().await else {
            panic!("expected final tree_cost request on completion");
        };
        assert_eq!(call, TREE_COST);
        let parsed: TreeArgs = serde_json::from_value(args).unwrap();
        assert_eq!(parsed.children, vec![SubagentRef { path: child_path.clone(), running: false }]);
        let final_spend = Spend { total: 0.72, costs: vec![(child_path, 0.50)] };
        rig.agent.send(AgentLine::HostReply { id, result: Ok(serde_json::to_value(final_spend).unwrap()) }).await;
        let s = rig.until(|s| (s.subagent_cost - 0.72).abs() < 1e-9).await;
        assert_eq!(s.job_details[0].cost, Some(0.50));
    }

    #[tokio::test]
    async fn tree_cost_drains_completion_refresh_after_inflight_reply_and_publishes_turn_end() {
        let mut rig = Rig::ready().await;
        let child_path = PathBuf::from("/tmp/child-b.jsonl");
        let mut child = SubagentStatus {
            name: "ClientPhase".into(),
            agent: "task".into(),
            tools: 1,
            last: "cargo test".into(),
            state: mu_base::events::SubagentState::Running,
            kind: mu_base::events::JobKind::Subagent,
            cwd: PathBuf::from("/repo"),
            task: "implement client".into(),
            started: std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000),
            ended: None,
            delivered: false,
            note: None,
            session: Some(child_path.clone()),
            model: Some("task · openai-chatgpt/gpt-5.4".into()),
            ports: vec![],
            call: None,
            result_line: None,
        };
        rig.agent.event(AgentEvent::TurnStart).await;
        rig.agent.event(AgentEvent::Jobs(vec![child.clone()])).await;
        let ClientLine::Host { id: first_id, call, .. } = rig.agent.recv().await else {
            panic!("expected initial tree_cost request");
        };
        assert_eq!(call, TREE_COST);

        // Completion arrives while the first tree_cost call is still in flight.
        child.state = mu_base::events::SubagentState::Done;
        child.ended = Some(child.started + Duration::from_secs(60));
        rig.agent.event(AgentEvent::Jobs(vec![child])).await;
        let first_spend = Spend { total: 0.42, costs: vec![(child_path.clone(), 0.42)] };
        rig.agent
            .send(AgentLine::HostReply { id: first_id, result: Ok(serde_json::to_value(first_spend).unwrap()) })
            .await;

        // Replying to the first request must immediately issue the pending completion refresh.
        let ClientLine::Host { id: second_id, call, args } = rig.agent.recv().await else {
            panic!("expected completion tree_cost refresh");
        };
        assert_eq!(call, TREE_COST);
        let parsed: TreeArgs = serde_json::from_value(args).unwrap();
        assert_eq!(parsed.children, vec![SubagentRef { path: child_path.clone(), running: false }]);

        // An unchanged spend reply right after TurnEnd must not suppress TurnEnd publication.
        rig.agent.event(AgentEvent::TurnEnd { aborted: false }).await;
        let same_spend = Spend { total: 0.42, costs: vec![(child_path, 0.42)] };
        rig.agent
            .send(AgentLine::HostReply { id: second_id, result: Ok(serde_json::to_value(same_spend).unwrap()) })
            .await;
        let s = rig.until(|s| !s.running).await;
        assert!((s.subagent_cost - 0.42).abs() < 1e-9);
    }
}
