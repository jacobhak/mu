use crate::ask_nudge;
use crate::events::AgentEvent;
use crate::models::{Api, ModelSpec, same_origin};
use crate::tool::ToolOutput;
use crate::usage_line::{UsageItems, history_extras};
/// Divides a system prompt into the part every session of a project shares and the part that varies
/// per run (date, directory, mode), so a wire can cache the first on its own.
pub const SYSTEM_DYNAMIC_BOUNDARY: &str = "__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__";

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Block {
    Text {
        text: String,
    },
    #[serde(rename_all = "camelCase")]
    Thinking {
        thinking: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thinking_signature: Option<String>,
        /// How long the model thought, in seconds, when it was timed; a resumed session shows it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secs: Option<u64>,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    /// Encrypted thinking the API returns instead of readable thinking; it must be sent back unchanged.
    RedactedThinking {
        data: String,
    },
    Image(Image),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cost {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub total: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    pub cost: Cost,
    /// How long the request ran, and to its first output; unset where mu did not time it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
/// Why a response ended. `Error` and `Aborted` are never produced by mu, but omp writes them and
/// its sessions must still load, so they stay readable.
pub enum StopReason {
    #[serde(rename = "stop")]
    Stop,
    #[serde(rename = "length")]
    Length,
    #[serde(rename = "toolUse")]
    ToolUse,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "aborted")]
    Aborted,
}

fn blocks_or_string<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Block>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum C {
        S(String),
        B(Vec<Block>),
    }
    Ok(match C::deserialize(d)? {
        C::S(text) => vec![Block::text(text)],
        C::B(b) => b,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Message {
    #[serde(rename = "user")]
    User {
        #[serde(deserialize_with = "blocks_or_string")]
        content: Vec<Block>,
        timestamp: i64,
        /// Sent by mu itself (an approved plan), not typed by the user; the UI does not echo it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        synthetic: bool,
        /// What the user typed (`/ship --keep`) when `content` is a slash command's or skill's expansion,
        /// so readers of the session can tell the template's words from the user's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    #[serde(rename = "assistant", rename_all = "camelCase")]
    Assistant {
        content: Vec<Block>,
        api: String,
        provider: String,
        model: String,
        usage: Usage,
        stop_reason: StopReason,
        timestamp: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
    },
    #[serde(rename = "toolResult", rename_all = "camelCase")]
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        content: Vec<Block>,
        is_error: bool,
        timestamp: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        details: Option<Value>,
    },
}

pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

/// Base64 image data with its MIME type; serializes like omp's `ImageContent`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    pub data: String,
    pub mime_type: String,
    /// The size in bytes, set only on an image sent without its data (`image::metadata`): the
    /// receiver knows what it is and how big, and asks for the bytes if it shows it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: u64,
    /// With no `data`: the hash of the blob that holds the bytes on the sender's host, which a
    /// client asks that host for (`image_bytes`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blob: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// A user prompt: text plus attached images.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UserInput {
    pub text: String,
    pub images: Vec<Image>,
    /// The slash command `text` was expanded from, as typed; see `Message::User::command`.
    pub command: Option<String>,
    /// Byte ranges of `text` that were pasted as blocks. The agent may move a large one to a file
    /// (`[paste] auto_file_threshold`); a peer that ignores this keeps it inline.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pasted: Vec<std::ops::Range<usize>>,
    /// The client must treat this draft as text, even if it starts with `!`.
    #[serde(skip)]
    pub literal: bool,
}

impl UserInput {
    pub fn valid_paste_ranges(&self) -> bool {
        let mut end = 0;
        self.pasted.iter().all(|span| {
            let ok = span.start >= end && span.start < span.end && self.text.get(span.clone()).is_some();
            end = span.end;
            ok
        })
    }
}

impl From<String> for UserInput {
    fn from(text: String) -> Self {
        Self { text, ..Default::default() }
    }
}

impl From<&str> for UserInput {
    fn from(text: &str) -> Self {
        Self { text: text.into(), ..Default::default() }
    }
}

/// User-role text that mu injected rather than the user typed: job and inbox notices, reminders,
/// `!cmd` output, `mu notify` messages (`<mu-notify>`) and the compaction summary.
pub fn is_injected(text: &str) -> bool {
    const PREFIXES: [&str; 4] =
        ["<system-notice>", "<system-reminder>", "<mu-notify ", "Prior model work/tool state available."];
    let t = text.trim_start();
    PREFIXES.iter().any(|p| t.starts_with(p)) || (t.starts_with("I ran `") && t.contains("`:\n```"))
}

/// The text blocks of `blocks`, one per line.
pub fn text_of(blocks: &[Block]) -> String {
    blocks
        .iter()
        .filter_map(|b| if let Block::Text { text } = b { Some(text.as_str()) } else { None })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The image blocks of `blocks`.
pub fn images_of(blocks: &[Block]) -> Vec<Image> {
    blocks.iter().filter_map(|b| if let Block::Image(i) = b { Some(i.clone()) } else { None }).collect()
}

/// Bytes `v` takes as JSON, counted without building the string.
pub(crate) fn json_len(v: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut c = Count(0);
    let _ = serde_json::to_writer(&mut c, v);
    c.0
}

/// Tokens a flat image is counted as.
const IMAGE_TOKENS: u64 = 1600;
/// Rough bytes of framing each message adds on the wire (role, ids, block wrappers).
const MESSAGE_OVERHEAD: usize = 24;

impl Block {
    fn est_bytes(&self) -> usize {
        match self {
            Block::Text { text } => text.len(),
            Block::Thinking { thinking, thinking_signature, .. } => {
                thinking.len() + thinking_signature.as_ref().map_or(0, String::len)
            }
            Block::ToolCall { id, name, arguments } => id.len() + name.len() + json_len(arguments),
            Block::RedactedThinking { data } => data.len(),
            Block::Image(_) | Block::Unknown => 0,
        }
    }
}

/// Bytes an assistant block adds to a request to `target`: only what that wire actually sends.
fn assistant_bytes(
    block: &Block,
    api: &str,
    provider: &str,
    model: &str,
    stop: StopReason,
    target: &ModelSpec,
) -> usize {
    match block {
        Block::Text { text } => text.len(),
        Block::ToolCall { id, name, arguments } => id.len() + name.len() + json_len(arguments),
        Block::Image(_) | Block::Unknown => 0,
        Block::Thinking { thinking, thinking_signature, .. } => {
            let origin = same_origin(api, provider, target);
            match target.api {
                // Signed same-origin thinking replays verbatim; unsigned and foreign thinking is dropped.
                Api::AnthropicMessages => match thinking_signature {
                    Some(sig) if origin => thinking.len() + sig.len(),
                    _ => 0,
                },
                // Only the signature (a reasoning item) is replayed, and the text never is.
                Api::OpenAiResponses => {
                    let replayable = origin && model == target.id && stop != StopReason::Error;
                    match thinking_signature {
                        Some(sig) if replayable => sig.len(),
                        _ => 0,
                    }
                }
                // Same-origin thinking goes as reasoning; foreign thinking is demoted to `<think>` text.
                Api::OpenAiCompletions => thinking.len(),
            }
        }
        Block::RedactedThinking { data } => match target.api {
            Api::AnthropicMessages if same_origin(api, provider, target) => data.len(),
            _ => 0,
        },
    }
}

impl Block {
    pub fn text(text: impl Into<String>) -> Self {
        Block::Text { text: text.into() }
    }
}

impl Message {
    pub fn user(text: &str) -> Self {
        Message::User { content: vec![Block::text(text)], timestamp: now_ms(), synthetic: false, command: None }
    }

    /// A user-role message the user did not type and the transcript does not echo.
    pub fn synthetic_user(text: &str) -> Self {
        Message::User { content: vec![Block::text(text)], timestamp: now_ms(), synthetic: true, command: None }
    }

    /// A user message: the text, then one image block per attachment.
    pub fn user_input(i: &UserInput) -> Self {
        // An image-only prompt has no text block: the API rejects empty ones.
        let text = (!i.text.is_empty() || i.images.is_empty()).then(|| Block::text(i.text.as_str()));
        let content = text.into_iter().chain(i.images.iter().cloned().map(Block::Image)).collect();
        Message::User { content, timestamp: now_ms(), synthetic: false, command: i.command.clone() }
    }

    /// Token estimate of what this message adds to a request to `target`: about 4 bytes per token
    /// over the text, thinking and tool arguments that wire sends, a flat amount per image (its
    /// bytes are not counted), and a small framing allowance. Counts lengths only; nothing is
    /// serialized into a string.
    pub fn estimate_tokens(&self, target: &ModelSpec) -> u64 {
        let content = self.content();
        let bytes: usize = MESSAGE_OVERHEAD
            + match self {
                Message::Assistant { api, provider, model, stop_reason, .. } => content
                    .iter()
                    .map(|b| assistant_bytes(b, api, provider, model, *stop_reason, target))
                    .sum::<usize>(),
                _ => content.iter().map(Block::est_bytes).sum(),
            }
            + match self {
                Message::ToolResult { tool_call_id, tool_name, .. } => tool_call_id.len() + tool_name.len(),
                _ => 0,
            };
        // An assistant image is dropped by every wire; only user and tool-result images are sent.
        let images = match self {
            Message::Assistant { .. } => 0,
            _ => content.iter().filter(|b| matches!(b, Block::Image(_))).count() as u64,
        };
        bytes as u64 / 4 + IMAGE_TOKENS * images
    }

    pub fn timestamp(&self) -> i64 {
        match self {
            Message::User { timestamp, .. }
            | Message::Assistant { timestamp, .. }
            | Message::ToolResult { timestamp, .. } => *timestamp,
        }
    }

    fn content(&self) -> &[Block] {
        match self {
            Message::User { content, .. }
            | Message::Assistant { content, .. }
            | Message::ToolResult { content, .. } => content,
        }
    }

    /// `(image count, total base64 bytes)`.
    pub fn image_stats(&self) -> (u64, usize) {
        self.content().iter().fold((0, 0), |(n, b), blk| match blk {
            Block::Image(i) => (n + 1, b + i.data.len()),
            _ => (n, b),
        })
    }

    /// A copy with every image replaced by a `[image]` text block, for payloads that must stay small.
    pub fn without_images(&self) -> Message {
        let mut m = self.clone();
        let (Message::User { content, .. } | Message::Assistant { content, .. } | Message::ToolResult { content, .. }) =
            &mut m;
        for b in content.iter_mut() {
            if matches!(b, Block::Image(_)) {
                *b = Block::text("[image]");
            }
        }
        m
    }
}

pub fn tool_calls(m: &Message) -> Vec<(String, String, Value)> {
    match m {
        Message::Assistant { content, .. } => content
            .iter()
            .filter_map(|b| match b {
                Block::ToolCall { id, name, arguments } => Some((id.clone(), name.clone(), arguments.clone())),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

/// A reply that is only `.` (declining a reminder): kept in the session, never rendered.
pub fn is_dismissal(m: &Message) -> bool {
    matches!(m, Message::Assistant { content, .. } if tool_calls(m).is_empty() && text_of(content).trim() == ".")
}

/// What a live session showed when it injected this user message, rather than the message itself:
/// the job ids of a delivered job notice, a line per output match, a line per `mu notify` message.
/// `None` for any other text.
fn injected_events(text: &str) -> Option<Vec<AgentEvent>> {
    let t = text.trim_start();
    let first_line = |s: &str| -> String { s.lines().next().unwrap_or("").chars().take(80).collect() };
    if t.starts_with("<mu-notify ") {
        let mut out = Vec::new();
        for envelope in t.split("<mu-notify from=\"").skip(1) {
            let (from, rest) = envelope.split_once('"')?;
            let body = rest.split_once(">\n").map_or("", |(_, b)| b);
            let body = body.split("\n</mu-notify>").next().unwrap_or(body).replace("<\\/mu-notify>", "</mu-notify>");
            out.push(AgentEvent::Notice(format!("↳ mu notify from {from}: {}", first_line(&body))));
        }
        return (!out.is_empty()).then_some(out);
    }
    if !t.starts_with("<system-notice>") {
        return None;
    }
    let (mut delivered, mut matched) = (Vec::new(), Vec::new());
    let mut lines = t.lines().peekable();
    while let Some(l) = lines.next() {
        if let Some(rest) = l.strip_prefix("Background job ") {
            if let Some(id) = rest.strip_suffix(" has completed. Resume your work using the result below.") {
                delivered.push(id.to_string());
            } else if let Some((head, after)) = rest.split_once(" is still running after ")
                && let Some((id, _)) = head.rsplit_once(" (")
            {
                // Before the output match: the activity after the heading may quote anything.
                let elapsed = after.split_once(':').map_or(after, |(e, _)| e);
                matched.push(AgentEvent::Notice(format!("↳ {id} still running after {elapsed}")));
            } else if let Some((id, _)) = rest.split_once(" printed output matching `") {
                let line = lines.peek().copied().unwrap_or("");
                matched.push(AgentEvent::Notice(format!("↳ {id} output matched: {}", first_line(line))));
            }
        } else if let Some(rest) = l.strip_prefix("── Job ")
            && let Some((id, _)) = rest.split_once(" (")
            && rest.ends_with(" ──")
        {
            delivered.push(id.to_string());
        }
    }
    if !delivered.is_empty() {
        return Some(vec![AgentEvent::JobsDelivered(delivered)]);
    }
    Some(matched)
}

/// A model-only reminder or compaction context stored as a user message: never shown to the user.
fn is_hidden_reminder(text: &str) -> bool {
    let t = text.trim_start();
    ask_nudge::is_reminder(text)
        || t.starts_with("<system-reminder>")
        || t.starts_with("Prior model work/tool state available.")
}

/// Sets how long each thinking block of `msg` took, when `took` has one timing per block (or one
/// timing in all, for a reply that has one block). Anything else leaves the blocks untimed.
pub fn stamp_thinking(msg: &mut Message, took: &[u64]) {
    let Message::Assistant { content, .. } = msg else { return };
    let blocks: Vec<&mut Option<u64>> = content
        .iter_mut()
        .filter_map(|b| if let Block::Thinking { secs, .. } = b { Some(secs) } else { None })
        .collect();
    match (blocks.len(), took.len()) {
        (0, _) | (_, 0) => {}
        (n, m) if n == m => blocks.into_iter().zip(took).for_each(|(b, t)| *b = Some(*t)),
        (1, _) => {
            if let Some(b) = blocks.into_iter().next() {
                *b = Some(took.iter().sum());
            }
        }
        _ => {}
    }
}

/// A user message that begins a turn: a prompt (or an injected one), not a plan approval or a reminder.
fn starts_turn(m: &Message) -> bool {
    matches!(m, Message::User { content, synthetic: false, .. } if !is_hidden_reminder(&text_of(content)))
}

/// A prompt someone wrote: not mu's own, a reminder or a delivery of job results or notifications.
pub(crate) fn is_prompt(m: &Message) -> bool {
    starts_turn(m) && matches!(m, Message::User { content, .. } if injected_events(&text_of(content)).is_none())
}

pub(crate) fn is_reminder_message(m: &Message) -> bool {
    matches!(m, Message::User { content, .. } if ask_nudge::is_reminder(&text_of(content)))
}

/// The page of stored history that ends before message index `before`: where it starts. It reaches back until the wire
/// lines of its events are `budget` bytes or more, then on to the user message that began the turn it stopped in, so a
/// page never starts in the middle of a turn. `size` gives the bytes of a message's events in the caller's wire
/// encoding. An empty range starts at `before`.
pub fn page_back(messages: &[Message], before: usize, budget: usize, size: impl Fn(&[AgentEvent]) -> usize) -> usize {
    let before = before.min(messages.len());
    let mut from = before;
    let mut bytes = 0usize;
    while from > 0 {
        from -= 1;
        // A message is sized alone: a page's tool-call classification (`history_events`) looks across it, but a
        // message's own size does not change by much.
        bytes += size(&project(&messages[from..=from], None, Vec::new()));
        if bytes >= budget && starts_turn(&messages[from]) {
            break;
        }
    }
    from
}

/// The entry before message `i`: the nearest earlier one that has an id (repaired messages have none), `None` at
/// the start of the conversation.
pub fn entry_before(ids: &[String], i: usize) -> Option<String> {
    ids[..i.min(ids.len())].iter().rev().find(|id| !id.is_empty()).cloned()
}

/// A page of stored history: the events of the messages up to and including the entry `upto` (all of them for
/// `None`), from where `size` says `budget` bytes are reached back to a turn's start, with a `TurnMark` before
/// each turn (its leaf is the entry before it, as the live stream's marks are), and the entry the conversation
/// before the page ends at (`None` when the page starts it).
pub fn history_page(
    messages: &[Message],
    ids: &[String],
    upto: Option<&str>,
    budget: usize,
    size: impl Fn(&[AgentEvent]) -> usize,
    usage: UsageItems,
) -> (Vec<AgentEvent>, Option<String>) {
    let (events, earlier, _) = history_page_span(messages, ids, upto, budget, size, usage);
    (events, earlier)
}

/// `history_page`, and the range of `messages` the page shows.
pub fn history_page_span(
    messages: &[Message],
    ids: &[String],
    upto: Option<&str>,
    budget: usize,
    size: impl Fn(&[AgentEvent]) -> usize,
    usage: UsageItems,
) -> (Vec<AgentEvent>, Option<String>, std::ops::Range<usize>) {
    let end = match upto {
        None => messages.len(),
        Some(leaf) => ids.iter().position(|id| id == leaf).map_or(0, |i| i + 1),
    };
    let from = page_back(messages, end, budget, size);
    let earlier = entry_before(ids, from);
    let ids = &ids[from.min(ids.len())..end.min(ids.len())];
    let page = &messages[from..end];
    (events_of(page, Some((ids, earlier.as_deref())), history_extras(page, usage)), earlier, from..end)
}

/// Replaces secrets in the text, typed command and result details of a user message or tool result, for what is
/// stored, sent to the model or read back. Call arguments are left alone: the model is sent them again.
pub fn redact_message(m: &mut Message, cwd: &std::path::Path) -> Vec<crate::secrets::Hit> {
    let mut hits = Vec::new();
    let content = match m {
        Message::User { content, command, .. } => {
            if let Some(command) = command {
                redact_text(command, cwd, &mut hits);
            }
            content
        }
        Message::ToolResult { content, details, .. } => {
            if let Some(details) = details {
                crate::secrets::merge(&mut hits, crate::secrets::redact_json(details, cwd));
            }
            content
        }
        Message::Assistant { .. } => return hits,
    };
    for b in content.iter_mut() {
        if let Block::Text { text } = b {
            redact_text(text, cwd, &mut hits);
        }
    }
    hits
}

fn redact_text(text: &mut String, cwd: &std::path::Path, hits: &mut Vec<crate::secrets::Hit>) {
    let r = crate::secrets::redact(text, cwd);
    if !r.hits.is_empty() {
        *text = r.text;
        crate::secrets::merge(hits, r.hits);
    }
}

/// Replaces secrets in what a stored conversation shows a reader: prompts, typed commands, call arguments and
/// results. `cwd` names the directory whose `.env` files count, besides what is known process-wide.
pub fn redact_events(events: &mut [AgentEvent], cwd: &std::path::Path) {
    let mut hits = Vec::new();
    for e in events {
        match e {
            AgentEvent::UserPrompt { text, command, .. } => {
                redact_text(text, cwd, &mut hits);
                if let Some(command) = command {
                    redact_text(command, cwd, &mut hits);
                }
            }
            AgentEvent::ToolStart { args, .. } => {
                crate::secrets::redact_json(args, cwd);
            }
            AgentEvent::ToolEnd { output, .. } => {
                redact_text(&mut output.text, cwd, &mut hits);
                if let Some(display) = &mut output.display {
                    redact_text(display, cwd, &mut hits);
                }
                if let Some(details) = &mut output.details {
                    crate::secrets::redact_json(details, cwd);
                }
            }
            _ => {}
        }
    }
}

/// The UI events that show a stored conversation: what a resumed session replays and what the jobs
/// panel renders for a subagent's session.
pub fn history_events(messages: &[Message]) -> Vec<AgentEvent> {
    events_of(messages, None, Vec::new())
}

/// Project a page, with turn marks when entry IDs are available. Extra events are ordered by the number of
/// messages before them, not by event index: one message can produce zero or many events. Secrets known
/// process-wide are replaced.
pub fn events_of(
    messages: &[Message],
    marks: Option<(&[String], Option<&str>)>,
    extras: Vec<(usize, AgentEvent)>,
) -> Vec<AgentEvent> {
    let mut out = project(messages, marks, extras);
    redact_events(&mut out, std::path::Path::new(""));
    out
}

fn project(
    messages: &[Message],
    marks: Option<(&[String], Option<&str>)>,
    extras: Vec<(usize, AgentEvent)>,
) -> Vec<AgentEvent> {
    let mut extras = extras.into_iter().peekable();
    let mut out = Vec::new();
    let mut after_reminder = false;
    // A call is a built-in's unless its stored result says otherwise (older sessions say nothing).
    let plugin_calls: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| match m {
            Message::ToolResult { tool_call_id, details, .. }
                if ToolOutput::stored_builtin(details.as_ref()) == Some(false) =>
            {
                Some(tool_call_id.as_str())
            }
            _ => None,
        })
        .collect();
    for (i, m) in messages.iter().enumerate() {
        while let Some((_, event)) = extras.next_if(|(after, _)| *after == i) {
            out.push(event);
        }
        let reminded = std::mem::replace(
            &mut after_reminder,
            matches!(m, Message::User { content, .. } if ask_nudge::is_reminder(&text_of(content))),
        );
        if let Some((ids, before)) = marks
            && starts_turn(m)
        {
            let leaf = entry_before(ids, i).or_else(|| before.map(String::from));
            out.push(AgentEvent::TurnMark { leaf });
        }
        if let Message::User { content, synthetic: false, .. } = m
            && let Some(events) = injected_events(&text_of(content))
        {
            out.extend(events);
            continue;
        }
        match m {
            Message::User { content, synthetic: true, .. } => {
                if !text_of(content).starts_with("The user changed the working directory from ") {
                    out.push(AgentEvent::Notice("▸ Plan approved".into()));
                }
            }
            Message::User { content, .. } if is_hidden_reminder(&text_of(content)) => {}
            Message::User { content, command, .. } => out.push(AgentEvent::UserPrompt {
                text: text_of(content),
                images: images_of(content),
                command: command.clone(),
            }),
            Message::Assistant { .. } if reminded && is_dismissal(m) => {}
            Message::Assistant { content, .. } => {
                for b in content {
                    match b {
                        // A blank thinking that was timed still leaves its `Thought for Ns` line.
                        Block::Thinking { thinking, secs, .. } if !thinking.trim().is_empty() || secs.is_some() => {
                            out.push(AgentEvent::Thinking(thinking.clone()));
                            if let Some(secs) = secs {
                                out.push(AgentEvent::Thought { secs: *secs });
                            }
                        }
                        Block::Text { text } => {
                            out.push(AgentEvent::Text(text.clone()));
                            out.push(AgentEvent::BlockEnd);
                        }
                        Block::ToolCall { id, name, arguments } => {
                            out.push(AgentEvent::ToolStart {
                                id: id.clone(),
                                name: name.clone(),
                                args: arguments.clone(),
                                builtin: !plugin_calls.contains(id.as_str()),
                            });
                        }
                        _ => {}
                    }
                }
            }
            Message::ToolResult { tool_call_id, tool_name, content, is_error, details, .. } => {
                let output = ToolOutput::from_stored(text_of(content), *is_error, details.clone(), images_of(content));
                out.push(AgentEvent::ToolEnd { id: tool_call_id.clone(), name: tool_name.clone(), output });
            }
        }
    }
    out.extend(extras.map(|(_, event)| event));
    out
}

fn synthetic_result(id: String, name: String) -> Message {
    Message::ToolResult {
        tool_call_id: id,
        tool_name: name,
        content: vec![Block::text("Tool call was not completed (missing result in session history).")],
        is_error: true,
        timestamp: now_ms(),
        details: None,
    }
}

/// Repairs tool pairing: drops `tool_result`s with no preceding `tool_use` and adds an error
/// `tool_result` for every `tool_use` left unanswered. `ids` (parallel to `messages`) is kept
/// aligned; synthetic messages get an empty id. Returns one description per repair.
pub fn repair_tool_pairs_with_ids(messages: &mut Vec<Message>, mut ids: Option<&mut Vec<String>>) -> Vec<String> {
    let mut notes = Vec::new();
    let old = std::mem::take(messages);
    let old_ids = ids.as_deref_mut().map(std::mem::take);
    let mut pending: Vec<(String, String)> = Vec::new();
    let mut out_ids: Vec<String> = Vec::new();
    for (i, m) in old.into_iter().enumerate() {
        let eid = old_ids.as_ref().and_then(|v| v.get(i).cloned()).unwrap_or_default();
        let flush = |pending: &mut Vec<(String, String)>,
                     messages: &mut Vec<Message>,
                     out_ids: &mut Vec<String>,
                     notes: &mut Vec<String>| {
            for (id, name) in pending.drain(..) {
                notes.push(format!("added error result for unanswered tool call {id}"));
                messages.push(synthetic_result(id, name));
                out_ids.push(String::new());
            }
        };
        match &m {
            Message::ToolResult { tool_call_id, .. } => {
                if let Some(p) = pending.iter().position(|(id, _)| id == tool_call_id) {
                    pending.remove(p);
                } else {
                    notes.push(format!("dropped orphaned tool result {tool_call_id} (entry {eid})"));
                    continue;
                }
            }
            _ => {
                flush(&mut pending, messages, &mut out_ids, &mut notes);
                pending = tool_calls(&m).into_iter().map(|(id, name, _)| (id, name)).collect();
            }
        }
        messages.push(m);
        out_ids.push(eid);
    }
    for (id, name) in pending.drain(..) {
        notes.push(format!("added error result for unanswered tool call {id}"));
        messages.push(synthetic_result(id, name));
        out_ids.push(String::new());
    }
    if let Some(ids) = ids {
        *ids = out_ids;
    }
    notes
}

pub fn repair_tool_pairs(messages: &mut Vec<Message>) -> Vec<String> {
    repair_tool_pairs_with_ids(messages, None)
}

/// Every `tool_use` has exactly one later `tool_result` and every `tool_result` has a `tool_use`.
pub fn check_tool_pairs(messages: &[Message]) -> Result<(), String> {
    let mut notes = Vec::new();
    let mut pending: Vec<&str> = Vec::new();
    for m in messages {
        match m {
            Message::ToolResult { tool_call_id, .. } => match pending.iter().position(|id| *id == tool_call_id) {
                Some(p) => {
                    pending.remove(p);
                }
                None => notes.push(format!("dropped orphaned tool result {tool_call_id}")),
            },
            _ => {
                notes.extend(pending.drain(..).map(|id| format!("added error result for unanswered tool call {id}")));
                if let Message::Assistant { content, .. } = m {
                    pending = content
                        .iter()
                        .filter_map(|b| match b {
                            Block::ToolCall { id, .. } => Some(id.as_str()),
                            _ => None,
                        })
                        .collect();
                }
            }
        }
    }
    notes.extend(pending.into_iter().map(|id| format!("added error result for unanswered tool call {id}")));
    if notes.is_empty() { Ok(()) } else { Err(notes.join("; ")) }
}

#[cfg(test)]
mod pair_tests {
    use super::*;

    fn call(id: &str) -> Message {
        Message::Assistant {
            content: vec![Block::ToolCall { id: id.into(), name: "bash".into(), arguments: Value::Null }],
            api: String::new(),
            provider: String::new(),
            model: String::new(),
            usage: Usage::default(),
            stop_reason: StopReason::ToolUse,
            timestamp: 0,
            response_id: None,
            error_message: None,
        }
    }
    fn result(id: &str) -> Message {
        Message::ToolResult {
            tool_call_id: id.into(),
            tool_name: "bash".into(),
            content: vec![],
            is_error: false,
            timestamp: 0,
            details: None,
        }
    }

    #[test]
    fn repairs_orphans_both_ways() {
        let mut m = vec![Message::user("a"), result("x"), call("1"), Message::user("b")];
        let mut ids: Vec<String> = ["a", "x", "c", "b"].map(String::from).to_vec();
        let notes = repair_tool_pairs_with_ids(&mut m, Some(&mut ids));
        assert_eq!(notes.len(), 2);
        assert!(check_tool_pairs(&m).is_ok());
        assert_eq!(m.len(), ids.len());
        assert_eq!(m.len(), 4);
        assert!(matches!(&m[2], Message::ToolResult { is_error: true, .. }));
        assert_eq!(ids, ["a", "c", "", "b"]);
    }

    #[test]
    fn trailing_call_gets_result() {
        let mut m = vec![call("1")];
        assert_eq!(repair_tool_pairs(&mut m).len(), 1);
        assert_eq!(m.len(), 2);
    }
}

#[cfg(test)]
mod estimate_tests {
    use super::*;

    fn target() -> ModelSpec {
        ModelSpec::gateway("anthropic/x", 200_000, 32_000)
    }

    fn assistant(content: Vec<Block>, api: &str, provider: &str, model: &str) -> Message {
        Message::Assistant {
            content,
            api: api.into(),
            provider: provider.into(),
            model: model.into(),
            usage: Usage::default(),
            stop_reason: StopReason::Stop,
            timestamp: 0,
            response_id: None,
            error_message: None,
        }
    }

    #[test]
    fn a_stored_conversation_shows_no_secret_in_any_field_it_serializes() {
        let token = format!("ghp_{}", "c3D4".repeat(9));
        let command = assistant(
            vec![Block::ToolCall {
                id: "c".into(),
                name: "bash".into(),
                arguments: serde_json::json!({"command": format!("curl -H {token}")}),
            }],
            "a",
            "p",
            "m",
        );
        let prompt = Message::User {
            content: vec![Block::text(format!("expanded {token}"))],
            timestamp: 0,
            synthetic: false,
            command: Some(format!("/ship {token}")),
        };
        let result = Message::ToolResult {
            tool_call_id: "c".into(),
            tool_name: "bash".into(),
            content: vec![Block::text(token.clone())],
            is_error: false,
            timestamp: 0,
            details: Some(serde_json::json!({"diff": format!("+{token}"), "note": token})),
        };
        let messages = [prompt.clone(), command, result.clone()];
        let shown = serde_json::to_string(
            &history_page(&messages, &["1".into(), "2".into(), "3".into()], None, 1, |_| 1, Default::default()).0,
        )
        .unwrap();
        assert!(!shown.contains(&token), "{shown}");
        assert!(shown.contains("[REDACTED:"), "{shown}");

        for mut m in [prompt, result] {
            redact_message(&mut m, std::path::Path::new(""));
            let stored = serde_json::to_string(&m).unwrap();
            assert!(!stored.contains(&token), "{stored}");
        }
    }

    #[test]
    fn counts_lengths_not_image_bytes_and_text_of_joins_lines() {
        let target = target();
        let short = Message::user("x");
        let long = Message::user(&"y".repeat(4000));
        assert!(long.estimate_tokens(&target) >= short.estimate_tokens(&target) + 999);
        let with_image = Message::User {
            content: vec![
                Block::text("hi"),
                Block::Image(Image {
                    data: "A".repeat(1_000_000),
                    mime_type: "image/png".into(),
                    ..Default::default()
                }),
            ],
            timestamp: 0,
            synthetic: false,
            command: None,
        };
        let est = with_image.estimate_tokens(&target);
        assert!((1600..1700).contains(&est), "a flat 1600 for the image, its bytes not counted: {est}");
        let call = Message::Assistant {
            content: vec![Block::ToolCall {
                id: "t".into(),
                name: "bash".into(),
                arguments: serde_json::json!({"command": "x".repeat(400)}),
            }],
            api: String::new(),
            provider: String::new(),
            model: String::new(),
            usage: Usage::default(),
            stop_reason: StopReason::ToolUse,
            timestamp: 0,
            response_id: None,
            error_message: None,
        };
        assert!(call.estimate_tokens(&target) >= 100, "tool arguments count");
        assert_eq!(text_of(&[Block::text("a"), Block::Unknown, Block::text("b")]), "a\nb");
    }

    #[test]
    fn a_timed_thinking_replays_with_its_time_and_a_blank_one_only_when_timed() {
        let think = |text: &str, secs| Block::Thinking { thinking: text.into(), thinking_signature: None, secs };
        let events = |blocks: Vec<Block>| history_events(&[assistant(blocks, "a", "p", "m")]);
        let got = events(vec![think("pondering", Some(5)), think("", Some(2)), think("", None), think("hm", None)]);
        let names: Vec<String> = got
            .iter()
            .map(|e| match e {
                AgentEvent::Thinking(t) => format!("thinking:{t}"),
                AgentEvent::Thought { secs } => format!("thought:{secs}"),
                _ => panic!("an event that is not thinking"),
            })
            .collect();
        assert_eq!(names, ["thinking:pondering", "thought:5", "thinking:", "thought:2", "thinking:hm"]);
    }

    #[test]
    fn stamping_times_the_thinking_blocks_when_the_timings_line_up() {
        let think = || Block::Thinking { thinking: "t".into(), thinking_signature: None, secs: None };
        let secs = |m: &Message| match m {
            Message::Assistant { content, .. } => content
                .iter()
                .filter_map(|b| if let Block::Thinking { secs, .. } = b { Some(*secs) } else { None })
                .collect::<Vec<_>>(),
            _ => unreachable!(),
        };
        let mut two = assistant(vec![think(), Block::text("x"), think()], "a", "p", "m");
        stamp_thinking(&mut two, &[3, 4]);
        assert_eq!(secs(&two), [Some(3), Some(4)]);
        let mut one = assistant(vec![think()], "a", "p", "m");
        stamp_thinking(&mut one, &[3, 4]);
        assert_eq!(secs(&one), [Some(7)], "one block takes all the time the stream spent thinking");
        let mut odd = assistant(vec![think(), think(), think()], "a", "p", "m");
        stamp_thinking(&mut odd, &[3, 4]);
        assert_eq!(secs(&odd), [None, None, None], "timings that do not line up are not guessed at");
    }

    #[test]
    fn anthropic_counts_foreign_thinking_as_nothing_on_the_wire() {
        let target = target();
        let signed = |provider: &str| {
            assistant(
                vec![
                    Block::Thinking {
                        thinking: "t".repeat(400),
                        thinking_signature: Some("s".repeat(40_000)),
                        secs: None,
                    },
                    Block::RedactedThinking { data: "r".repeat(40_000) },
                ],
                "anthropic-messages",
                provider,
                "anthropic/x",
            )
        };
        assert!(signed("openai").estimate_tokens(&target) < 200, "foreign thinking is dropped");
        assert!(signed("anthropic").estimate_tokens(&target) > 20_000, "same-origin thinking replays");
    }

    #[test]
    fn responses_counts_the_signature_but_not_the_thinking_text() {
        let mut target = ModelSpec::gateway("openai/gpt-5", 200_000, 32_000);
        target.api = Api::OpenAiResponses;
        let sig = "s".repeat(4000);
        let with_text = assistant(
            vec![Block::Thinking { thinking: "t".repeat(400), thinking_signature: Some(sig.clone()), secs: None }],
            "openai-responses",
            "openai",
            "openai/gpt-5",
        );
        let bare = assistant(
            vec![Block::Thinking { thinking: String::new(), thinking_signature: Some(sig), secs: None }],
            "openai-responses",
            "openai",
            "openai/gpt-5",
        );
        let est = with_text.estimate_tokens(&target);
        assert_eq!(est, bare.estimate_tokens(&target), "the thinking text is never sent");
        assert!((950..1100).contains(&est), "the signature is sent: {est}");
    }

    #[test]
    fn an_assistant_image_costs_nothing() {
        let image = assistant(
            vec![Block::Image(Image {
                data: "A".repeat(1_000_000),
                mime_type: "image/png".into(),
                ..Default::default()
            })],
            "anthropic-messages",
            "anthropic",
            "anthropic/x",
        );
        assert!(image.estimate_tokens(&target()) < 10, "every wire drops assistant images");
    }

    #[test]
    fn a_command_prompt_keeps_what_was_typed_and_plain_ones_store_nothing_extra() {
        let input = UserInput { text: "Ship it".into(), command: Some("/ship --keep".into()), ..Default::default() };
        let v = serde_json::to_value(Message::user_input(&input)).unwrap();
        assert_eq!(v["command"], "/ship --keep");
        let back: Message = serde_json::from_value(v).unwrap();
        assert!(matches!(back, Message::User { command: Some(c), .. } if c == "/ship --keep"));
        let plain = serde_json::to_value(Message::user("hi")).unwrap();
        assert!(plain.get("command").is_none(), "{plain}");
        let old: Message = serde_json::from_str(r#"{"role":"user","content":"hi","timestamp":1}"#).unwrap();
        assert!(matches!(old, Message::User { command: None, .. }));
    }

    #[test]
    fn injected_user_text_is_told_apart_from_typed_text() {
        for t in [
            "<system-notice>\njob done",
            "<system-reminder>\nx",
            "<mu-notify from=\"a\" at=\"T\">\nx\n</mu-notify>",
            "I ran `ls`:\n```\n```",
            "Prior model work/tool state available.\n",
        ] {
            assert!(is_injected(t), "{t}");
        }
        for t in ["please fix the bug", "what is <system-notice>?", "I ran `cargo test` and it failed"] {
            assert!(!is_injected(t), "{t}");
        }
    }

    #[test]
    fn agent_only_user_messages_are_hidden_on_replay() {
        let msgs = vec![
            Message::user("fix the bug"),
            Message::user("<system-reminder>\n[budget notice] 80% used\n</system-reminder>"),
            Message::user("<system-reminder>\nYou stopped with 1 open todo item(s):\n- x\n</system-reminder>"),
            Message::user("Prior model work/tool state available.\nSummary"),
            Message::user("<system-notice>\nUnknown internal notice.\n</system-notice>"),
            Message::synthetic_user(
                "The user changed the working directory from /a to /b. Relative paths in earlier tool results refer to the old directory.",
            ),
            Message::synthetic_user("Implement the plan."),
        ];
        let evs = history_events(&msgs);
        assert_eq!(evs.len(), 2);
        assert!(matches!(&evs[0], AgentEvent::UserPrompt { text, .. } if text == "fix the bug"));
        assert!(matches!(&evs[1], AgentEvent::Notice(n) if n == "▸ Plan approved"));
        assert!(!starts_turn(&msgs[1]));
        assert!(!starts_turn(&msgs[2]));
        assert!(!starts_turn(&msgs[3]));
    }
}
