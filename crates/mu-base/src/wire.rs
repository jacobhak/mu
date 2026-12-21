//! The agent <-> front end protocol as JSON messages (plain lines, or negotiated `deflate-v1` frames after the hello),
//! for a front end that is not in the agent's process.
//!
//! In one process the two talk through `Command` and `AgentEvent`. Both are serialisable except for the
//! five events that carry an in-process reply handle; across a wire those become a request with an id on
//! the event side and a reply command on the other. `AgentAdapter` (next to the agent) and `ClientAdapter`
//! (next to the UI) convert, so neither the agent's tools nor the UI's handlers change.
//!
//! Not `mu-provider`'s `provider/wire`, which is about model APIs.

pub mod codec;
pub mod stream;

use crate::events::{ActionChoice, AgentEvent, Answer, AskQuestion, Command, PtyInput, QueueState, ReviewRequest};
use crate::image;
use crate::message::Image;
use crate::message::UserInput;
use crate::permissions::{ApprovalDecision, ApprovalRequest};
use mu_common::paths::Home;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::sync::{mpsc, oneshot};

/// Raised with every change to `WireCommand`, `WireEvent` or a host request, or to how a connection
/// starts (4: plain JSON lines behind the hello; encrypting the pipe is up to whatever carries it;
/// 5: the plan dialog became a generic document review; 6: the `read_bytes` and `write_bytes` host
/// calls, and listening `ports` on a job; 7: session rows carry `helper`, `state_key` and `actions`;
/// the `remote_action` host call; 8: the `new_agent` host call, and `targets` in the live sessions;
/// 9: `SubagentState::Queued` and `Command::Interrupt`; 10: failover events;
/// 11: a key travels as a write-only `KeyChoice` in the arguments of `check_key`, `save_key` and the
/// custom-endpoint probe and save; 12: `custom_get` answers an `EndpointDef` and a `KeyStatus`, and
/// `custom_save` takes an `EndpointDef`; 13: `key_rows` answers the rows of the key list, and a
/// `key_target` carries the notices shown after a key is saved; 14: `ToolCallStart` and `ToolStart`
/// say whether the agent runs a built-in tool of that name; 15: `ToolMeta` records a read's lines and
/// image, a search's count, a review's verdict and an ask's answers; 16: `UserPrompt` carries its
/// images and command, `ToolEnd` its images, an older image comes as metadata only, and the
/// `image_bytes` host call; 17: `Answered`, the agent's word that request `id` was answered, and by
/// whom; 18: `Woken` says what woke the turn; 19: a job's status carries the `call` that started it
/// and a subagent's `result_line`; 20: `Thought` says how long replayed thinking took; 21: a hello says
/// its `role` (`Control` or `Observe`) and whether it `attend`s, `Demoted` says a connection lost
/// control to another, and `Role` tells a connection which it is); 22: a gateway sign-in runs on the agent's
/// host and its steps are pushed (`GATEWAY_LOGIN` answers at once, `GATEWAY_LOGIN_INPUT` and
/// `GATEWAY_LOGIN_CANCEL` answer its prompts, `gateway_login_step` carries a step), `CHATGPT_START` and
/// `MCP_LOGIN_START` answer the id the host minted for the sign-in, and `MCP_SERVERS` lists found servers
/// as rows that `MCP_ADD` names by index (`NewEntry::Found`), so their tokens stay on the host; 23: a hello
/// may say `host_only`, a connection to a host process (`mu host --stdio`) that answers host calls and pushes
/// the values they produce, with no session, no catch-up and no events; 24: a hello may say how much `history`
/// it wants: `None` for a client that only follows what the agent is doing (it is sent the agent's state and the
/// events that change it, no prose, no tool output and no stored conversation), `Recent(bytes)` for the previous
/// turn and up to that many bytes of the stored conversation before the turn in progress, with `Earlier` saying
/// where the rest is; 25: `history_page`, the host call that reads stored history by page; 26: `Command::ReloadContext`,
/// the `context_trust`, `context_untrust` and `context_list` host calls, and the refused `@`-imports in `startup` and `set_cwd`;
/// 27: a hello says its `min_wire`, the oldest wire it speaks, and the two ends settle on the highest wire both speak;
/// 28: an ask option may carry an `artifact` (an image or document kept as a blob on the agent's host, which a client
/// asks for with `image_bytes`, or a link); a client that cannot show one ignores it.
/// 29: `tail_read` replies include `context`, the latest assistant input tokens in the delta, including caches.
/// 30: `StatusSnapshot` carries the session's GitHub `repo` and its linked PRs (`pr_links`).
/// 31: connection records in `Role` and live session rows may include their handshake `client_id`.
/// 32: `usage` returns profile statistics (including unpriced replies) and subscription limits.
/// 33: `Message` and `Receipt` acknowledge ordered user input across reconnects to a running agent.
/// 34: `session_move` on standalone host streams.
/// 35: `Command::ReloadConfig` (`/reload`).
/// 36: `ApprovalRequest::secret` and `ApprovalDecision::Allow::secret` for one-time command secrets.
/// 37: host calls `dependencies`, `dependency_plan`, `dependency_run` and `dependency_cancel`, and the pushed `dependency_step`.
/// 38: interactive clients share sessions (including terminal-hosted sessions); opt-in `session_snapshot` pages.
/// 39: opt-in `history_checkpoint` for a desktop connection that retained stored history across reconnects.
/// 40: `SubagentStatus` has no `changes` or `progress`, `AgentEvent::ChildEntry` and the `result_diff` and `result_apply` host calls are gone (remote workers are retired); an old peer's fields are ignored.
/// 41: `present` carries snapshot metadata in `details.muPresent`; clients fetch blobs with `image_bytes`.
/// 42: `Timing` events, timed session snapshots and opt-in `timings` on `history_page`.
/// 43: `permissions_*` host calls read and edit the profile defaults, rules and stored project grants.
/// 44: `agent_defaults`, `set_agent_default`, `mcp_inspect`, `mcp_edit` and `set_memory_config` host calls;
/// `memory/files` accepts a host directory.
/// 45: the full session archive, typed mobile launch options, rewind snapshots and mobile queue take-back.
/// 47: the `remotes`, `remote_set`, `remote_remove` and `remote_check` host calls.
/// 48: the `github_status`, `github_prs`, `github_pr`, `github_pr_diff` and `github_write` host calls, and the
/// `diagnostics` and `config_inspect` host calls; 49: the `github_check_log`, `github_viewed` and `github_stack`
/// host calls, `cursor` and `next_cursor` on `github_prs`, `scope` on `github_pr_diff`, more `github_write` actions
/// and its `partial` reply.
/// 50: the `github_pr_summaries` host call.
/// 51: `pasted` on a user input, the byte ranges the host may move to a file.
/// 52: deferred tool results on snapshots and compact `history_page` requests.
/// 53: the `session_list` and `session_action` host calls (`lifecycle`).
/// 54: optional post-hello wire stream codec (`codec: "deflate-v1"`) combining structural compact framing and
/// continuous RFC 7692 raw deflate with a shared preset dictionary.
/// 55: usage lines; persistent thinking capability on status, `role_table` and `model_rows`;
/// local handoff; `Withdraw` and `Withdrawn`; request milestones and `RestartRequest`.
/// 56: `model_rows` includes session picker exclusions; `set_model_excluded` edits one ID.
/// 57: host onboarding readiness, first model default and runtime import previews.
/// 58: `SetContextLimit` for the active model in one session.
/// 59: `ToolStored` events name the session entry of each tool result, and a hello may set `deferred_tools` so the
/// stored part of its catch-up carries ordinary tool results as deferred stubs.
/// 60: `usage` accepts `limits_only` to skip session statistics.
/// 61: `WireCommand::Presence`, a controlling client's focus pulse (`true`) or blur (`false`).
///
/// Policy: `WIRE` goes up on every additive change, so a capability is told by the number; `MIN_WIRE` goes up only
/// for a change an older peer cannot ignore (a removed or renamed field, command or event, or a changed meaning).
pub const WIRE: u32 = 61;

/// The first wire that carries `WireCommand::Presence`; a client sends none below it.
pub const PRESENCE_WIRE: u32 = 61;

pub const CONTEXT_LIMIT_WIRE: u32 = 58;
/// First wire that sends `AgentEvent::ToolStored` and honours `ClientLine::Hello.deferred_tools`.
pub const STORED_TOOLS_WIRE: u32 = 59;

pub const HANDOFF_WIRE: u32 = 55;
pub const REQUEST_WIRE: u32 = 55;

/// First wire that supports post-hello stream codec negotiation (`ClientLine::Hello.codec`).
pub const CODEC_WIRE: u32 = 54;

/// Streaming compact-frame + RFC 7692 raw-deflate codec name negotiated in `Hello`.
pub const CODEC_V1: &str = "deflate-v1";

/// Negotiates the post-hello stream codec for a connection settled at `wire`.
/// Returns `None` (plain JSON lines) when `wire < CODEC_WIRE` or the peer did not offer a known codec.
pub fn negotiate_codec(wire: u32, requested: Option<&str>) -> Option<String> {
    (wire >= CODEC_WIRE && requested == Some(CODEC_V1)).then(|| CODEC_V1.to_owned())
}

