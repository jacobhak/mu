use super::{MAX_BYTES, MAX_EVENTS, event_line};
use crate::chart::MAX_ARGUMENT_BYTES;
use crate::events::{AgentEvent, SubagentStatus, Timing};
use crate::message::json_len;
use crate::tool::{ToolMeta, ToolOutput};
use crate::wire::WireEvent;
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::time::SystemTime;

// A block can exceed the page's soft limit, but even with six JSON bytes per source byte
// it must fit well below the phone's 4 MiB line limit.
const PROSE: usize = 128 << 10;
const INPUT: usize = 8 << 10;
const OUTPUT: usize = 36 << 10;
const JOB_TAIL: usize = 16 << 10;
const MAX_JOBS: usize = 50;
const OMITTED: &str = "…\n";

#[derive(Default)]
pub(super) struct Transcript {
    blocks: VecDeque<Block>,
    first: usize,
    bytes: usize,
    tools: BTreeMap<String, usize>,
    ended_tool: Option<usize>,
    prose: bool,
    unbounded: bool,
    pub(super) cut: bool,
}

struct Block {
    events: Vec<AgentEvent>,
    bytes: usize,
}

impl Transcript {
    pub(super) fn history(events: Vec<AgentEvent>) -> Self {
        let mut history = Self { unbounded: true, ..Self::default() };
        for e in events {
            history.event(e);
        }
        history.close_prose();
        history
    }