/// Removes any `codec` field from a JSON `ClientLine::Hello` so a line-framed tunnel stays plain NDJSON
/// (the outer connection already compresses the tunnel frames).
pub fn strip_hello_codec(line: String) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&line) else {
        return line;
    };
    if let Some(hello) = v.get_mut("hello").and_then(serde_json::Value::as_object_mut)
        && hello.remove("codec").is_some()
    {
        return v.to_string();
    }
    line
}

/// Whether a client wire line may carry a secret (credential, OAuth redirect, or unlock key)
/// that must bypass reusable buffers and deflate compression history.
pub fn is_sensitive_client_line(line: &ClientLine) -> bool {
    match line {
        ClientLine::Command(WireCommand::Approval {
            decision: ApprovalDecision::Allow { secret: Some(_), .. },
            ..
        }) => true,
        ClientLine::Host { call, .. } => matches!(
            call.as_str(),
            "state_unlock"
                | "save_key"
                | "check_key"
                | "custom_save"
                | "custom_probe"
                | "gateway_login_input"
                | "chatgpt_paste"
                | "mcp_login_paste"
                | "mcp_add"
                | "mcp_edit"
        ),
        _ => false,
    }
}

pub const DEFERRED_TOOLS_WIRE: u32 = 52;

pub const TIMING_WIRE: u32 = 42;
/// The first wire that reads `AgentEvent::UsageLine` inside a page of events.
pub const USAGE_WIRE: u32 = 55;

pub const HISTORY_CHECKPOINT_WIRE: u32 = 39;
pub const HISTORY_CHECKPOINT: &str = "history_checkpoint";

pub const SNAPSHOT_WIRE: u32 = 38;
pub const SNAPSHOT_PAGE: &str = "session_snapshot";

/// One point-in-time slice, oldest block first. A block keeps a call and its result on the same page.
#[derive(Serialize, Deserialize)]
pub struct SnapshotPage {
    pub blocks: Vec<Vec<AgentEvent>>,
    pub earlier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// The first wire that supports `ClientLine::Message` and `AgentLine::Receipt` on agent connections.
pub const RECEIPT_WIRE: u32 = 33;

/// The oldest wire this build still speaks (see `WIRE`).
pub const MIN_WIRE: u32 = 26;

/// Two ends whose wire ranges do not overlap: which one is behind, and what each speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireMismatch {
    pub agent: (u32, u32),
    pub client: (u32, u32),
}

impl WireMismatch {
    /// The agent's newest wire is older than the client's oldest.
    pub fn agent_behind(&self) -> bool {
        self.agent.1 < self.client.0
    }
}

impl std::fmt::Display for WireMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let range = |(min, max): (u32, u32)| if min == max { min.to_string() } else { format!("{min}..={max}") };
        let fix = if self.agent_behind() {
            "the agent is behind: update mu on the remote"
        } else {
            "this client is behind: update this mu"
        };
        write!(f, "the agent speaks wire {}, the client wire {}: {fix}", range(self.agent), range(self.client))
    }
}

/// The wire two ends talk: the highest both speak.
pub fn negotiate_wire(agent_min: u32, agent_max: u32, client_min: u32, client_max: u32) -> Result<u32, WireMismatch> {
    let top = agent_max.min(client_max);
    if agent_min.max(client_min) <= top {
        Ok(top)
    } else {
        Err(WireMismatch { agent: (agent_min, agent_max), client: (client_min, client_max) })
    }
}

/// The range a hello speaks: a peer that does not say its `min_wire` speaks `wire` only.
pub fn hello_range(wire: u32, min_wire: Option<u32>) -> (u32, u32) {
    (min_wire.map_or(wire, |m| m.min(wire)), wire)
}

/// How much of the conversation a connection is sent: the catch-up and the live events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum History {
    /// All of it (what a client that does not say gets).
    #[default]
    All,
    /// None: the agent's state and the events that change it, for a client that only follows the agent.
    None,
    /// The tail of it: the previous turn and up to this many bytes of earlier stored conversation (whole turns), then
    /// the turn in progress. `Earlier { before }` is sent first when there is more, for `history_page` to read.
    Recent(usize),
}

/// Front end to agent.
#[derive(Serialize, Deserialize)]
pub enum WireCommand {
    Command(Command),
    Answer {
        id: u64,
        answers: Option<Vec<Answer>>,
    },
    Approval {
        id: u64,
        decision: ApprovalDecision,
    },
    WebSetupDone {
        id: u64,
        ready: bool,
    },
    Decided {
        id: u64,
        choice: ActionChoice,
    },
    /// The size a pseudo-terminal call is waiting for.
    PtySize {
        id: u64,
        cols: u16,
        rows: u16,
    },
    PtyInput {
        id: u64,
        input: PtyInput,
    },
    /// The client dropped the reply handle of request `id`: the agent drops its own, with the effect a
    /// dropped handle has in one process (a denial, a cancelled question, a tool that falls back).
    Dropped {
        id: u64,
    },
    /// The user is at the client (`true`) or left it (`false`). Only a controlling connection's counts.
    Presence(bool),
}

impl WireCommand {
    /// Any connection may answer a request (first answer wins). Other commands require `Control`.
    pub fn answers_a_request(&self) -> bool {
        matches!(self, Self::Answer { .. } | Self::Approval { .. } | Self::Decided { .. } | Self::WebSetupDone { .. })
    }
}

/// Agent to front end.
#[derive(Serialize, Deserialize)]
pub enum WireEvent {
    /// Any `AgentEvent` that carries no reply handle.
    Event(AgentEvent),
    Ask {
        id: u64,
        questions: Vec<AskQuestion>,
    },
    Approve {
        id: u64,
        request: ApprovalRequest,
    },
    WebSetup {
        id: u64,
    },
    Review {
        id: u64,
        request: ReviewRequest,
    },
    /// A bash call wants a terminal; `tool` is its call id.
    PtyOpen {
        id: u64,
        tool: String,
    },
    /// Everything the client missed has been sent: from here on events are live. Until it arrives the
    /// client does not ring the bell or notify for what it is shown.
    CaughtUp,
    /// The request ids the agent still waits on, sent in a catch-up before those requests: a dialog
    /// the client shows for any other id was answered elsewhere and is closed.
    Pending {
        ids: Vec<u64>,
    },
    /// The agent took the first answer to request `id`, from the client on `host`: a client that still
    /// shows the request closes it, and every client prints the line.
    Answered {
        id: u64,
        approval: bool,
        summary: String,
        host: String,
        answer: String,
    },
    /// Another client took the session, or the agent ended the connection: the client prints the
    /// reason and exits.
    Detached {
        reason: String,
    },
    /// Another connection took control (on `host`, since `since`): this connection only watches now.
    Demoted {
        host: String,
        since: i64,
    },
}

/// Interactive connections share the command queue. Observers can answer requests but not issue commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Observe,
    #[default]
    Control,
}

/// A hello that says nothing about attending attends (what a client did before the field existed).
fn attends() -> bool {
    true
}

/// The lines a client sends, over the one stream that also carries the host requests.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClientLine {
    Hello {
        wire: u32,
        /// The oldest wire the client speaks (absent: `wire` only).
        #[serde(default)]
        min_wire: Option<u32>,
        version: String,
        /// The connection follows a lost one: it must not take the session from another client.
        #[serde(default)]
        reconnect: bool,
        /// The client's host name, shown to whoever else wants the session.
        #[serde(default)]
        host: String,
        /// Stands for one client across its connections: a lost connection's successor is not "another".
        #[serde(default)]
        client: String,
        /// Legacy exclusive agents only. Shared agents never displace another client.
        #[serde(default)]
        take: bool,
        /// `Control` acts on the session; `Observe` watches and answers requests.
        #[serde(default)]
        role: Role,
        /// Whether this connection notifies its user itself: while one attends, the agent does not.
        #[serde(default = "attends")]
        attend: bool,
        /// The connection is to a host process, not an agent: it asks host calls and nothing else. An
        /// agent refuses a hello that says so, and a host process refuses one that does not.
        #[serde(default)]
        host_only: bool,
        /// How much conversation the connection is sent.
        #[serde(default)]
        history: History,
        /// Request a transcript snapshot instead of event history. Older agents use `history`.
        #[serde(default)]
        snapshot: bool,
        /// Opt in to retaining `Recent` history. Empty on the first attempt; otherwise the token from a
        /// completed catch-up. Older agents ignore this and send the usual history.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        history_checkpoint: Option<String>,
        /// The stored history of the catch-up (`history`) comes with ordinary tool results as deferred stubs
        /// (`compact_tools`, the token being the result's session entry). Live events are not compacted.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        deferred_tools: bool,
        /// Optional post-hello wire stream codec (`CODEC_V1`). Older peers ignore this and stay on JSON lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec: Option<String>,
    },
    Command(WireCommand),
    /// Ordered user input (`Prompt`, `FollowUp`, `Steer`, or `Interrupt`). The hello's nonempty `client`
    /// identifies the sequence across connections to the running agent.
    Message {
        id: u64,
        command: Command,
    },
    /// A request for host state; answered by an `AgentLine::HostReply` with the same id.
    Host {
        id: u64,
        call: String,
        args: serde_json::Value,
    },
    /// Leave the agent running and close the connection.
    Detach,
    /// Opens a line-framed tunnel to the agent of `session` that runs on the same host (a session taken
    /// over from a `-p` run): what the client sends as `TunnelLine` goes to that agent's socket (with any
    /// hello codec stripped so the tunnel stays line-framed), and what the agent writes comes back as
    /// `AgentLine::TunnelLine`. The tunnel's lines do not enter the turn log.
    TunnelOpen {
        id: u64,
        session: String,
    },
    TunnelLine {
        id: u64,
        line: String,
    },
    TunnelClose {
        id: u64,
    },
}

/// The lines the agent sends.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::large_enum_variant)] // one value per line on the wire, never stored
pub enum AgentLine {
    Hello {
        /// The wire the agent will speak on this connection.
        wire: u32,
        /// The oldest wire the agent speaks (absent: `wire` only).
        #[serde(default)]
        min_wire: Option<u32>,
        version: String,
        /// What the client needs to know about the host (`HostInfo`, in the UI crate's terms).
        host: serde_json::Value,
        /// Negotiated post-hello wire stream codec (`CODEC_V1`); absent means plain JSON lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        codec: Option<String>,
    },
    Event(WireEvent),
    /// Whether the running agent enqueued this message or already accepted its ID.
    Receipt {
        id: u64,
        accepted: bool,
    },
    /// Another client has the session, since `since` (unix seconds): the agent closes the connection
    /// after this line. A hello with `take` takes the session.
    Busy {
        host: String,
        since: i64,
    },
    HostReply {
        id: u64,
        result: Result<serde_json::Value, String>,
    },
    Pushed {
        name: String,
        data: serde_json::Value,
    },
    TunnelLine {
        id: u64,
        line: String,
    },
    /// The tunnel ended, from the other end or because it could not be opened (`error`).
    TunnelClose {
        id: u64,
        error: Option<String>,
    },
    /// The agent refuses the connection (no wire in common) and closes it.
    Error(String),
}

/// Whether a connection that follows the agent only (`History::None`) is sent this event: the requests that wait,
/// the turn's start and end, the state a client keeps (status, jobs, queue, todo, mode, thinking, directory),
/// what woke a turn, errors and the end of the agent. Prose, thinking, tool calls and their output are not.
pub fn follows(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::Ask { .. }
            | AgentEvent::Approve { .. }
            | AgentEvent::WebSetup { .. }
            | AgentEvent::Review { .. }
            | AgentEvent::Answered { .. }
            | AgentEvent::Role { .. }
            | AgentEvent::TurnStart
            | AgentEvent::TurnEnd { .. }
            | AgentEvent::TurnFailed
            | AgentEvent::Woken { .. }
            | AgentEvent::Status(_)
            | AgentEvent::Jobs(_)
            | AgentEvent::Queue(_)
            | AgentEvent::Todo(_)
            | AgentEvent::PermissionMode(_)
            | AgentEvent::ThinkingLevel(_)
            | AgentEvent::Cwd(_)
            | AgentEvent::Error(_)
            | AgentEvent::Exit
    )
}

pub fn to_line<T: Serialize>(v: &T) -> String {
    // The types are plain data with string keys: serialising them cannot fail.
    serde_json::to_string(v).unwrap_or_default()
}

/// A wire event as the agent's line for it.
pub fn event_line(w: WireEvent) -> String {
    to_line(&AgentLine::Event(w))
}

pub fn from_line<T: DeserializeOwned>(line: &str) -> Result<T, serde_json::Error> {
    serde_json::from_str(line)
}

/// A line of a newer peer: a variant (at any depth) this build lacks. Unknown fields are ignored by serde already.
pub enum Decoded<T> {
    Line(T),
    Unknown,
    Malformed(serde_json::Error),
}

pub fn decode_line<T: DeserializeOwned>(v: serde_json::Value) -> Decoded<T> {
    match serde_json::from_value(v) {
        Ok(l) => Decoded::Line(l),
        Err(e) if e.to_string().starts_with("unknown variant") => Decoded::Unknown,
        Err(e) => Decoded::Malformed(e),
    }
}

/// What happens to the images a prompt, a queued input or a tool result carries as they cross the wire.
struct Carry<'a> {
    /// The blob store the images are read from or kept in.
    home: &'a Home,
    keep: bool,
}

impl<'a> Carry<'a> {
    /// Sending: an image crosses with its bytes inline, since a blob reference names a file on the
    /// machine that attached it.
    fn inline(home: &'a Home) -> Self {
        Self { home, keep: false }
    }

    /// Receiving: inline images go into the receiver's own blob store.
    fn keep(home: &'a Home) -> Self {
        Self { home, keep: true }
    }

    fn image(&self, img: &mut Image) {
        if self.keep {
            *img = image::externalize_in(self.home, std::mem::take(img));
        } else if let Some(data) = image::resolve_in(self.home, &img.data) {
            img.data = data;
        }
    }

    fn input(&self, input: &mut UserInput) {
        input.images.iter_mut().for_each(|i| self.image(i));
    }

    fn inputs(&self, inputs: &mut [UserInput]) {
        inputs.iter_mut().for_each(|i| self.input(i));
    }
}

fn command_inputs(c: &mut Command, carry: &Carry) {
    if let Command::Prompt(i) | Command::Steer(i) | Command::Interrupt(i) | Command::FollowUp(i) = c {
        carry.input(i);
    }
}

fn event_inputs(e: &mut AgentEvent, carry: &Carry) {
    match e {
        AgentEvent::Queue(QueueState { steer, follow_up }) => {
            carry.inputs(steer);
            carry.inputs(follow_up);
        }
        AgentEvent::QueuePopped(i) => carry.input(i),
        AgentEvent::QueuedDropped(v) => carry.inputs(v),
        AgentEvent::UserPrompt { images, .. } => images.iter_mut().for_each(|i| carry.image(i)),
        AgentEvent::ToolEnd { output, .. } => output.images.iter_mut().for_each(|i| carry.image(i)),
        _ => {}
    }
}

/// How many bytes of wire lines these events come to, close enough to budget a page of history by.
pub fn events_size(events: &[AgentEvent]) -> usize {
    events.iter().map(|e| serde_json::to_string(e).map_or(0, |s| s.len() + 16)).sum()
}

/// Charge for visible conversation, with a smaller charge for folded work and a bound on disk reads.
pub fn conversation_size(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .map(|event| match event {
            AgentEvent::Text(text) | AgentEvent::UserPrompt { text, .. } => text.len().max(1024),
            AgentEvent::ToolEnd { output, .. } => 64 + output.text.len() / 256,
            AgentEvent::BlockEnd => 0,
            _ => 32 + events_size(std::slice::from_ref(event)) / 8,
        })
        .sum()
}

pub fn deferred_tool(output: &crate::tool::ToolOutput) -> Option<&str> {
    output.details.as_ref()?.get("muDeferred")?.as_str()
}

/// What `compact_tools` leaves of the result of tool `name`: its facts without the body. `None` for a result it keeps
/// whole (presentations, charts and answers are conversation content; a todo list lives in its details, an image
/// in its pictures, which a stub does not carry, and a background launch is replaced in place by its job's card).
pub fn tool_stub(name: &str, output: &crate::tool::ToolOutput) -> Option<crate::tool::ToolOutput> {
    use crate::tool::{ToolMeta, ToolOutput};
    if matches!(name, "present" | "chart" | "ask" | "todo") || !output.images.is_empty() {
        return None;
    }
    if matches!(&output.meta, Some(ToolMeta::Bash(meta)) if name == "bash" && meta.background.is_some()) {
        return None;
    }
    if output.text.is_empty() && output.display.is_none() {
        return None;
    }
    // An old background launch note is not output, and a client needs its text to know the job.
    if name == "bash"
        && output.meta.is_none()
        && !output.is_error
        && output.text.len() <= 1024
        && output.text.trim_start().starts_with("Started background job ")
    {
        return None;
    }
    let mut stub = ToolOutput::ok("");
    stub.is_error = output.is_error;
    stub.meta = output.meta.clone();
    if let Some(ToolMeta::Bash(meta)) = &mut stub.meta {
        meta.output_end = 0;
    }
    keep_text_facts(name, &output.text, &mut stub);
    Some(stub)
}

/// Keep the facts used by folded rows (`tool_stub`).
pub fn compact_tools(events: &mut [AgentEvent], mut store: impl FnMut(&str, crate::tool::ToolOutput) -> String) {
    let mut deferred = std::collections::HashSet::new();
    for event in events.iter_mut() {
        let AgentEvent::ToolEnd { id, name, output } = event else { continue };
        let Some(stub) = tool_stub(name, output) else { continue };
        let token = store(id, std::mem::replace(output, stub));
        output.details = Some(serde_json::json!({"muDeferred": token}));
        deferred.insert(id.clone());
    }
    for event in events {
        if let AgentEvent::ToolOutput { id, chunk } = event
            && deferred.contains(id)
        {
            chunk.clear();
        }
    }
}

/// `compact_tools` for the results of the events of `messages` (`ids` holds their session entries): each stub's
/// token is its result's entry. Call ids may repeat, so results pair in message order; one without an entry stays whole.
pub fn compact_stored_tools(events: &mut [AgentEvent], messages: &[crate::message::Message], ids: &[String]) {
    let entries = messages.iter().zip(ids).filter(|(m, _)| matches!(m, crate::message::Message::ToolResult { .. }));
    let ends = events.iter_mut().filter(|e| matches!(e, AgentEvent::ToolEnd { .. }));
    for (event, (_, entry)) in ends.zip(entries) {
        if !entry.is_empty() {
            compact_tools(std::slice::from_mut(event), |_, _| entry.clone());
        }
    }
}