    pub(super) fn event(&mut self, e: AgentEvent) {
        match e {
            AgentEvent::Text(_) | AgentEvent::Thinking(_) => self.prose(e),
            AgentEvent::BlockEnd | AgentEvent::TurnStart | AgentEvent::TurnMark { .. } | AgentEvent::TurnEnd { .. } => {
                self.close_prose();
            }
            AgentEvent::UserPrompt { text, command, images } => {
                let text = if command.is_none() { head(text, PROSE) } else { String::new() };
                let command = command.map(|s| head(s, PROSE));
                let mut bytes = text.len() + command.as_ref().map_or(0, String::len);
                let images = images
                    .iter()
                    .take(16)
                    .map(|image| {
                        let mut meta = crate::image::metadata(image);
                        meta.mime_type = head(meta.mime_type, 128);
                        meta.blob = head(meta.blob, 128);
                        bytes += std::mem::size_of_val(&meta) + meta.mime_type.len() + meta.blob.len();
                        meta
                    })
                    .collect();
                self.push(AgentEvent::UserPrompt { text, command, images }, bytes);
            }
            AgentEvent::ToolCallStart { id, name, builtin } if id.len() <= 768 => {
                let name = head(name, 1024 - id.len());
                self.start_tool(id.clone(), AgentEvent::ToolCallStart { id, name, builtin }, 1024);
            }
            AgentEvent::ToolStart { id, name, args, builtin } if id.len() <= 768 => {
                let name = head(name, 1024 - id.len());
                let (args, bytes) = arguments(args, builtin && matches!(name.as_str(), "chart" | "diagram"));
                self.start_tool(id.clone(), AgentEvent::ToolStart { id, name, args, builtin }, bytes + 1024);
            }
            AgentEvent::ToolCallDelta { id, json } => {
                if let Some(i) = self.tool(&id)
                    && matches!(self.blocks[i].events.first(), Some(AgentEvent::ToolCallStart { .. }))
                {
                    self.tool_text(i, id, json, true);
                }
            }
            AgentEvent::ToolOutput { id, chunk } => {
                if let Some(i) = self.tool(&id) {
                    self.tool_text(i, id, chunk, false);
                }
            }
            AgentEvent::ToolSkipped { ref id } => {
                if let Some(i) = self.tool(id)
                    && !matches!(self.blocks[i].events.last(), Some(AgentEvent::ToolSkipped { .. }))
                {
                    self.add(i, e, 768);
                }
            }
            AgentEvent::Timing(Timing::Tool { ref id, duration_ms, .. }) => {
                let index = if duration_ms.is_some() {
                    self.ended_tool.take().and_then(|pos| pos.checked_sub(self.first)).filter(|&i| {
                        matches!(self.blocks[i].events.last(), Some(AgentEvent::ToolEnd { id: ended, .. }) if ended == id)
                    })
                } else {
                    self.tool(id)
                };
                if let Some(i) = index {
                    self.add(i, e, 768);
                }
            }
            AgentEvent::Timing(Timing::Job { ref name, .. }) if name.len() <= 768 => self.push(e, 768),
            AgentEvent::Timing(Timing::Turn { .. }) => self.push(e, 0),
            AgentEvent::ToolEnd { id, name, output } if id.len() <= 768 => {
                self.ended_tool = self.tools.remove(&id);
                let i = self.ended_tool.map(|pos| pos - self.first);
                let name = head(name, 1024 - id.len());
                let keep_stream = output.text.is_empty() && output.display.is_none() && output.meta.is_none();
                let (output, bytes) = tool_result(&name, output);
                let end = AgentEvent::ToolEnd { id, name, output };
                if let Some(i) = i {
                    if !keep_stream {
                        self.blocks[i].events.retain(|e| !matches!(e, AgentEvent::ToolOutput { .. }));
                    }
                    self.add(i, end, bytes + 1024);
                } else {
                    self.push(end, bytes + 1024);
                }
            }
            AgentEvent::Notice(s) if !s.is_empty() => {
                let s = head(s, 4 << 10);
                let bytes = s.len();
                self.push(AgentEvent::Notice(s), bytes);
            }
            AgentEvent::Error(s) => {
                let s = head(s, 8 << 10);
                let bytes = s.len();
                self.push(AgentEvent::Error(s), bytes);
            }
            AgentEvent::Request(
                crate::request::RequestUpdate::Sent { .. } | crate::request::RequestUpdate::Restarted,
            ) => {
                self.push(e, 64);
            }
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                let reason = head(reason, 800);
                let bytes = reason.len();
                self.push(AgentEvent::Retry { attempt, max_attempts, delay, reason }, bytes);
            }
            AgentEvent::Answered { host, summary, answer, .. } => {
                let host = if host.is_empty() { "a client".into() } else { head(host, 240) };
                let s = format!("{host} answered: {} ({})", head(answer, 800), head(summary, 800));
                let bytes = s.len();
                self.push(AgentEvent::Notice(s), bytes);
            }
            AgentEvent::Woken { .. } => self.push(e, 0),
            AgentEvent::UsageLine { ref text } => {
                let bytes = text.len();
                self.push(e, bytes);
            }
            _ => {}
        }
    }

    fn tool(&self, id: &str) -> Option<usize> {
        self.tools.get(id).map(|pos| pos - self.first)
    }

    fn start_tool(&mut self, id: String, e: AgentEvent, bytes: usize) {
        if let Some(i) = self.tool(&id) {
            self.bytes -= self.blocks[i].bytes;
            self.blocks[i] = Block { events: Vec::new(), bytes: 0 };
            self.add(i, e, bytes);
        } else {
            self.tools.insert(id, self.first + self.blocks.len());
            self.push(e, bytes);
        }
    }

    fn tool_text(&mut self, i: usize, id: String, s: String, preparing: bool) {
        let event = self.blocks[i].events.iter_mut().find_map(|e| match e {
            AgentEvent::ToolCallDelta { json, .. } if preparing => Some(json),
            AgentEvent::ToolOutput { chunk, .. } if !preparing => Some(chunk),
            _ => None,
        });
        if let Some(text) = event {
            let old = text.len();
            if preparing {
                text.push_str(&s[..s.floor_char_boundary(INPUT.saturating_sub(old).min(s.len()))]);
            } else {
                append_tail(text, &s, OUTPUT);
            }
            let new = text.len();
            self.resize(i, old, new);
        } else {
            let text = if preparing { prefix(s, INPUT) } else { tail(s, OUTPUT) };
            let bytes = text.len() + id.len();
            let event = if preparing {
                AgentEvent::ToolCallDelta { id, json: text }
            } else {
                AgentEvent::ToolOutput { id, chunk: text }
            };
            self.add(i, event, bytes);
        }
    }

    fn prose(&mut self, e: AgentEvent) {
        let thinking = matches!(&e, AgentEvent::Thinking(_));
        let (AgentEvent::Text(s) | AgentEvent::Thinking(s)) = e else { unreachable!() };
        if s.is_empty() {
            return;
        }
        if self.prose {
            let i = self.blocks.len() - 1;
            let text = match &mut self.blocks[i].events[0] {
                AgentEvent::Text(text) if !thinking => Some(text),
                AgentEvent::Thinking(text) if thinking => Some(text),
                _ => None,
            };
            if let Some(text) = text {
                let old = text.len();
                append_tail(text, &s, PROSE);
                let new = text.len();
                self.resize(i, old, new);
                return;
            }
        }
        if thinking && s.trim().is_empty() {
            return;
        }
        let s = tail(s, PROSE);
        let bytes = s.len();
        self.push(if thinking { AgentEvent::Thinking(s) } else { AgentEvent::Text(s) }, bytes);
        self.prose = true;
    }

    pub(super) fn close_prose(&mut self) {
        if self.prose {
            self.blocks.back_mut().expect("open prose block").events.push(AgentEvent::BlockEnd);
            self.prose = false;
        }
    }

    fn push(&mut self, e: AgentEvent, bytes: usize) {
        self.close_prose();
        self.blocks.push_back(Block { events: Vec::new(), bytes: 0 });
        self.add(self.blocks.len() - 1, e, bytes);
    }

    fn add(&mut self, i: usize, e: AgentEvent, bytes: usize) {
        self.blocks[i].events.push(e);
        self.resize(i, 0, bytes + std::mem::size_of::<AgentEvent>());
    }

    fn resize(&mut self, i: usize, old: usize, new: usize) {
        self.blocks[i].bytes = self.blocks[i].bytes - old + new;
        self.bytes = self.bytes - old + new;
        while !self.unbounded && (self.bytes > MAX_BYTES || self.blocks.len() > MAX_EVENTS) {
            let block = self.blocks.pop_front().expect("transcript over budget");
            if let Some(AgentEvent::ToolStart { id, .. } | AgentEvent::ToolCallStart { id, .. }) = block.events.first()
                && self.tools.get(id) == Some(&self.first)
            {
                self.tools.remove(id);
            }
            self.bytes -= block.bytes;
            self.first += 1;
            self.cut = true;
        }
    }

    pub(super) fn into_blocks(self) -> impl Iterator<Item = Vec<AgentEvent>> {
        self.blocks.into_iter().map(|b| b.events)
    }

    pub(super) fn copy_blocks(&self) -> impl Iterator<Item = Vec<AgentEvent>> + '_ {
        self.blocks.iter().filter_map(|b| serde_json::from_value(serde_json::to_value(&b.events).ok()?).ok())
    }
}

fn prefix(mut s: String, n: usize) -> String {
    if s.len() > n {
        s.truncate(s.floor_char_boundary(n));
        s.shrink_to_fit();
    }
    s
}

fn head(mut s: String, n: usize) -> String {
    if s.len() > n {
        s.truncate(s.floor_char_boundary(n - '…'.len_utf8()));
        s.push('…');
        s.shrink_to_fit();
    }
    s
}

fn tail(s: String, n: usize) -> String {
    if s.len() <= n {
        return s;
    }
    let at = s.ceil_char_boundary(s.len() - n + OMITTED.len());
    format!("{OMITTED}{}", &s[at..])
}

fn append_tail(text: &mut String, s: &str, n: usize) {
    if text.len() + s.len() <= n {
        text.push_str(s);
    } else if s.len() >= n - OMITTED.len() {
        let at = s.ceil_char_boundary(s.len() - (n - OMITTED.len()));
        text.clear();
        text.push_str(OMITTED);
        text.push_str(&s[at..]);
    } else {
        // Leave room for more small deltas without moving the retained tail on each one.
        let drop = (text.len() + s.len() - n + OMITTED.len()).max(n / 4).min(text.len());
        text.replace_range(..text.ceil_char_boundary(drop), OMITTED);
        text.push_str(s);
    }
}