/// What a client reads from the text of a result stored without metadata, kept on its stub.
fn keep_text_facts(name: &str, text: &str, stub: &mut crate::tool::ToolOutput) {
    use crate::tool::{ReviewMeta, SearchMeta, ToolMeta};
    let count = |what: &str, n| Some(ToolMeta::Search(SearchMeta { what: what.into(), n }));
    // An image read's note is its facts, not a body.
    let image = name == "read" && text.starts_with("Image: ") && !text.contains('\n') && text.len() <= 1024;
    if image && !matches!(&stub.meta, Some(ToolMeta::File(f)) if f.image.is_some()) {
        stub.text = text.to_string();
        return;
    }
    // A read's first line is its header.
    let lines = || text.lines().count().saturating_sub(1);
    match (name, &mut stub.meta) {
        ("review", meta @ None) => {
            *meta = Some(ToolMeta::Review(ReviewMeta { needs_fixes: text.starts_with("## Review: NEEDS FIXES") }));
        }
        ("grep", meta @ None) => *meta = count("matches", text.lines().count()),
        ("glob", meta @ None) => *meta = count("files", text.lines().count()),
        ("read", meta @ None) => {
            *meta = Some(ToolMeta::File(crate::tool::FileMeta { lines: Some(lines()), ..Default::default() }));
        }
        ("read", Some(ToolMeta::File(f))) if f.image.is_none() => {
            f.lines.get_or_insert_with(lines);
        }
        _ => {}
    }
}

/// Catch-up history: an older prompt's and result's images go as metadata only (their type and
/// size). A client that shows one asks for its bytes.
pub fn without_image_data(e: &mut AgentEvent) {
    let thin = |images: &mut Vec<Image>| *images = images.iter().map(image::metadata).collect();
    match e {
        AgentEvent::UserPrompt { images, .. } => thin(images),
        AgentEvent::ToolEnd { output, .. } => thin(&mut output.images),
        _ => {}
    }
}

enum Parked {
    Ask(oneshot::Sender<Option<Vec<Answer>>>),
    Approve(oneshot::Sender<ApprovalDecision>),
    WebSetup(oneshot::Sender<bool>),
    Review(oneshot::Sender<ActionChoice>),
    Pty { tool: String, input: mpsc::UnboundedSender<PtyInput>, reply: Option<oneshot::Sender<(u16, u16)>> },
}

impl Parked {
    /// Whether the agent stopped waiting. A terminal goes when its tool ends instead.
    fn is_canceled(&self) -> bool {
        match self {
            Self::Ask(tx) => tx.is_closed(),
            Self::Approve(tx) => tx.is_closed(),
            Self::WebSetup(tx) => tx.is_closed(),
            Self::Review(tx) => tx.is_closed(),
            Self::Pty { .. } => false,
        }
    }
}

/// The agent's side: turns events into wire events, keeping each reply handle by id until the reply
/// command arrives.
#[derive(Default)]
pub struct AgentAdapter {
    parked: HashMap<u64, Parked>,
    next: u64,
}

impl AgentAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests that still wait for an answer.
    pub fn parked(&self) -> usize {
        self.parked.len()
    }

    pub fn is_parked(&self, id: u64) -> bool {
        self.parked.contains_key(&id)
    }

    /// Whether the agent stopped waiting for `id`, which `poll_canceled` has yet to remove.
    pub fn is_canceled(&self, id: u64) -> bool {
        self.parked.get(&id).is_some_and(Parked::is_canceled)
    }

    /// Ready once it has removed a request the agent stopped waiting for.
    pub fn poll_canceled(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let before = self.parked.len();
        self.parked.retain(|_, p| match p {
            Parked::Ask(tx) => tx.poll_closed(cx).is_pending(),
            Parked::Approve(tx) => tx.poll_closed(cx).is_pending(),
            Parked::WebSetup(tx) => tx.poll_closed(cx).is_pending(),
            Parked::Review(tx) => tx.poll_closed(cx).is_pending(),
            Parked::Pty { .. } => true,
        });
        if self.parked.len() < before { Poll::Ready(()) } else { Poll::Pending }
    }

    fn park(&mut self, p: Parked) -> u64 {
        self.next += 1;
        self.parked.insert(self.next, p);
        self.next
    }

    pub fn event(&mut self, ev: AgentEvent) -> WireEvent {
        match ev {
            AgentEvent::Ask { questions, reply } => WireEvent::Ask { id: self.park(Parked::Ask(reply)), questions },
            AgentEvent::Approve { request, reply } => {
                WireEvent::Approve { id: self.park(Parked::Approve(reply)), request }
            }
            AgentEvent::WebSetup { reply } => WireEvent::WebSetup { id: self.park(Parked::WebSetup(reply)) },
            AgentEvent::Review { request, reply } => {
                WireEvent::Review { id: self.park(Parked::Review(reply)), request }
            }
            AgentEvent::PtyOpen { id: tool, input, reply } => {
                let id = self.park(Parked::Pty { tool: tool.clone(), input, reply: Some(reply) });
                WireEvent::PtyOpen { id, tool }
            }
            mut ev => {
                if let AgentEvent::ToolEnd { id, output, .. } = &mut ev {
                    self.parked.retain(|_, p| !matches!(p, Parked::Pty { tool, .. } if tool == id));
                    // `FileChange` holds full before/after file contents for in-process ACP diffs; no wire client reads it.
                    output.changes.clear();
                }
                event_inputs(&mut ev, &Carry::inline(&Home::from_env()));
                WireEvent::Event(ev)
            }
        }
    }

    /// Completes the handle a reply names; returns the command a `WireCommand::Command` carries.
    pub fn command(&mut self, c: WireCommand) -> Option<Command> {
        match c {
            WireCommand::Command(mut c) => {
                command_inputs(&mut c, &Carry::keep(&Home::from_env()));
                return Some(c);
            }
            WireCommand::Answer { id, answers } => {
                if let Some(Parked::Ask(tx)) = self.take(id, |p| matches!(p, Parked::Ask(_))) {
                    let _ = tx.send(answers);
                }
            }
            WireCommand::Approval { id, decision } => {
                if let Some(Parked::Approve(tx)) = self.take(id, |p| matches!(p, Parked::Approve(_))) {
                    let _ = tx.send(decision);
                }
            }
            WireCommand::WebSetupDone { id, ready } => {
                if let Some(Parked::WebSetup(tx)) = self.take(id, |p| matches!(p, Parked::WebSetup(_))) {
                    let _ = tx.send(ready);
                }
            }
            WireCommand::Decided { id, choice } => {
                if let Some(Parked::Review(tx)) = self.take(id, |p| matches!(p, Parked::Review(_))) {
                    let _ = tx.send(choice);
                }
            }
            WireCommand::PtySize { id, cols, rows } => {
                if let Some(Parked::Pty { reply, input, .. }) = self.parked.get_mut(&id) {
                    match reply.take() {
                        Some(tx) => {
                            let _ = tx.send((cols, rows));
                        }
                        None => {
                            let _ = input.send(PtyInput::Resize { cols, rows });
                        }
                    }
                }
            }
            WireCommand::PtyInput { id, input } => {
                if let Some(Parked::Pty { input: tx, .. }) = self.parked.get(&id) {
                    let _ = tx.send(input);
                }
            }
            WireCommand::Dropped { id } => {
                if !self.is_canceled(id) {
                    self.parked.remove(&id);
                }
            }
            WireCommand::Presence(active) => return Some(Command::Presence(active)),
        }
        None
    }

    /// A canceled request stays for `poll_canceled`, so a late answer cannot hide that it went.
    fn take(&mut self, id: u64, want: fn(&Parked) -> bool) -> Option<Parked> {
        if self.parked.get(&id).is_some_and(|p| want(p) && !p.is_canceled()) { self.parked.remove(&id) } else { None }
    }
}

#[allow(clippy::large_enum_variant)] // passed straight on, never stored
pub enum Incoming {
    Event(AgentEvent),
    CaughtUp,
    Detached(String),
    /// This connection lost control to the client on the host named (since its time).
    Demoted(crate::live::ClientInfo),
    /// Nothing to show: a request the client already shows, or the list of pending ones.
    Skip,
}

/// The front end's side: turns wire events back into events with fresh local reply handles, whose
/// answers go out as reply commands.
///
/// Needs a Tokio runtime: each reply handle gets a task that waits for it.
pub struct ClientAdapter {
    out: mpsc::UnboundedSender<WireCommand>,
    /// The requests shown and not yet answered, by id: the task that waits for each reply handle.
    live: Arc<Mutex<HashMap<u64, tokio::task::AbortHandle>>>,
    /// Whose blob store the images that cross go from and to.
    home: Home,
}

impl ClientAdapter {
    /// An adapter for the process's own profile.
    pub fn new(out: mpsc::UnboundedSender<WireCommand>) -> Self {
        Self::with_home(out, Home::from_env())
    }

    /// An adapter whose images are kept in `home`'s profile's blob store.
    pub fn with_home(out: mpsc::UnboundedSender<WireCommand>, home: Home) -> Self {
        Self { out, live: Arc::default(), home }
    }

    pub fn command(&self, mut c: Command) -> WireCommand {
        if let Command::Presence(active) = c {
            return WireCommand::Presence(active);
        }
        command_inputs(&mut c, &Carry::inline(&self.home));
        WireCommand::Command(c)
    }

    /// Waits for the local reply handle; a handle dropped unanswered is reported so the agent drops its own.
    fn relay<T: Send + 'static>(&self, id: u64, rx: oneshot::Receiver<T>, reply: fn(u64, T) -> WireCommand) {
        let out = self.out.clone();
        let live = self.live.clone();
        let task = tokio::spawn(async move {
            let command = match rx.await {
                Ok(v) => reply(id, v),
                Err(_) => WireCommand::Dropped { id },
            };
            if let Ok(mut l) = live.lock() {
                l.remove(&id);
            }
            let _ = out.send(command);
        });
        if let Ok(mut l) = self.live.lock() {
            l.insert(id, task.abort_handle());
        }
    }

    /// A restarted agent may reuse request ids but cannot have any of the old requests.
    pub fn clear_requests(&self) {
        self.settle(&[]);
    }

    /// The agent's pending ids: a request shown for any other id is forgotten, which closes its
    /// reply handle without telling the agent (it no longer has the request).
    fn settle(&self, pending: &[u64]) {
        if let Ok(mut l) = self.live.lock() {
            l.retain(|id, task| {
                let keep = pending.contains(id);
                if !keep {
                    task.abort();
                }
                keep
            });
        }
    }

    /// The request was answered elsewhere: its reply handle closes, which closes its dialog.
    fn forget(&self, id: u64) {
        if let Ok(mut l) = self.live.lock()
            && let Some(task) = l.remove(&id)
        {
            task.abort();
        }
    }

    fn shown(&self, id: u64) -> bool {
        self.live.lock().is_ok_and(|l| l.contains_key(&id))
    }

    /// What a wire event is to the front end: an event, or one of the two that end or settle a connection.
    pub fn incoming(&self, w: WireEvent) -> Incoming {
        match w {
            WireEvent::CaughtUp => Incoming::CaughtUp,
            WireEvent::Detached { reason } => Incoming::Detached(reason),
            WireEvent::Demoted { host, since } => {
                Incoming::Demoted(crate::live::ClientInfo { host, since, client_id: None, observer: false })
            }
            WireEvent::Pending { ids } => {
                self.settle(&ids);
                Incoming::Skip
            }
            WireEvent::Ask { id, .. }
            | WireEvent::Approve { id, .. }
            | WireEvent::WebSetup { id }
            | WireEvent::Review { id, .. }
            | WireEvent::PtyOpen { id, .. }
                if self.shown(id) =>
            {
                Incoming::Skip
            }
            w => Incoming::Event(self.event(w)),
        }
    }

    /// The event a wire event stands for. `CaughtUp` and `Detached` are not events (see `incoming`):
    /// they come out as an empty notice.
    pub fn event(&self, w: WireEvent) -> AgentEvent {
        match w {
            WireEvent::CaughtUp
            | WireEvent::Detached { .. }
            | WireEvent::Pending { .. }
            | WireEvent::Demoted { .. } => AgentEvent::Notice(String::new()),
            WireEvent::Answered { id, approval, summary, host, answer } => {
                self.forget(id);
                AgentEvent::Answered { approval, summary, host, answer }
            }
            WireEvent::Event(mut ev) => {
                event_inputs(&mut ev, &Carry::keep(&self.home));
                ev
            }
            WireEvent::Ask { id, questions } => {
                let (reply, rx) = oneshot::channel();
                self.relay(id, rx, |id, answers| WireCommand::Answer { id, answers });
                AgentEvent::Ask { questions, reply }
            }
            WireEvent::Approve { id, request } => {
                let (reply, rx) = oneshot::channel();
                self.relay(id, rx, |id, decision| WireCommand::Approval { id, decision });
                AgentEvent::Approve { request, reply }
            }
            WireEvent::WebSetup { id } => {
                let (reply, rx) = oneshot::channel();
                self.relay(id, rx, |id, ready| WireCommand::WebSetupDone { id, ready });
                AgentEvent::WebSetup { reply }
            }
            WireEvent::Review { id, request } => {
                let (reply, rx) = oneshot::channel();
                self.relay(id, rx, |id, choice| WireCommand::Decided { id, choice });
                AgentEvent::Review { request, reply }
            }
            WireEvent::PtyOpen { id, tool } => {
                let (reply, rx) = oneshot::channel();
                self.relay(id, rx, |id, (cols, rows)| WireCommand::PtySize { id, cols, rows });
                let (input, mut keys) = mpsc::unbounded_channel();
                let out = self.out.clone();
                tokio::spawn(async move {
                    while let Some(input) = keys.recv().await {
                        if out.send(WireCommand::PtyInput { id, input }).is_err() {
                            break;
                        }
                    }
                });
                AgentEvent::PtyOpen { id: tool, input, reply }
            }
        }
    }
}

/// Whether `MU_WIRE_LOOPBACK=1`: the ordinary one-process mu sends every command and event through
/// this module's lines, so day-to-day use and the UI tests exercise the wire types.
pub fn loopback_on() -> bool {
    std::env::var_os("MU_WIRE_LOOPBACK").is_some_and(|v| v == "1")
}

/// A command as the agent receives it from a client.
pub fn roundtrip_command(c: Command) -> Command {
    let (tx, _rx) = mpsc::unbounded_channel();
    let line = to_line(&ClientAdapter::new(tx).command(c));
    match from_line::<WireCommand>(&line).ok().and_then(|w| AgentAdapter::new().command(w)) {
        Some(c) => c,
        None => unreachable!("a command line decodes to a command"),
    }
}

/// An event as a client receives it. The five that carry a reply handle and the client-only
/// `ConnectionWire` notice are returned as they are: a handle cannot be rebuilt without a runtime
/// to wait on it (`ClientAdapter` does that), and `ConnectionWire` never crosses the wire.
pub fn roundtrip_event(e: AgentEvent) -> AgentEvent {
    if matches!(
        e,
        AgentEvent::Ask { .. }
            | AgentEvent::Approve { .. }
            | AgentEvent::WebSetup { .. }
            | AgentEvent::Review { .. }
            | AgentEvent::PtyOpen { .. }
            | AgentEvent::ConnectionWire(_)
    ) {
        return e;
    }
    let line = to_line(&AgentAdapter::new().event(e));
    match from_line::<WireEvent>(&line) {
        Ok(WireEvent::Event(mut ev)) => {
            event_inputs(&mut ev, &Carry::keep(&Home::from_env()));
            ev
        }
        _ => unreachable!("an event line decodes to an event"),
    }
}