fn arguments(mut args: Value, preserve: bool) -> (Value, usize) {
    let bytes = json_len(&args);
    if bytes <= INPUT || (preserve && bytes <= MAX_ARGUMENT_BYTES) {
        return (args, bytes);
    }
    // Keep ordinary fields (command, path, flags) when another argument contains bulk text.
    let Some(fields) = args.as_object_mut() else { return (Value::Null, 4) };
    let mut preview = serde_json::Map::new();
    let mut bytes = 2;
    for (key, mut value) in std::mem::take(fields) {
        if key.len() > 128 {
            continue;
        }
        if let Value::String(s) = &mut value
            && s.len() > INPUT / 2
        {
            *s = head(std::mem::take(s), INPUT / 2);
        }
        let field = 6 * key.len() + 4;
        let room = INPUT.saturating_sub(bytes + field);
        if json_len(&value) > room
            && let Value::String(s) = &mut value
            && room >= 6 * '…'.len_utf8() + 2
        {
            *s = head(std::mem::take(s), (room - 2) / 6);
        }
        let value_bytes = json_len(&value);
        if value_bytes <= room {
            bytes += field + value_bytes;
            preview.insert(key, value);
        }
    }
    (Value::Object(preview), bytes)
}

fn tool_result(name: &str, mut out: ToolOutput) -> (ToolOutput, usize) {
    if let Some(ToolMeta::Bash(meta)) = &mut out.meta {
        let end = out.text.floor_char_boundary(meta.output_end.min(out.text.len()));
        if end > OUTPUT {
            out.text.truncate(end);
            out.text = fold(out.text);
        } else {
            out.text = head(out.text, OUTPUT);
        }
        meta.output_end = out.text.floor_char_boundary(end.min(out.text.len()));
    } else {
        out.text = fold(out.text);
    }
    out.display = out.display.map(fold);
    out.details = if name == "todo" {
        out.details.and_then(|mut d| {
            let phases = d.as_object_mut()?.remove("phases")?;
            (json_len(&phases) <= INPUT).then(|| serde_json::json!({"phases": phases}))
        })
    } else if name == "present" {
        out.details.and_then(|d| {
            let record = d.get(crate::present::KEY)?.clone();
            (json_len(&record) <= INPUT).then(|| serde_json::json!({ crate::present::KEY: record }))
        })
    } else {
        None
    };
    if out.meta.as_ref().is_some_and(|m| !fits_metadata(m)) {
        out.meta = None;
    }
    // iOS uses the count of tool images, not the contents; file changes are not rendered.
    out.images.truncate(64);
    out.images.fill_with(Default::default);
    out.images.shrink_to_fit();
    out.changes = Vec::new();
    let bytes = out.text.len()
        + out.display.as_ref().map_or(0, String::len)
        + out.details.as_ref().map_or(0, json_len)
        + out.meta.as_ref().map_or(0, |_| INPUT)
        + out.images.len() * std::mem::size_of::<crate::message::Image>();
    (out, bytes)
}

fn fits_metadata(meta: &ToolMeta) -> bool {
    struct Limit(usize);
    impl std::io::Write for Limit {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.checked_sub(b.len()).ok_or(std::io::ErrorKind::FileTooLarge)?;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Limit(INPUT), meta).is_ok()
}

fn fold(s: String) -> String {
    if s.len() <= OUTPUT {
        return s;
    }
    let first = s.floor_char_boundary(OUTPUT / 3);
    let last = s.ceil_char_boundary(s.len() - (OUTPUT - first - OMITTED.len() - 1));
    format!("{}\n{OMITTED}{}", &s[..first], &s[last..])
}

#[derive(Default)]
pub(super) struct JobTails(BTreeMap<String, (SystemTime, Option<String>)>);

impl JobTails {
    pub(super) fn jobs(&mut self, jobs: &[SubagentStatus]) {
        let mut next = BTreeMap::new();
        let active = jobs.iter().filter(|j| j.state.is_active());
        let done = jobs.iter().filter(|j| !j.state.is_active());
        for job in active.chain(done).take(MAX_JOBS) {
            let tail = self.0.remove(&job.name).filter(|(started, _)| *started == job.started).and_then(|(_, t)| t);
            next.insert(job.name.clone(), (job.started, tail));
        }
        self.0 = next;
    }

    pub(super) fn output(&mut self, id: String, text: String) {
        if let Some((_, entry)) = self.0.get_mut(&id) {
            let tail = tail(text, JOB_TAIL);
            *entry = Some(event_line(WireEvent::Event(AgentEvent::JobOutput { id, tail })));
        }
    }

    pub(super) fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.0.values().filter_map(|(_, text)| text.clone())
    }
}