/// Runs both ends of a wire inside this process and joins them with in-memory lines: the agent's
/// channels in, the channels a front end uses out. Needs a Tokio runtime.
pub fn loopback(
    cmd_tx: mpsc::UnboundedSender<Command>,
    mut ev_rx: mpsc::UnboundedReceiver<AgentEvent>,
) -> (mpsc::UnboundedSender<Command>, mpsc::UnboundedReceiver<AgentEvent>) {
    let (to_agent, mut at_agent) = mpsc::unbounded_channel::<String>();
    let (to_client, mut at_client) = mpsc::unbounded_channel::<String>();
    let (ui_cmd_tx, mut ui_cmd_rx) = mpsc::unbounded_channel::<Command>();
    let (ui_ev_tx, ui_ev_rx) = mpsc::unbounded_channel::<AgentEvent>();

    tokio::spawn(async move {
        let mut adapter = AgentAdapter::new();
        loop {
            tokio::select! {
                ev = ev_rx.recv() => {
                    let Some(ev) = ev else { break };
                    if to_client.send(to_line(&adapter.event(ev))).is_err() {
                        break;
                    }
                }
                line = at_agent.recv() => match line {
                    Some(line) => {
                        if let Some(c) = from_line::<WireCommand>(&line).ok().and_then(|w| adapter.command(w)) {
                            let _ = cmd_tx.send(c);
                        }
                    }
                    None => break,
                },
            }
        }
    });

    tokio::spawn(async move {
        let (replies_tx, mut replies) = mpsc::unbounded_channel();
        let adapter = ClientAdapter::new(replies_tx);
        loop {
            tokio::select! {
                c = ui_cmd_rx.recv() => {
                    let Some(c) = c else { break };
                    if to_agent.send(to_line(&adapter.command(c))).is_err() {
                        break;
                    }
                }
                Some(r) = replies.recv() => {
                    if to_agent.send(to_line(&r)).is_err() {
                        break;
                    }
                }
                line = at_client.recv() => match line {
                    Some(line) => {
                        let ev = match from_line::<WireEvent>(&line) {
                            Ok(w) => adapter.event(w),
                            Err(e) => AgentEvent::Error(format!("wire: unreadable event: {e}")),
                        };
                        if ui_ev_tx.send(ev).is_err() {
                            break;
                        }
                    }
                    None => break,
                },
            }
        }
    });

    (ui_cmd_tx, ui_ev_rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{
        ActionInput, ActionSpec, CacheBreak, CacheStatus, GitInfo, JobKind, ModeAction, ProviderUsage, QuotaWindow,
        RewindPoint, StatusSnapshot, SubagentState, SubagentStatus,
    };
    use crate::message::Image;
    use crate::permissions::{ApprovalScope, PermissionMode};
    use crate::tool::{FileChange, ToolOutput};
    use serde_json::json;
    use std::time::{Duration, SystemTime};

    fn through<T: Serialize + DeserializeOwned>(v: &T) -> T {
        from_line(&to_line(v)).unwrap()
    }

    fn json_of<T: Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).unwrap()
    }

    #[test]
    fn negotiation_takes_the_highest_wire_both_speak() {
        assert_eq!(negotiate_wire(26, 26, 26, 26), Ok(26));
        assert_eq!(negotiate_wire(26, 27, 26, 27), Ok(27));
        assert_eq!(negotiate_wire(26, 27, 26, 26), Ok(26), "an older client");
        assert_eq!(negotiate_wire(26, 26, 26, 28), Ok(26), "an older agent");
        assert_eq!(negotiate_wire(27, 28, 26, 27), Ok(27));
    }

    #[test]
    fn disjoint_ranges_say_who_is_behind() {
        let e = negotiate_wire(26, 27, 29, 30).unwrap_err();
        assert!(e.agent_behind());
        let text = e.to_string();
        assert!(
            text.contains("26..=27") && text.contains("29..=30") && text.contains("update mu on the remote"),
            "{text}"
        );
        let e = negotiate_wire(29, 30, 26, 27).unwrap_err();
        assert!(!e.agent_behind());
        assert!(e.to_string().contains("update this mu"), "{e}");
    }

    #[test]
    fn tool_end_drops_file_changes_on_the_wire() {
        let mut agent = AgentAdapter::new();
        let ev = AgentEvent::ToolEnd {
            id: "e1".into(),
            name: "edit".into(),
            output: ToolOutput {
                text: "Edited a.rs".into(),
                is_error: false,
                display: Some("-old\n+new\n".into()),
                details: None,
                meta: None,
                images: vec![],
                changes: vec![FileChange {
                    path: "/repo/a.rs".into(),
                    old: Some("old\n".repeat(1000)),
                    new: Some("new\n".repeat(1000)),
                }],
            },
        };
        let wire = agent.event(ev);
        let WireEvent::Event(AgentEvent::ToolEnd { output, .. }) = through(&wire) else {
            panic!("expected ToolEnd");
        };
        assert!(output.changes.is_empty(), "FileChange is ACP-only and must not cross the wire");
        assert_eq!(output.display.as_deref(), Some("-old\n+new\n"));
    }

    #[test]
    fn codec_negotiation_requires_codec_wire_and_known_name() {
        assert_eq!(negotiate_codec(CODEC_WIRE, Some(CODEC_V1)).as_deref(), Some(CODEC_V1));
        assert_eq!(negotiate_codec(CODEC_WIRE - 1, Some(CODEC_V1)), None);
        assert_eq!(negotiate_codec(CODEC_WIRE, Some("unknown")), None);
        assert_eq!(negotiate_codec(CODEC_WIRE, None), None);
    }

    #[test]
    fn a_hello_without_min_wire_speaks_one_wire() {
        let old: ClientLine = from_line(r#"{"hello":{"wire":26,"version":"1"}}"#).unwrap();
        let ClientLine::Hello { wire, min_wire, .. } = old else { panic!() };
        assert_eq!(hello_range(wire, min_wire), (26, 26));
        let old: AgentLine = from_line(r#"{"hello":{"wire":26,"version":"1","host":null}}"#).unwrap();
        let AgentLine::Hello { wire, min_wire, .. } = old else { panic!() };
        assert_eq!(hello_range(wire, min_wire), (26, 26));
        assert_eq!(hello_range(27, Some(26)), (26, 27));
    }

    #[test]
    fn lines_of_a_newer_peer_are_unknown_not_malformed() {
        let decode = |s: &str| decode_line::<AgentLine>(serde_json::from_str(s).unwrap());
        assert!(matches!(decode(r#"{"futureLine":{"x":1}}"#), Decoded::Unknown));
        assert!(matches!(decode(r#"{"event":{"FutureEvent":{"x":1}}}"#), Decoded::Unknown));
        assert!(matches!(decode(r#"{"event":{"Event":{"FutureAgentEvent":null}}}"#), Decoded::Unknown));
        assert!(matches!(
            decode(r#"{"busy":{"host":"h","since":1,"extra":true}}"#),
            Decoded::Line(AgentLine::Busy { .. })
        ));
        assert!(matches!(decode(r#"{"busy":{"host":1}}"#), Decoded::Malformed(_)));
        assert!(matches!(decode_line::<ClientLine>(json!({"futureLine": 1})), Decoded::Unknown));
    }

    /// A plan review is a request too, but dropping a dialog is not an answer.
    #[test]
    fn every_answer_to_a_request_may_come_from_any_connection() {
        use crate::events::ActionChoice;
        let answers = [
            WireCommand::Answer { id: 1, answers: None },
            WireCommand::Approval { id: 1, decision: ApprovalDecision::Unavailable },
            WireCommand::WebSetupDone { id: 1, ready: true },
            WireCommand::Decided {
                id: 1,
                choice: ActionChoice { id: "refine".into(), text: Some("t".into()), model: None },
            },
        ];
        assert!(answers.iter().all(WireCommand::answers_a_request));
        let others = [
            WireCommand::Command(Command::Prompt("x".into())),
            WireCommand::PtySize { id: 1, cols: 80, rows: 24 },
            WireCommand::Dropped { id: 1 },
            WireCommand::Presence(true),
        ];
        assert!(others.iter().all(|c| !c.answers_a_request()));
    }

    #[test]
    fn presence_is_its_own_wire_command_not_a_wrapped_command() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        assert_eq!(json_of(&client.command(Command::Presence(true))), json!({"Presence": true}));
        assert_eq!(json_of(&client.command(Command::Presence(false))), json!({"Presence": false}));
        let on = from_line::<WireCommand>(r#"{"Presence":true}"#).unwrap();
        assert!(matches!(AgentAdapter::new().command(on), Some(Command::Presence(true))));
    }

    #[test]
    fn every_command_survives_a_line() {
        let cmds = vec![
            Command::Prompt("hi".into()),
            Command::EnsureSession,
            Command::SetModel("a/b".into()),
            Command::RefreshModel,
            Command::RefreshStatus,
            Command::SetThinking(crate::models::Thinking::High),
            Command::SetContextLimit(true),
            Command::SetContextLimit(false),
            Command::CycleThinking,
            Command::SetPermissionMode(PermissionMode::Edits),
            Command::NewSession,
            Command::Compact(Some("keep x".into())),
            Command::Review(None),
            Command::Mode { name: "plan".into(), prompt: Some("a".into()) },
            Command::ExitMode,
            Command::Resume("/tmp/s.jsonl".into()),
            Command::Fork,
            Command::ListRewind,
            Command::Rewind("e1".into()),
            Command::Bash { cmd: "ls".into(), include: true },
            Command::Rename("n".into()),
            Command::KillJobs(None),
            Command::RefreshTools,
            Command::ReloadContext,
            Command::ReloadConfig,
            Command::Handoff,
            Command::Exit,
            Command::ListPlans,
            Command::OpenPlan("p".into()),
            Command::Deliver("p".into()),
            Command::StartPlan { id: "p".into(), decision: ModeAction::Keep { model: Some("m".into()) }, anyway: true },
            Command::RefinePlan { id: "p".into(), text: None },
            Command::Steer("s".into()),
            Command::FollowUp("f".into()),
            Command::PopQueue,
            Command::Cancel,
            Command::Withdraw,
            Command::RestartRequest,
            Command::Stop,
            Command::Presence(true),
            Command::Presence(false),
        ];
        for c in cmds {
            let before = json_of(&c);
            assert_eq!(json_of(&through(&c)), before);
        }
    }

    fn status() -> StatusSnapshot {
        StatusSnapshot {
            model_id: "p/m".into(),
            context_tokens: Some(5),
            git: Some(GitInfo { branch: Some("main".into()), staged: 1, ..Default::default() }),
            usage: Some(ProviderUsage {
                provider: "p".into(),
                windows: vec![QuotaWindow {
                    label: "5h".into(),
                    used_percent: 12.5,
                    resets_in: Duration::from_secs(90),
                }],
            }),
            cache: Some(CacheStatus {
                input: 1,
                cache_read: 2,
                cache_write: 3,
                at_ms: 4,
                changed: Some(CacheBreak::Tools),
            }),
            permissions: PermissionMode::Ask,
            repo: Some(Box::new(crate::prlink::GithubRepo {
                host: "github.com".into(),
                owner: "o".into(),
                name: "r".into(),
            })),
            pr_links: vec![
                crate::prlink::parse_pr_target("o/r#3")
                    .unwrap()
                    .link(crate::prlink::LinkSource::Tool, "2026-12-10T10:00:00.000Z".into()),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_status_from_an_agent_before_wire_30_has_no_repo_or_links() {
        let mut v = serde_json::to_value(status()).unwrap();
        assert_eq!(v["pr_links"][0]["number"], 3);
        for k in ["repo", "pr_links"] {
            v.as_object_mut().unwrap().remove(k);
        }
        let back: StatusSnapshot = serde_json::from_value(v).unwrap();
        assert!(back.repo.is_none() && back.pr_links.is_empty());
    }

    fn job() -> SubagentStatus {
        SubagentStatus {
            name: "w".into(),
            agent: "task".into(),
            tools: 2,
            last: "x".into(),
            state: SubagentState::Running,
            kind: JobKind::Bash,
            cwd: "/tmp".into(),
            task: "t".into(),
            started: SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123),
            ended: None,
            delivered: false,
            note: Some("n".into()),
            session: Some("/s".into()),
            model: None,
            ports: vec![3000, 8080],
            call: Some("c1".into()),
            result_line: Some("done".into()),
        }
    }

    #[test]
    fn every_plain_event_survives_a_line() {
        let events = vec![
            AgentEvent::TurnStart,
            AgentEvent::Woken { jobs: true, notify: false },
            AgentEvent::Role {
                control: false,
                controller: Some(crate::live::ClientInfo {
                    host: "h".into(),
                    since: 5,
                    client_id: None,
                    observer: false,
                }),
            },
            AgentEvent::Thought { secs: 7 },
            AgentEvent::user_prompt("u"),
            AgentEvent::Text("t".into()),
            AgentEvent::Thinking("t".into()),
            AgentEvent::ThinkingLevel(crate::models::Thinking::Low),
            AgentEvent::PermissionMode(PermissionMode::Yolo),
            AgentEvent::BlockEnd,
            AgentEvent::ToolCallStart { id: "1".into(), name: "read".into(), builtin: true },
            AgentEvent::ToolCallDelta { id: "1".into(), json: "{\"a".into() },
            AgentEvent::ToolStart { id: "1".into(), name: "read".into(), args: json!({"path": "a"}), builtin: true },
            AgentEvent::ToolOutput { id: "1".into(), chunk: "\u{1b}[0mx".into() },
            AgentEvent::Todo(json!([{"name": "p"}])),
            AgentEvent::ToolSkipped { id: "1".into() },
            AgentEvent::ToolEnd {
                id: "1".into(),
                name: "edit".into(),
                output: ToolOutput {
                    text: "ok".into(),
                    is_error: false,
                    display: Some("d".into()),
                    details: Some(json!({"a": 1})),
                    meta: None,
                    images: vec![],
                    changes: vec![],
                },
            },
            AgentEvent::Retry { attempt: 2, max_attempts: 5, delay: Duration::from_millis(1500), reason: "r".into() },
            AgentEvent::Notice("n".into()),
            AgentEvent::Error("e".into()),
            AgentEvent::Compacting,
            AgentEvent::Compacted { before: 9, after: 3 },
            AgentEvent::Jobs(vec![job()]),
            AgentEvent::JobsDelivered(vec!["w".into()]),
            AgentEvent::JobOutput { id: "w".into(), tail: "t".into() },
            AgentEvent::PtyWaiting { id: "c".into(), waiting: true },
            AgentEvent::PlanParked { id: "p".into(), path: "/p".into() },
            AgentEvent::PlanList(vec![]),
            AgentEvent::Status(status()),
            AgentEvent::TurnEnd { aborted: true },
            AgentEvent::TurnFailed,
            AgentEvent::Withdrawn,
            AgentEvent::Request(crate::request::RequestUpdate::Restarted),
            AgentEvent::Queue(QueueState { steer: vec!["a".into()], follow_up: vec!["b".into()] }),
            AgentEvent::QueuePopped("q".into()),
            AgentEvent::RewindPoints(vec![RewindPoint { id: "e".into(), text: "t".into(), reply: true }]),
            AgentEvent::QueuedDropped(vec!["d".into()]),
            AgentEvent::Exit,
        ];
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut agent = AgentAdapter::new();
        for ev in events {
            let before = json_of(&ev);
            let wire = agent.event(ev);
            let back = client.event(through(&wire));
            assert_eq!(json_of(&back), before);
        }
        assert_eq!(agent.parked(), 0);
    }

    #[test]
    fn a_job_from_an_agent_without_ports_still_reads() {
        let mut v = serde_json::to_value(job()).unwrap();
        v.as_object_mut().unwrap().remove("ports");
        let back: SubagentStatus = serde_json::from_value(v).unwrap();
        assert!(back.ports.is_empty(), "an older agent's job has no ports");
        assert_eq!((back.name.as_str(), back.tools), ("w", 2), "the rest reads as before");
        assert_eq!(serde_json::to_value(job()).unwrap()["ports"], json!([3000, 8080]), "ports go over the wire");
    }

    #[test]
    fn answers_and_decisions_survive_a_line() {
        for a in [
            Answer::Options(vec!["a".into()]),
            Answer::Noted { picks: vec!["a".into()], note: "n".into() },
            Answer::Custom("c".into()),
            Answer::Skipped,
            Answer::Cancelled,
        ] {
            assert_eq!(json_of(&through(&a)), json_of(&a));
        }
        for d in [
            ApprovalDecision::Allow {
                scope: ApprovalScope::Project,
                note: None,
                patterns: Some(vec!["x".into()]),
                model: Some("@slow".into()),
                secret: None,
            },
            ApprovalDecision::Deny { note: Some("no".into()) },
            ApprovalDecision::Unavailable,
        ] {
            assert_eq!(json_of(&through(&d)), json_of(&d));
        }
    }

    fn request() -> ApprovalRequest {
        ApprovalRequest {
            tool: "bash".into(),
            call_id: "c".into(),
            title: "t".into(),
            reason: "r".into(),
            body: "b".into(),
            from: None,
            grant: None,
            models: Vec::new(),
            secret: None,
        }
    }

    /// The loop the two adapters make: event out, line over, reply back, line over, handle completed.
    fn exchange(agent: &mut AgentAdapter, client: &ClientAdapter, ev: AgentEvent) -> AgentEvent {
        let wire: WireEvent = through(&agent.event(ev));
        client.event(wire)
    }

    async fn deliver(agent: &mut AgentAdapter, out: &mut mpsc::UnboundedReceiver<WireCommand>) {
        let reply: WireCommand = through(&out.recv().await.unwrap());
        assert!(agent.command(reply).is_none());
    }

    #[tokio::test]
    async fn an_options_artifact_crosses_the_wire_and_an_older_ask_still_reads() {
        use crate::events::{Artifact, ArtifactKind, AskOption};
        let (tx, _out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut agent = AgentAdapter::new();
        let artifact = Artifact {
            kind: ArtifactKind::Document,
            target: "/work/plan.md".into(),
            blob: "a".repeat(64),
            bytes: 1234,
            mime_type: "text/markdown".into(),
        };
        let option = |label: &str, artifact| AskOption {
            label: label.into(),
            description: None,
            preview: None,
            kind: None,
            artifact,
        };
        let (reply, _rx) = oneshot::channel();
        let AgentEvent::Ask { questions, .. } = exchange(
            &mut agent,
            &client,
            AgentEvent::Ask {
                questions: vec![AskQuestion {
                    question: "q".into(),
                    context: None,
                    header: None,
                    options: vec![option("A", Some(artifact.clone())), option("B", None)],
                    multi: false,
                    recommended: None,
                    confirm: false,
                    skippable: false,
                }],
                reply,
            },
        ) else {
            panic!("not an Ask")
        };
        assert_eq!(questions[0].options[0].artifact.as_ref(), Some(&artifact));
        assert!(questions[0].options[1].artifact.is_none());
        let line = serde_json::to_string(&questions[0].options[1]).unwrap();
        assert!(!line.contains("artifact"), "an option with none says nothing of it: {line}");
        // A peer of wire 27 sends no field.
        let old: AskOption =
            serde_json::from_str(r#"{"label":"A","description":null,"preview":null,"kind":null}"#).unwrap();
        assert!(old.artifact.is_none());
    }

    #[tokio::test]
    async fn each_reply_reaches_the_parked_handle() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut agent = AgentAdapter::new();

        let (reply, ask_rx) = oneshot::channel();
        let AgentEvent::Ask { reply: local, questions } = exchange(
            &mut agent,
            &client,
            AgentEvent::Ask {
                questions: vec![AskQuestion {
                    question: "q".into(),
                    context: None,
                    header: None,
                    options: vec![],
                    multi: false,
                    recommended: None,
                    confirm: true,
                    skippable: false,
                }],
                reply,
            },
        ) else {
            panic!("not an Ask")
        };
        assert_eq!(questions.len(), 1);
        local.send(Some(vec![Answer::Skipped])).unwrap();
        deliver(&mut agent, &mut out).await;
        assert!(matches!(ask_rx.await.unwrap().unwrap()[0], Answer::Skipped));

        let (reply, rx) = oneshot::channel();
        let AgentEvent::Approve { reply: local, .. } =
            exchange(&mut agent, &client, AgentEvent::Approve { request: request(), reply })
        else {
            panic!("not an Approve")
        };
        local.send(ApprovalDecision::Deny { note: Some("n".into()) }).unwrap();
        deliver(&mut agent, &mut out).await;
        assert!(matches!(rx.await.unwrap(), ApprovalDecision::Deny { note: Some(n) } if n == "n"));

        let (reply, rx) = oneshot::channel();
        let AgentEvent::WebSetup { reply: local } = exchange(&mut agent, &client, AgentEvent::WebSetup { reply })
        else {
            panic!("not a WebSetup")
        };
        local.send(true).unwrap();
        deliver(&mut agent, &mut out).await;
        assert!(rx.await.unwrap());

        let (reply, rx) = oneshot::channel();
        let request = ReviewRequest {
            header: "Plan review".into(),
            title: "T".into(),
            uri: Some("u".into()),
            file: Some("/f".into()),
            content: "c".into(),
            note: None,
            actions: vec![ActionSpec {
                id: "refine".into(),
                label: "Refine plan".into(),
                disabled: false,
                input: ActionInput::Required,
                keeps_context: false,
                approves: false,
            }],
            default: 0,
            models: true,
            cancel_turn: true,
            cancel_notice: "n".into(),
        };
        let AgentEvent::Review { reply: local, request, .. } =
            exchange(&mut agent, &client, AgentEvent::Review { request, reply })
        else {
            panic!("not a Review")
        };
        assert!(request.title == "T" && request.actions[0].input == ActionInput::Required);
        local.send(ActionChoice { id: "refine".into(), text: Some("more".into()), model: None }).unwrap();
        deliver(&mut agent, &mut out).await;
        let got = rx.await.unwrap();
        assert!(got.id == "refine" && got.text.as_deref() == Some("more"));
        assert_eq!(agent.parked(), 0);
    }

    #[tokio::test]
    async fn a_loopback_carries_commands_events_and_replies() {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (ui_cmd, mut ui_ev) = loopback(cmd_tx, ev_rx);

        // The scripted agent: a prompt starts a turn that needs one approval, then ends; Exit ends it.
        let agent = tokio::spawn(async move {
            let mut approved = None;
            while let Some(c) = cmd_rx.recv().await {
                match c {
                    Command::Prompt(p) => {
                        let _ = ev_tx.send(AgentEvent::user_prompt(p.text));
                        let (reply, rx) = oneshot::channel();
                        let _ = ev_tx.send(AgentEvent::Approve { request: request(), reply });
                        approved = Some(rx.await);
                        let _ = ev_tx.send(AgentEvent::TurnEnd { aborted: false });
                    }
                    Command::Exit => {
                        let _ = ev_tx.send(AgentEvent::Exit);
                        break;
                    }
                    _ => {}
                }
            }
            approved
        });

        ui_cmd.send(Command::Prompt("hello".into())).unwrap();
        assert!(matches!(ui_ev.recv().await, Some(AgentEvent::UserPrompt { text, .. }) if text == "hello"));
        let Some(AgentEvent::Approve { request, reply }) = ui_ev.recv().await else { panic!("no approval") };
        assert_eq!(request.tool, "bash");
        reply
            .send(ApprovalDecision::Allow {
                scope: ApprovalScope::Once,
                note: None,
                patterns: None,
                model: None,
                secret: None,
            })
            .unwrap();
        assert!(matches!(ui_ev.recv().await, Some(AgentEvent::TurnEnd { aborted: false })));
        ui_cmd.send(Command::Exit).unwrap();
        assert!(matches!(ui_ev.recv().await, Some(AgentEvent::Exit)));
        assert!(matches!(agent.await.unwrap(), Some(Ok(ApprovalDecision::Allow { .. }))));
        assert!(ui_ev.recv().await.is_none(), "the events end with the agent");
    }

    #[tokio::test]
    async fn a_dropped_client_handle_drops_the_agents() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut agent = AgentAdapter::new();
        let (reply, rx) = oneshot::channel::<ApprovalDecision>();
        let local = exchange(&mut agent, &client, AgentEvent::Approve { request: request(), reply });
        assert_eq!(agent.parked(), 1);
        drop(local);
        deliver(&mut agent, &mut out).await;
        assert!(rx.await.is_err(), "the agent's handle is dropped as the UI's was");
        assert_eq!(agent.parked(), 0);
    }

    #[tokio::test]
    async fn a_terminal_gets_its_size_then_its_input_and_is_forgotten_at_its_end() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut agent = AgentAdapter::new();

        let (input, mut keys) = mpsc::unbounded_channel();
        let (reply, size) = oneshot::channel();
        let AgentEvent::PtyOpen { id, input: local_input, reply: local_reply } =
            exchange(&mut agent, &client, AgentEvent::PtyOpen { id: "call1".into(), input, reply })
        else {
            panic!("not a PtyOpen")
        };
        assert_eq!(id, "call1");
        local_reply.send((80, 24)).unwrap();
        deliver(&mut agent, &mut out).await;
        assert_eq!(size.await.unwrap(), (80, 24));

        local_input.send(PtyInput::Bytes(b"ls\n".to_vec())).unwrap();
        deliver(&mut agent, &mut out).await;
        assert!(matches!(keys.recv().await.unwrap(), PtyInput::Bytes(b) if b == b"ls\n"));
        local_input.send(PtyInput::Resize { cols: 100, rows: 30 }).unwrap();
        deliver(&mut agent, &mut out).await;
        assert!(matches!(keys.recv().await.unwrap(), PtyInput::Resize { cols: 100, rows: 30 }));

        assert_eq!(agent.parked(), 1);
        let end = ToolOutput {
            text: String::new(),
            is_error: false,
            display: None,
            details: None,
            meta: None,
            images: vec![],
            changes: vec![],
        };
        agent.event(AgentEvent::ToolEnd { id: "call1".into(), name: "bash".into(), output: end });
        assert_eq!(agent.parked(), 0);
    }

    #[test]
    fn an_image_attached_on_one_side_is_readable_on_the_other() {
        mu_testutil::home();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let client_img = image::from_bytes(png.clone()).unwrap();
        assert!(image::blob_hash(&client_img.data).is_some(), "stored as a reference");
        let input = UserInput { text: "see".into(), images: vec![client_img.clone()], ..Default::default() };

        let (tx, _rx) = mpsc::unbounded_channel();
        let line = to_line(&ClientAdapter::new(tx).command(Command::Prompt(input)));
        assert!(!line.contains("blob:sha256:"), "the line carries the bytes, not the reference");

        let mut agent = AgentAdapter::new();
        let Some(Command::Prompt(got)) = agent.command(from_line(&line).unwrap()) else { panic!("not a prompt") };
        assert_eq!(got.images[0], client_img, "same content, same reference");
        let Image { data, .. } = &got.images[0];
        assert_eq!(image::resolve(data).unwrap(), base64_of(&png));
    }

    #[test]
    fn the_images_of_a_prompt_and_a_result_cross_and_old_ones_cross_as_metadata() {
        mu_testutil::home();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let img = image::from_bytes(png.clone()).unwrap();
        let prompt =
            || AgentEvent::UserPrompt { text: "see".into(), images: vec![img.clone()], command: Some("/see".into()) };
        let end = || {
            let mut result = ToolOutput::ok("Image: x.png (image/png, 16 bytes)");
            result.images = vec![img.clone()];
            AgentEvent::ToolEnd { id: "t".into(), name: "read".into(), output: result }
        };

        let mut agent = AgentAdapter::new();
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        for e in [prompt(), end()] {
            let line = to_line(&agent.event(e));
            assert!(!line.contains("blob:sha256:"), "the line carries the bytes, not the reference");
            match client.event(from_line(&line).unwrap()) {
                AgentEvent::UserPrompt { images, command, .. } => {
                    assert_eq!((images, command.as_deref()), (vec![img.clone()], Some("/see")));
                }
                AgentEvent::ToolEnd { output, .. } => assert_eq!(output.images, std::slice::from_ref(&img)),
                _ => panic!("an event of another kind"),
            }
        }

        let mut old = prompt();
        without_image_data(&mut old);
        let line = to_line(&agent.event(old));
        let AgentEvent::UserPrompt { images, .. } = client.event(from_line(&line).unwrap()) else { panic!() };
        let blob = image::blob_hash(&img.data).unwrap().to_string();
        assert_eq!(
            images,
            [Image { data: String::new(), mime_type: "image/png".into(), bytes: png.len() as u64, blob }]
        );
        assert_eq!(image::blob_bytes(&images[0].blob).as_deref(), Some(base64_of(&png).as_str()));
        assert_eq!(image::blob_bytes("not-a-hash"), None);
    }

    fn base64_of(b: &[u8]) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(b)
    }

    #[test]
    fn a_result_that_keeps_its_content_outside_the_text_is_not_compacted() {
        let picture = Image { data: String::new(), mime_type: "image/png".into(), bytes: 16, blob: "b".repeat(8) };
        let mut read = ToolOutput::ok("Image: x.png (image/png, 16 bytes)");
        read.images = vec![picture];
        let mut todo = ToolOutput::ok("Todo list updated\n- [ ] a\n- [ ] b");
        todo.details = Some(json!({"phases": [{"name": "p", "tasks": []}]}));
        let mut events: Vec<AgentEvent> = [("read", read), ("todo", todo)]
            .into_iter()
            .map(|(name, output)| AgentEvent::ToolEnd { id: name.into(), name: name.into(), output })
            .collect();
        let before = json_of(&events);
        compact_tools(&mut events, |_, _| panic!("stored a result that has to stay whole"));
        assert_eq!(json_of(&events), before);
        let plain = ToolOutput::ok("x".repeat(100));
        assert!(tool_stub("read", &plain).is_some(), "an ordinary result is still compacted");
    }

    #[test]
    fn a_background_launch_is_not_compacted() {
        use crate::tool::{BashMeta, ToolMeta};
        let mut launch = ToolOutput::ok("Started background job bg_1.");
        launch.meta = Some(ToolMeta::Bash(BashMeta { background: Some("bg_1".into()), ..Default::default() }));
        let mut events = vec![AgentEvent::ToolEnd { id: "t".into(), name: "bash".into(), output: launch }];
        let before = json_of(&events);
        compact_tools(&mut events, |_, _| panic!("stored a launch that has to stay whole"));
        assert_eq!(json_of(&events), before);
        let mut ran = ToolOutput::ok("done");
        ran.meta = Some(ToolMeta::Bash(BashMeta { output_end: 4, ..Default::default() }));
        assert!(tool_stub("bash", &ran).is_some(), "a command that ran is still compacted");
    }
}
