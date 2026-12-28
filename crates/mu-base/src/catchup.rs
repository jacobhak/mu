//! What an agent keeps so a client that attaches late, or again, sees what it missed.
//!
//! The agent end of a wire outlives connections: with no client it goes on reading the agent's events
//! into this, and never drops a reply handle (a dropped approval would deny the call and end the turn).
//! On attach `Catchup::catch_up` yields the lines that bring a client level: the stored history up to
//! the turn in progress, that turn's events, the latest status, jobs, queue and todo, every request
//! still waiting for an answer, then `CaughtUp` and any model retry still in backoff.

use crate::events::{AgentEvent, Command, Timing, answers_line, decision_line};
use crate::wire::{AgentAdapter, AgentLine, WireCommand, WireEvent, event_line, from_line, to_line};
use std::collections::BTreeMap;
use std::time::Instant;

mod snapshot;
use snapshot::{JobTails, Transcript};

/// The turn log is bounded: past either limit whole blocks are dropped from the front.
const MAX_EVENTS: usize = 20_000;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const TRUNCATED: &str = "earlier output of this turn is not shown";

/// The events of which only the newest matters to a client that has missed the rest.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum State {
    Status,
    Jobs,
    Queue,
    Todo,
    PermissionMode,
    ThinkingLevel,
    Cwd,
}

fn state_of(e: &AgentEvent) -> Option<State> {
    Some(match e {
        AgentEvent::Status(_) => State::Status,
        AgentEvent::Jobs(_) => State::Jobs,
        AgentEvent::Queue(_) => State::Queue,
        AgentEvent::Todo(_) => State::Todo,
        AgentEvent::PermissionMode(_) => State::PermissionMode,
        AgentEvent::ThinkingLevel(_) => State::ThinkingLevel,
        AgentEvent::Cwd(_) => State::Cwd,
        _ => return None,
    })
}

/// Whether a dropped log may start just after this event.
fn is_boundary(e: &AgentEvent) -> bool {
    matches!(e, AgentEvent::BlockEnd | AgentEvent::ToolEnd { .. })
}

/// Whether a catch-up line is `AgentEvent::ToolStored`, which a client below `STORED_TOOLS_WIRE` is not sent.
pub fn is_tool_stored(line: &str) -> bool {
    line.starts_with(r#"{"event":{"Event":{"ToolStored":"#)
}

/// What a request waits for. A pseudo-terminal is not one: it waits for a client's size, not a decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    Question,
    Approval,
    Review,
    WebSetup,
}

impl Wait {
    /// The word a notice uses for it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Question => "question",
            Self::Approval => "approval",
            Self::Review => "review",
            Self::WebSetup => "web setup",
        }
    }
}

/// A request that waits for an answer, as a one-line summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub id: u64,
    pub kind: Wait,
    pub summary: String,
}

/// A request as the lines a client that attaches now is sent, and whether it is a terminal.
struct Request {
    line: String,
    pty: bool,
}

#[derive(Default)]
pub struct Catchup {
    adapter: AgentAdapter,
    /// The turn in progress: each event's line and whether a log may be cut after it.
    turn: Vec<(bool, String)>,
    turn_bytes: usize,
    transcript: Transcript,
    turn_started_ms: Option<i64>,
    job_tails: JobTails,
    /// The retry's index in the turn log and when its backoff expires.
    retry: Option<(usize, Instant)>,
    cut: bool,
    /// `Some(leaf)` while a turn runs: the session entry it began after.
    base: Option<Option<String>>,
    compacting: bool,
    last: BTreeMap<State, String>,
    /// Requests waiting for an answer, by id.
    requests: BTreeMap<u64, Request>,
    waiting: BTreeMap<u64, Waiting>,
}

impl Catchup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes one event from the agent and returns the line to send to a connected client.
    pub fn event(&mut self, ev: AgentEvent) -> String {
        if let AgentEvent::Timing(timing) = &ev {
            let line = event_line(WireEvent::Event(AgentEvent::Timing(timing.clone())));
            if self.base.is_some() {
                if let Timing::Turn { started_ms, duration_ms: None } = timing {
                    self.turn_started_ms = Some(*started_ms);
                } else {
                    self.transcript.event(ev);
                }
            }
            return line;
        }
        // A heartbeat only times the live request; replaying it would say nothing.
        if let AgentEvent::Request(crate::request::RequestUpdate::Progress) = ev {
            return event_line(WireEvent::Event(ev));
        }
        let boundary = is_boundary(&ev);
        let state = state_of(&ev);
        let mark = if let AgentEvent::TurnMark { leaf } = &ev { Some(leaf.clone()) } else { None };
        let ends = matches!(ev, AgentEvent::TurnEnd { .. } | AgentEvent::TurnFailed);
        if ends || mark.is_some() {
            self.turn_started_ms = None;
        }
        if let Some(compacting) = ev.compaction_activity() {
            self.compacting = compacting;
        }
        if ends
            || matches!(
                ev,
                AgentEvent::TurnMark { .. }
                    | AgentEvent::TurnStart
                    | AgentEvent::Text(_)
                    | AgentEvent::Thinking(_)
                    | AgentEvent::ToolCallStart { .. }
                    | AgentEvent::ToolCallDelta { .. }
                    | AgentEvent::ToolStart { .. }
                    | AgentEvent::Failover { .. }
                    | AgentEvent::FailoverEnd { .. }
                    | AgentEvent::Request(
                        crate::request::RequestUpdate::Restarted | crate::request::RequestUpdate::Ended
                    )
                    | AgentEvent::Error(_)
                    | AgentEvent::Exit
            )
        {
            self.retry = None;
        }
        let retry = match &ev {
            AgentEvent::Retry { delay, .. } => {
                self.retry = None;
                Instant::now().checked_add(*delay)
            }
            _ => None,
        };
        let waits = match &ev {
            AgentEvent::Approve { request, .. } => Some((Wait::Approval, request.title.clone())),
            AgentEvent::Ask { questions, .. } => {
                Some((Wait::Question, questions.first().map(|q| q.question.clone()).unwrap_or_default()))
            }
            AgentEvent::Review { request, .. } => Some((Wait::Review, request.title.clone())),
            AgentEvent::WebSetup { .. } => Some((Wait::WebSetup, String::new())),
            _ => None,
        };
        // The adapter replaces blob references with inline bytes. Snapshots need the original names.
        let prompt_images = match &ev {
            AgentEvent::UserPrompt { images, .. } if !images.is_empty() => Some(images.clone()),
            _ => None,
        };
        let wire = self.adapter.event(ev);
        let request = match &wire {
            WireEvent::Ask { id, .. }
            | WireEvent::Approve { id, .. }
            | WireEvent::WebSetup { id }
            | WireEvent::Review { id, .. }
            | WireEvent::PtyOpen { id, .. } => Some((*id, matches!(wire, WireEvent::PtyOpen { .. }))),
            _ => None,
        };
        let frame = AgentLine::Event(wire);
        let line = to_line(&frame);
        match request {
            Some((id, pty)) => {
                self.requests.insert(id, Request { line: line.clone(), pty });
                if let Some((kind, summary)) = waits {
                    self.waiting.insert(id, Waiting { id, kind, summary });
                }
            }
            None => {
                if let Some(leaf) = mark {
                    self.turn.clear();
                    self.turn_bytes = 0;
                    self.transcript = Transcript::default();
                    self.cut = false;
                    self.base = Some(leaf);
                } else if self.base.is_some() {
                    self.log(boundary, line.clone());
                    if let Some(until) = retry {
                        self.retry = self.turn.len().checked_sub(1).map(|i| (i, until));
                    }
                    if ends {
                        self.turn.clear();
                        self.turn_bytes = 0;
                        self.transcript = Transcript::default();
                        self.cut = false;
                        self.base = None;
                    }
                }
                if let AgentLine::Event(WireEvent::Event(e)) = frame {
                    match e {
                        AgentEvent::Jobs(jobs) => self.job_tails.jobs(&jobs),
                        AgentEvent::JobOutput { id, tail } => self.job_tails.output(id, tail),
                        mut e if self.base.is_some() => {
                            if let (AgentEvent::UserPrompt { images, .. }, Some(original)) = (&mut e, prompt_images) {
                                *images = original;
                            }
                            self.transcript.event(e);
                        }
                        _ => {}
                    }
                }
                if let Some(s) = state {
                    self.last.insert(s, line.clone());
                }
            }
        }
        // A terminal call's request goes when its tool ends.
        self.forget_answered();
        line
    }

    fn log(&mut self, boundary: bool, line: String) {
        self.turn_bytes += line.len();
        self.turn.push((boundary, line));
        while self.turn.len() > MAX_EVENTS || self.turn_bytes > MAX_BYTES {
            self.cut = true;
            let upto = self.turn.iter().position(|(b, _)| *b).map_or(self.turn.len(), |i| i + 1);
            let gone: usize = self.turn.drain(..upto).map(|(_, l)| l.len()).sum();
            self.turn_bytes -= gone;
            self.retry = self.retry.and_then(|(i, until)| i.checked_sub(upto).map(|i| (i, until)));
        }
    }

    /// A command from the client: completes the handle a reply names, or returns the command for the agent.
    pub fn command(&mut self, c: WireCommand) -> Option<Command> {
        self.command_from(c, "").0
    }

    /// `command` for a command sent by the client on `host`. When it answers a request that was waiting, the
    /// second value is the line that tells every client (and goes in the turn log, so a client that attaches
    /// later sees it too).
    pub fn command_from(&mut self, c: WireCommand, host: &str) -> (Option<Command>, Option<String>) {
        let said = match &c {
            WireCommand::Answer { id, answers } => self.waiting.get(id).map(|w| (w.clone(), answers_line(answers))),
            WireCommand::Approval { id, decision } => {
                self.waiting.get(id).map(|w| (w.clone(), decision_line(decision)))
            }
            WireCommand::Decided { id, choice } => self.waiting.get(id).map(|w| (w.clone(), choice.id.clone())),
            WireCommand::WebSetupDone { id, ready } => {
                self.waiting.get(id).map(|w| (w.clone(), if *ready { "ready" } else { "not ready" }.to_string()))
            }
            _ => None,
        };
        let out = self.adapter.command(c);
        self.forget_answered();
        let line = said.filter(|(w, _)| !self.adapter.is_parked(w.id)).map(|(w, answer)| {
            let answered = WireEvent::Answered {
                id: w.id,
                approval: w.kind == Wait::Approval,
                summary: w.summary,
                host: host.to_string(),
                answer,
            };
            let frame = AgentLine::Event(answered);
            let line = to_line(&frame);
            if self.base.is_some() {
                self.log(false, line.clone());
                if let AgentLine::Event(WireEvent::Answered { approval, summary, host, answer, .. }) = frame {
                    self.transcript.event(AgentEvent::Answered { approval, summary, host, answer });
                }
            }
            line
        });
        (out, line)
    }

    fn forget_answered(&mut self) {
        let adapter = &self.adapter;
        self.requests.retain(|id, _| adapter.is_parked(*id));
        self.waiting.retain(|id, _| adapter.is_parked(*id));
    }

    /// Reopen only the live terminals when their input moves to another connection.
    pub fn terminals(&self) -> impl Iterator<Item = (u64, &str)> {
        self.requests.iter().filter(|(_, r)| r.pty).map(|(id, r)| (*id, r.line.as_str()))
    }

    pub fn has_request(&self, id: u64) -> bool {
        self.requests.contains_key(&id)
    }

    pub fn is_terminal(&self, id: u64) -> bool {
        self.requests.get(&id).is_some_and(|r| r.pty)
    }

    /// The questions, approvals, reviews and web setups that wait for an answer, oldest first.
    pub fn waiting(&self) -> Vec<Waiting> {
        self.waiting.values().filter(|w| !self.adapter.is_canceled(w.id)).cloned().collect()
    }

    /// Waits until the agent stops waiting for a request (its turn or call was canceled), forgets it, and
    /// returns the lines that close its dialog on every client. Cancel safe.
    pub async fn canceled(&mut self) -> Vec<String> {
        std::future::poll_fn(|cx| self.adapter.poll_canceled(cx)).await;
        self.forget_answered();
        let ids = self.requests.keys().copied().collect();
        let mut out = vec![event_line(WireEvent::Pending { ids })];
        // `Pending` is no event to a front end; a repeated status makes it look at its dialogs.
        out.extend(self.last.get(&State::Status).cloned());
        out
    }

    /// The requests a client that attaches now is sent.
    fn shown_requests(&self, skip_terminal: bool) -> (Vec<u64>, impl Iterator<Item = String>) {
        let shown: Vec<(u64, &Request)> = self
            .requests
            .iter()
            .filter(|(id, r)| !(skip_terminal && r.pty) && !self.adapter.is_canceled(**id))
            .map(|(id, r)| (*id, r))
            .collect();
        (shown.iter().map(|(id, _)| *id).collect(), shown.into_iter().map(|(_, r)| r.line.clone()))
    }

    /// The session entry the running turn began after, `None` when no turn runs. `Some(None)` is a turn
    /// that began before any entry existed.
    pub fn turn_base(&self) -> Option<Option<&str>> {
        self.base.as_ref().map(|l| l.as_deref())
    }

    /// The active turn's start, even if its first block is off the latest snapshot page.
    pub fn turn_started_ms(&self) -> Option<i64> {
        self.turn_started_ms
    }

    /// The stored conversation followed by the materialized blocks of the active turn.
    pub fn snapshot_blocks(&self, history: Vec<AgentEvent>) -> Vec<Vec<AgentEvent>> {
        let mut blocks: Vec<_> = Transcript::history(history).into_blocks().collect();
        if self.transcript.cut {
            blocks.push(vec![AgentEvent::Notice(TRUNCATED.into())]);
        }
        blocks.extend(self.transcript.copy_blocks());
        blocks
    }

    /// The lines that bring a newly attached client level, after `history` (the stored conversation up to
    /// `turn_base`, as lines).
    pub fn catch_up(&self, history: Vec<String>) -> Vec<String> {
        self.catch_up_as(history, false)
    }

    /// Only the first interactive connection receives live terminal requests.
    pub fn catch_up_as(&self, history: Vec<String>, skip_terminal: bool) -> Vec<String> {
        self.catch_up_as_at(history, skip_terminal, Instant::now())
    }

    fn catch_up_as_at(&self, history: Vec<String>, skip_terminal: bool, now: Instant) -> Vec<String> {
        self.catch_up_lines(history, skip_terminal, now, false)
    }

    pub fn catch_up_recent(&self, history: Vec<String>, skip_terminal: bool) -> Vec<String> {
        self.catch_up_lines(history, skip_terminal, Instant::now(), true)
    }

    fn catch_up_lines(&self, history: Vec<String>, skip_terminal: bool, now: Instant, recent: bool) -> Vec<String> {
        let retry = self.retry.and_then(|(i, until)| {
            let left = until.saturating_duration_since(now);
            if left.is_zero() {
                return None;
            }
            let Ok(AgentLine::Event(WireEvent::Event(AgentEvent::Retry { attempt, max_attempts, reason, .. }))) =
                from_line(&self.turn[i].1)
            else {
                return None;
            };
            Some((i, event_line(WireEvent::Event(AgentEvent::Retry { attempt, max_attempts, delay: left, reason }))))
        });
        let mut out = history;
        if recent && let Some(leaf) = &self.base {
            out.push(event_line(WireEvent::Event(AgentEvent::TurnMark { leaf: leaf.clone() })));
        }
        if self.cut {
            out.push(event_line(WireEvent::Event(AgentEvent::Notice(TRUNCATED.into()))));
        }
        let live_retry = retry.as_ref().map(|(i, _)| *i);
        for (i, (_, line)) in self.turn.iter().enumerate() {
            if Some(i) != live_retry {
                out.push(line.clone());
            }
        }
        out.extend(self.last.values().cloned());
        if recent {
            out.extend(self.job_tails.lines());
        }
        let (ids, requests) = self.shown_requests(skip_terminal);
        out.push(event_line(WireEvent::Pending { ids }));
        out.extend(requests);
        out.push(event_line(WireEvent::CaughtUp));
        // Only the active retry crosses the live boundary; historical notices keep their original delay.
        out.extend(retry.map(|(_, line)| line));
        out
    }

    /// The catch-up of a client that only follows the agent (`History::None`): the agent's state, no conversation.
    /// The latest status, jobs, queue, todo, permission mode, thinking level and directory; a `TurnStart` when a
    /// turn runs (its events are not sent); the requests that wait; then `CaughtUp`.
    pub fn catch_up_state(&self, skip_terminal: bool) -> Vec<String> {
        self.state_lines(skip_terminal, false)
    }

    /// Current state after the transcript snapshot: also includes active compaction and job output tails.
    pub fn snapshot_state(&self, skip_terminal: bool) -> Vec<String> {
        self.state_lines(skip_terminal, true)
    }

    fn state_lines(&self, skip_terminal: bool, snapshot: bool) -> Vec<String> {
        let mut out: Vec<String> = self.last.values().cloned().collect();
        if snapshot {
            out.extend(self.job_tails.lines());
        }
        if self.base.is_some() {
            out.push(event_line(WireEvent::Event(AgentEvent::TurnStart)));
        }
        if snapshot && self.compacting {
            out.push(event_line(WireEvent::Event(AgentEvent::Compacting)));
        }
        let (ids, requests) = self.shown_requests(skip_terminal);
        out.push(event_line(WireEvent::Pending { ids }));
        out.extend(requests);
        out.push(event_line(WireEvent::CaughtUp));
        out
    }

    /// Requests that wait for an answer.
    pub fn parked(&self) -> usize {
        self.adapter.parked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{QueueState, StatusSnapshot};
    use crate::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
    use crate::tool::ToolOutput;
    use crate::wire::{AgentLine, ClientAdapter, Incoming, from_line};
    use std::time::Duration;
    use tokio::sync::{mpsc, oneshot};

    fn text(t: &str) -> AgentEvent {
        AgentEvent::Text(t.into())
    }

    #[test]
    fn a_review_and_a_web_setup_wait_like_a_question_but_a_terminal_does_not() {
        let mut c = Catchup::new();
        let (reply, _rx) = oneshot::channel();
        c.event(AgentEvent::WebSetup { reply });
        let (reply, _rx) = oneshot::channel();
        let request = crate::events::ReviewRequest {
            header: "Plan review".into(),
            title: "The plan".into(),
            uri: None,
            file: None,
            content: String::new(),
            note: None,
            actions: vec![],
            default: 0,
            models: false,
            cancel_turn: false,
            cancel_notice: String::new(),
        };
        c.event(AgentEvent::Review { request, reply });
        let (input, _keys) = tokio::sync::mpsc::unbounded_channel();
        let (reply, _rx) = oneshot::channel();
        c.event(AgentEvent::PtyOpen { id: "call".into(), input, reply });
        let kinds: Vec<Wait> = c.waiting().into_iter().map(|w| w.kind).collect();
        assert_eq!(kinds, [Wait::WebSetup, Wait::Review]);
        assert_eq!(c.waiting()[1].summary, "The plan");
        assert_eq!(
            c.catch_up_as(Vec::new(), true).len(),
            c.catch_up(Vec::new()).len() - 1,
            "a terminal is not sent to an observer"
        );
    }

    fn start(c: &mut Catchup, leaf: &str) {
        c.event(AgentEvent::TurnMark { leaf: Some(leaf.into()) });
        c.event(AgentEvent::TurnStart);
    }

    #[test]
    fn a_stored_tool_notice_is_replayed_with_the_running_turn() {
        let mut c = Catchup::new();
        start(&mut c, "entry");
        let line = c.event(AgentEvent::ToolStored { id: "t1".into(), entry: "e1".into() });
        assert!(is_tool_stored(&line));
        assert!(c.catch_up(Vec::new()).contains(&line));
        assert!(!is_tool_stored(&event_line(WireEvent::Event(AgentEvent::Text("ToolStored".into())))));
    }

    #[test]
    fn snapshot_catchup_reports_only_active_compaction() {
        let active = |c: &Catchup| {
            c.snapshot_state(false).iter().any(|line| {
                matches!(from_line::<AgentLine>(line), Ok(AgentLine::Event(WireEvent::Event(AgentEvent::Compacting))))
            })
        };
        for stop in [
            AgentEvent::Compacted { before: 318_000, after: 12_000 },
            AgentEvent::compaction_failed("summary provider unavailable"),
            AgentEvent::TurnEnd { aborted: true },
        ] {
            let mut c = Catchup::new();
            start(&mut c, "entry");
            assert!(!active(&c));
            c.event(AgentEvent::Compacting);
            c.event(AgentEvent::Error("unrelated tool error".into()));
            assert!(active(&c));
            c.event(stop);
            assert!(!active(&c));
        }
    }

    #[test]
    fn snapshot_preserves_prompt_image_references_without_payloads() {
        let hash = "a".repeat(64);
        let image = crate::message::Image {
            data: format!("blob:sha256:{hash}"),
            mime_type: "image/png".into(),
            ..Default::default()
        };
        let blocks = Catchup::new().snapshot_blocks(vec![AgentEvent::UserPrompt {
            text: "look".into(),
            command: None,
            images: vec![image],
        }]);
        assert!(matches!(&blocks[0][..], [AgentEvent::UserPrompt { images, .. }]
            if images.len() == 1 && images[0].blob == hash && images[0].data.is_empty()));
    }

    #[test]
    fn live_prompt_images_stay_fetchable_in_mid_turn_snapshots() {
        mu_testutil::home();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let image = crate::image::from_bytes(png).unwrap();
        let hash = crate::image::blob_hash(&image.data).unwrap().to_string();
        let mut c = Catchup::new();
        start(&mut c, "entry");
        let bytes = crate::image::resolve(&image.data).unwrap();
        let live = c.event(AgentEvent::UserPrompt { text: "look".into(), command: None, images: vec![image] });
        assert!(live.contains(&bytes) && !live.contains("blob:sha256:"), "a connected client gets the bytes inline");
        let blocks = c.snapshot_blocks(Vec::new());
        assert!(matches!(&blocks[0][..], [AgentEvent::UserPrompt { images, .. }]
            if images.len() == 1 && images[0].blob == hash && images[0].data.is_empty()));
    }

    #[test]
    fn snapshot_assembles_tool_blocks_and_prose_without_state_or_requests() {
        let mut c = Catchup::new();
        start(&mut c, "entry");
        c.event(AgentEvent::ToolCallStart { id: "a".into(), name: "bash".into(), builtin: true });
        c.event(AgentEvent::ToolCallDelta { id: "a".into(), json: r#"{"command":"make"}"#.into() });
        c.event(AgentEvent::Notice("waiting to run".into()));
        c.event(AgentEvent::ToolStart {
            id: "a".into(),
            name: "bash".into(),
            args: serde_json::json!({"command": "make"}),
            builtin: true,
        });
        c.event(AgentEvent::ToolOutput { id: "a".into(), chunk: "old output".into() });
        let mut output = ToolOutput::ok("made it");
        output.images.push(crate::message::Image { data: "bulk image".into(), ..Default::default() });
        c.event(AgentEvent::ToolEnd { id: "a".into(), name: "bash".into(), output });
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "old".into(), ..Default::default() }));
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "new".into(), ..Default::default() }));
        let (reply, _rx) = oneshot::channel();
        c.event(AgentEvent::WebSetup { reply });
        c.event(AgentEvent::Thinking("look".into()));
        c.event(AgentEvent::Thinking("ing".into()));
        c.event(AgentEvent::BlockEnd);
        c.event(text("still "));
        c.event(text("working"));

        let history = vec![AgentEvent::user_prompt("hello"), text("a"), text("b")];
        let blocks = c.snapshot_blocks(history);
        assert_eq!(blocks.len(), 6);
        assert!(matches!(&blocks[0][..], [AgentEvent::UserPrompt { text, .. }] if text == "hello"));
        assert!(matches!(&blocks[1][..], [AgentEvent::Text(s), AgentEvent::BlockEnd] if s == "ab"));
        assert!(matches!(&blocks[2][..], [AgentEvent::ToolStart { args, .. }, AgentEvent::ToolEnd { output, .. }]
            if args["command"] == "make" && output.text == "made it"
                && output.images.len() == 1 && output.images[0].data.is_empty()));
        assert!(matches!(&blocks[3][..], [AgentEvent::Notice(s)] if s == "waiting to run"));
        assert!(matches!(&blocks[4][..], [AgentEvent::Thinking(s), AgentEvent::BlockEnd] if s == "looking"));
        assert!(matches!(&blocks[5][..], [AgentEvent::Text(s)] if s == "still working"));
        assert_eq!(c.waiting()[0].kind, Wait::WebSetup);
        assert!(c.snapshot_state(false).iter().any(|line| matches!(
            from_line::<AgentLine>(line).unwrap(),
            AgentLine::Event(WireEvent::Event(AgentEvent::Status(s))) if s.model_id == "new"
        )));
    }

    #[test]
    fn a_snapshot_preserves_chart_data_beyond_the_tool_preview_limit() {
        let mut c = Catchup::new();
        start(&mut c, "entry");
        let points: Vec<_> = (0..crate::chart::MAX_POINTS).map(|x| [x, x * 2]).collect();
        let args = serde_json::json!({"kind":"line", "series":[{"points":points}]});
        c.event(AgentEvent::ToolStart { id: "c".into(), name: "chart".into(), args, builtin: true });
        c.event(AgentEvent::ToolEnd { id: "c".into(), name: "chart".into(), output: ToolOutput::ok("shown") });
        let blocks = c.snapshot_blocks(Vec::new());
        let AgentEvent::ToolStart { args, .. } = &blocks[0][0] else { panic!("expected a chart") };
        assert_eq!(crate::chart::parse(args).unwrap().series[0].points.len(), points.len());
    }

    #[test]
    fn a_snapshot_preserves_diagram_data_beyond_the_tool_preview_limit() {
        let mut c = Catchup::new();
        start(&mut c, "entry");
        let mut source = String::from("flowchart TD\n");
        for i in 0..250 {
            source.push_str(&format!("  N{i}[Node number {i} label] --> N{}[Node number {} label]\n", i + 1, i + 1));
        }
        assert!(source.len() > 8 << 10);
        let args = serde_json::json!({"title": "Big flow", "source": source});
        c.event(AgentEvent::ToolStart { id: "d".into(), name: "diagram".into(), args, builtin: true });
        c.event(AgentEvent::ToolEnd { id: "d".into(), name: "diagram".into(), output: ToolOutput::ok("shown") });
        let blocks = c.snapshot_blocks(Vec::new());
        let AgentEvent::ToolStart { args, .. } = &blocks[0][0] else { panic!("expected a diagram") };
        assert_eq!(crate::diagram::parse(args).unwrap().source, source.trim());
    }
    #[test]
    fn a_snapshot_keeps_the_presented_record_and_nothing_else_of_the_details() {
        use crate::present::{Item, ItemKind, Presented};
        let item = |blob: String| Item {
            kind: ItemKind::Report,
            title: "r".into(),
            caption: String::new(),
            path: "r.md".into(),
            blob,
            bytes: 1,
            mime: "text/markdown".into(),
            width: 0,
            height: 0,
            thumb: None,
            images: Vec::new(),
        };
        let record = Presented { items: vec![item("a".repeat(64))], notes: Vec::new() };
        let mut c = Catchup::new();
        start(&mut c, "entry");
        let end = |c: &mut Catchup, id: &str, name: &str, details: serde_json::Value| {
            let args = serde_json::json!({});
            c.event(AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin: true });
            let mut output = ToolOutput::ok("shown");
            output.details = Some(details);
            c.event(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output });
        };
        let mut huge = record.details();
        huge[crate::present::KEY]["notes"] = serde_json::json!(["x".repeat(9000)]);
        end(&mut c, "p", "present", record.details());
        end(&mut c, "q", "present", huge);
        end(&mut c, "o", "bash", record.details());
        let blocks = c.snapshot_blocks(Vec::new());
        let details = |i: usize| match &blocks[i][1] {
            AgentEvent::ToolEnd { output, .. } => output.details.clone(),
            _ => panic!("a tool end"),
        };
        assert_eq!(Presented::from_details(details(0).as_ref()), Some(record));
        assert_eq!(details(1), None, "a record over the snapshot's limit is dropped whole");
        assert_eq!(details(2), None, "another tool's details are not kept");
    }

    #[test]
    fn a_long_active_block_survives_the_raw_turn_log_limit() {
        let mut c = Catchup::new();
        start(&mut c, "entry");
        for _ in 0..=MAX_EVENTS {
            c.event(text("part "));
        }
        c.event(text("last words"));
        assert!(c.cut, "the replay no longer has the start of this block");
        let blocks = c.snapshot_blocks(Vec::new());
        assert_eq!(blocks.len(), 1);
        assert!(matches!(&blocks[0][..], [AgentEvent::Text(s)]
            if s.starts_with("part ") && s.ends_with("last words") && s.len() > MAX_EVENTS * 5));
    }

    #[test]
    fn huge_snapshot_blocks_keep_utf8_and_fit_one_phone_frame() {
        let c = Catchup::new();
        let bulk = format!("{}last words", "🚀\0".repeat(1 << 20));
        let tool_text = bulk.clone();
        let history = vec![
            AgentEvent::ToolStart {
                id: "call".into(),
                name: "bash".into(),
                args: serde_json::json!({"command": bulk, "pty": true}),
                builtin: true,
            },
            AgentEvent::ToolEnd {
                id: "call".into(),
                name: "bash".into(),
                output: ToolOutput::ok(tool_text.clone()).with_display(tool_text.clone()),
            },
            AgentEvent::Text(tool_text),
        ];
        let blocks = c.snapshot_blocks(history);
        assert_eq!(blocks.len(), 2);
        assert!(matches!(&blocks[0][..], [AgentEvent::ToolStart { args, .. }, AgentEvent::ToolEnd { output, .. }]
            if args["command"].as_str().unwrap().starts_with('🚀') && args["pty"] == true
                && output.text.ends_with("last words")));
        assert!(matches!(&blocks[1][..], [AgentEvent::Text(s), AgentEvent::BlockEnd] if s.ends_with("last words")));
        for block in blocks {
            assert!(to_line(&block).len() < 1 << 20);
        }
    }

    #[test]
    fn snapshot_state_keeps_only_the_latest_tail_for_the_current_job() {
        use crate::events::{JobKind, SubagentState, SubagentStatus};
        use std::time::SystemTime;

        let mut job = SubagentStatus {
            name: "bg_1".into(),
            agent: "bash".into(),
            tools: 0,
            last: String::new(),
            state: SubagentState::Running,
            kind: JobKind::Bash,
            cwd: Default::default(),
            task: "make".into(),
            started: SystemTime::UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: None,
            result_line: None,
        };
        let tails = |lines: Vec<String>| {
            lines
                .iter()
                .filter_map(|line| match from_line::<AgentLine>(line).unwrap() {
                    AgentLine::Event(WireEvent::Event(AgentEvent::JobOutput { tail, .. })) => Some(tail),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut c = Catchup::new();
        c.event(AgentEvent::Jobs(vec![job.clone()]));
        c.event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "old".into() });
        c.event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "latest".into() });
        job.state = SubagentState::Done;
        c.event(AgentEvent::Jobs(vec![job.clone()]));
        assert!(c.snapshot_blocks(Vec::new()).is_empty());
        assert!(tails(c.catch_up_state(true)).is_empty());
        assert_eq!(tails(c.snapshot_state(true)), ["latest"]);

        job.state = SubagentState::Running;
        job.started += Duration::from_secs(1);
        c.event(AgentEvent::Jobs(vec![job]));
        assert!(tails(c.snapshot_state(true)).is_empty());
    }

    #[test]
    fn catchup_sends_only_the_remaining_retry_wait_as_live() {
        let mut c = Catchup::new();
        start(&mut c, "e1");
        let delay = Duration::from_secs(30);
        let original = c.event(AgentEvent::Retry { attempt: 2, max_attempts: 3, delay, reason: "429".into() });
        let until = c.retry.unwrap().1;
        let left = Duration::from_secs(7);
        let caught_up = event_line(WireEvent::CaughtUp);

        let live = c.catch_up_as_at(Vec::new(), false, until - left);
        assert!(!live.contains(&original));
        assert_eq!(live[live.len() - 2], caught_up);
        assert!(matches!(
            from_line(live.last().unwrap()).unwrap(),
            AgentLine::Event(WireEvent::Event(AgentEvent::Retry { attempt: 2, delay, .. })) if delay == left
        ));

        let expired = c.catch_up_as_at(Vec::new(), false, until);
        assert!(expired.contains(&original));
        assert_eq!(expired.last(), Some(&caught_up));

        c.event(text("resumed"));
        let resumed = c.catch_up_as_at(Vec::new(), false, until - left);
        assert!(resumed.contains(&original));
        assert_eq!(resumed.last(), Some(&caught_up));
    }

    /// What a client shows after reading these lines.
    fn shown(lines: &[String]) -> Vec<String> {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        lines
            .iter()
            .map(|l| {
                match client.incoming(match from_line::<AgentLine>(l).unwrap() {
                    AgentLine::Event(w) => w,
                    other => panic!("not an event line: {}", crate::wire::to_line(&other)),
                }) {
                    Incoming::Event(AgentEvent::Text(t)) => format!("text:{t}"),
                    Incoming::Event(AgentEvent::Notice(n)) => format!("notice:{n}"),
                    Incoming::Event(AgentEvent::Status(s)) => format!("status:{}", s.model_id),
                    Incoming::Event(AgentEvent::Approve { request, .. }) => format!("approve:{}", request.tool),
                    Incoming::Event(AgentEvent::Queue(q)) => format!("queue:{}", q.steer.len()),
                    Incoming::Event(AgentEvent::PtyOpen { id, .. }) => format!("pty:{id}"),
                    Incoming::Event(e) => match serde_json::to_value(&e).unwrap() {
                        serde_json::Value::String(s) => format!("event:{s}"),
                        serde_json::Value::Object(o) => format!("event:{}", o.keys().next().unwrap()),
                        _ => "event:?".into(),
                    },
                    Incoming::CaughtUp => "caught-up".into(),
                    Incoming::Skip => "skip".into(),
                    Incoming::Detached(r) => format!("detached:{r}"),
                    Incoming::Demoted(by) => format!("demoted:{}", by.host),
                }
            })
            .filter(|l| l != "skip")
            .collect()
    }

    #[tokio::test]
    async fn a_client_that_attaches_mid_turn_gets_the_turn_the_state_and_the_waiting_requests() {
        let mut c = Catchup::new();
        assert_eq!(c.turn_base(), None);
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "old".into(), ..Default::default() }));
        start(&mut c, "e7");
        assert_eq!(c.turn_base(), Some(Some("e7")));
        c.event(text("one"));
        c.event(AgentEvent::BlockEnd);
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "new".into(), ..Default::default() }));
        c.event(AgentEvent::Queue(QueueState { steer: vec!["s".into()], follow_up: vec![] }));
        let (reply, rx) = oneshot::channel();
        c.event(AgentEvent::Approve {
            request: ApprovalRequest {
                tool: "bash".into(),
                call_id: "c".into(),
                title: "t".into(),
                reason: "r".into(),
                body: "b".into(),
                from: None,
                grant: None,
                models: Vec::new(),
                secret: None,
            },
            reply,
        });
        c.event(text("two"));

        let lines = c.catch_up(vec![event_line(WireEvent::Event(AgentEvent::user_prompt("hist")))]);
        let got = shown(&lines);
        assert_eq!(got[0], "event:UserPrompt");
        let rest: Vec<&str> = got[1..].iter().map(String::as_str).collect();
        assert_eq!(
            rest,
            [
                "event:TurnStart", // the turn log: TurnStart, text, BlockEnd, status, queue, text
                "text:one",
                "event:BlockEnd",
                "status:new",
                "queue:1",
                "text:two",
                "status:new", // the latest states
                "queue:1",
                "approve:bash", // the request waiting
                "caught-up",
            ]
        );

        // The request is answered once, whoever answers it.
        assert_eq!(c.parked(), 1);
        let allow = ApprovalDecision::Allow {
            scope: ApprovalScope::Once,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        };
        assert!(c.command(WireCommand::Approval { id: 1, decision: allow }).is_none());
        assert!(matches!(rx.await.unwrap(), ApprovalDecision::Allow { .. }));
        assert_eq!(c.parked(), 0);
        assert!(!shown(&c.catch_up(vec![])).iter().any(|l| l.starts_with("approve")));
    }

    fn approval(title: &str) -> (AgentEvent, oneshot::Receiver<ApprovalDecision>) {
        let (reply, rx) = oneshot::channel();
        let request = ApprovalRequest {
            tool: "bash".into(),
            call_id: "c".into(),
            title: title.into(),
            reason: "r".into(),
            body: "b".into(),
            from: None,
            grant: None,
            models: Vec::new(),
            secret: None,
        };
        (AgentEvent::Approve { request, reply }, rx)
    }

    /// The `Answered` a line carries, as `(id, approval, summary, host, answer)`.
    fn answered(line: &str) -> (u64, bool, String, String, String) {
        match from_line::<AgentLine>(line).unwrap() {
            AgentLine::Event(WireEvent::Answered { id, approval, summary, host, answer }) => {
                (id, approval, summary, host, answer)
            }
            _ => panic!("not an Answered line: {line}"),
        }
    }

    #[tokio::test]
    async fn the_first_answer_is_announced_with_who_gave_it_and_the_second_is_not() {
        let mut c = Catchup::new();
        start(&mut c, "e1");
        let (ev, mut rx) = approval("bash: ls");
        c.event(ev);
        let allow = || ApprovalDecision::Allow {
            scope: ApprovalScope::Once,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        };
        let (cmd, line) = c.command_from(WireCommand::Approval { id: 1, decision: allow() }, "devbox");
        assert!(cmd.is_none());
        assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Allow { .. })));
        let line = line.expect("an answer to a waiting approval is announced");
        assert_eq!(answered(&line), (1, true, "bash: ls".into(), "devbox".into(), "allow once".into()));

        let (_, again) = c.command_from(WireCommand::Approval { id: 1, decision: allow() }, "laptop");
        assert!(again.is_none(), "a request is answered once");

        // A client that attaches later sees what was answered during the turn.
        let log = c.catch_up(vec![]);
        assert!(log.contains(&line), "the turn log keeps it");
        assert!(shown(&log).contains(&"event:Answered".to_string()), "a late client reads it as an event");
    }

    #[tokio::test]
    async fn an_answer_to_a_question_is_one_line_and_closes_the_dialog_elsewhere() {
        use crate::events::{Answer, AskQuestion};
        let mut c = Catchup::new();
        let (reply, _rx) = oneshot::channel();
        let q = AskQuestion {
            question: "Which one?".into(),
            context: None,
            header: None,
            options: Vec::new(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        c.event(AgentEvent::Ask { questions: vec![q], reply });
        let (tx, _out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let mut shown_reply = None;
        for l in c.catch_up(vec![]) {
            if let AgentLine::Event(w) = from_line::<AgentLine>(&l).unwrap()
                && let Incoming::Event(AgentEvent::Ask { reply, .. }) = client.incoming(w)
            {
                shown_reply = Some(reply);
            }
        }
        let shown_reply = shown_reply.expect("the question is shown");
        let answers = Some(vec![Answer::Options(vec!["A".into(), "B".into()]), Answer::Skipped]);
        let (_, line) = c.command_from(WireCommand::Answer { id: 1, answers }, "devbox");
        let line = line.expect("announced");
        assert_eq!(answered(&line), (1, false, "Which one?".into(), "devbox".into(), "A, B; skipped".into()));

        // The client that did not answer closes its dialog and prints the line.
        let AgentLine::Event(w) = from_line::<AgentLine>(&line).unwrap() else { unreachable!() };
        match client.incoming(w) {
            Incoming::Event(AgentEvent::Answered { approval: false, host, answer, .. }) => {
                assert_eq!((host.as_str(), answer.as_str()), ("devbox", "A, B; skipped"));
            }
            _ => panic!("expected the Answered event"),
        }
        tokio::task::yield_now().await;
        assert!(shown_reply.is_closed());
    }

    #[test]
    fn an_answer_nobody_waits_for_is_not_announced() {
        let mut c = Catchup::new();
        let (_, line) = c.command_from(WireCommand::Answer { id: 9, answers: None }, "h");
        assert!(line.is_none());
    }

    #[test]
    fn a_finished_turn_leaves_no_log_but_the_latest_state() {
        let mut c = Catchup::new();
        start(&mut c, "e1");
        c.event(text("x"));
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "m".into(), ..Default::default() }));
        c.event(AgentEvent::TurnEnd { aborted: false });
        assert_eq!(c.turn_base(), None);
        assert_eq!(shown(&c.catch_up(vec![])), ["status:m", "caught-up"]);
        // Events between turns are not logged.
        c.event(text("late"));
        assert_eq!(shown(&c.catch_up(vec![])), ["status:m", "caught-up"]);
    }

    #[test]
    fn a_turn_without_a_session_file_has_no_leaf() {
        let mut c = Catchup::new();
        c.event(AgentEvent::TurnMark { leaf: None });
        assert_eq!(c.turn_base(), Some(None));
    }

    #[test]
    fn a_long_turn_drops_whole_blocks_from_the_front_and_says_so() {
        let mut c = Catchup::new();
        start(&mut c, "e1");
        let blocks = MAX_EVENTS / 2 + 100;
        for i in 0..blocks {
            c.event(text(&format!("a{i}")));
            c.event(AgentEvent::BlockEnd);
        }
        let got = shown(&c.catch_up(vec![]));
        assert!(got.len() < MAX_EVENTS + 8, "bounded: {}", got.len());
        assert_eq!(got[0], format!("notice:{TRUNCATED}"));
        // The log starts at a block start: the first kept event is a text, not a stray BlockEnd.
        assert!(got[1].starts_with("text:"), "{}", got[1]);
        assert_eq!(got.last().map(String::as_str), Some("caught-up"));
        // The newest text is still there.
        assert!(got.iter().any(|l| l == &format!("text:a{}", blocks - 1)));
    }

    #[tokio::test]
    async fn a_reconnecting_client_shows_a_request_once_and_closes_one_the_agent_dropped() {
        let mut c = Catchup::new();
        let (reply, _rx) = oneshot::channel();
        c.event(AgentEvent::Approve {
            request: ApprovalRequest {
                tool: "bash".into(),
                call_id: "c".into(),
                title: "t".into(),
                reason: "r".into(),
                body: "b".into(),
                from: None,
                grant: None,
                models: Vec::new(),
                secret: None,
            },
            reply,
        });
        let (tx, _out) = mpsc::unbounded_channel();
        let client = ClientAdapter::new(tx);
        let feed = |lines: Vec<String>| -> Vec<Incoming> {
            lines
                .iter()
                .map(|l| match from_line::<AgentLine>(l).unwrap() {
                    AgentLine::Event(w) => client.incoming(w),
                    _ => unreachable!(),
                })
                .collect()
        };
        let mut shown_reply = None;
        for i in feed(c.catch_up(vec![])) {
            if let Incoming::Event(AgentEvent::Approve { reply, .. }) = i {
                shown_reply = Some(reply);
            }
        }
        let shown_reply = shown_reply.expect("the first catch-up opens the dialog");
        assert!(
            !feed(c.catch_up(vec![])).iter().any(|i| matches!(i, Incoming::Event(AgentEvent::Approve { .. }))),
            "no second dialog for the same request"
        );
        assert!(!shown_reply.is_closed());
        // Answered elsewhere: the next catch-up no longer lists it.
        let allow = ApprovalDecision::Allow {
            scope: ApprovalScope::Once,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        };
        c.command(WireCommand::Approval { id: 1, decision: allow });
        feed(c.catch_up(vec![]));
        tokio::task::yield_now().await;
        assert!(shown_reply.is_closed(), "the dialog for a request the agent no longer has is closed");
    }

    #[tokio::test]
    async fn a_canceled_request_closes_its_dialog_on_every_client() {
        let mut c = Catchup::new();
        c.event(AgentEvent::Status(StatusSnapshot { model_id: "m".into(), ..Default::default() }));
        let (ev, rx) = approval("bash: rm");
        let request = c.event(ev);
        let (other, _other_rx) = approval("bash: ls");
        let other = c.event(other);
        let clients: Vec<ClientAdapter> = (0..2).map(|_| ClientAdapter::new(mpsc::unbounded_channel().0)).collect();
        let incoming = |client: &ClientAdapter, line: &str| match from_line::<AgentLine>(line).unwrap() {
            AgentLine::Event(w) => client.incoming(w),
            _ => panic!("not an event line: {line}"),
        };
        let mut dialogs = Vec::new();
        for client in &clients {
            for line in [&request, &other] {
                let Incoming::Event(AgentEvent::Approve { reply, .. }) = incoming(client, line) else {
                    panic!("no dialog")
                };
                dialogs.push(reply);
            }
        }

        // The turn is canceled while the server waits: the agent drops its end.
        let (lines, ()) = tokio::join!(c.canceled(), async { drop(rx) });
        assert_eq!(c.parked(), 1);
        assert_eq!(c.waiting().len(), 1);
        for (client, dialogs) in clients.iter().zip(dialogs.chunks(2)) {
            assert!(matches!(incoming(client, &lines[0]), Incoming::Skip));
            tokio::task::yield_now().await;
            assert!(dialogs[0].is_closed());
            assert!(!dialogs[1].is_closed(), "the other request still waits");
            assert!(matches!(incoming(client, &lines[1]), Incoming::Event(AgentEvent::Status(_))));
        }
    }

    #[tokio::test]
    async fn an_answer_that_loses_to_a_cancel_is_not_announced_and_the_cancel_still_is() {
        let mut c = Catchup::new();
        let (ev, rx) = approval("bash: rm");
        c.event(ev);
        drop(rx);
        assert!(c.waiting().is_empty());
        assert!(!shown(&c.catch_up(vec![])).iter().any(|l| l.starts_with("approve")));
        assert!(!shown(&c.catch_up_state(false)).iter().any(|l| l.starts_with("approve")));
        let decision = ApprovalDecision::Deny { note: None };
        assert!(c.command_from(WireCommand::Approval { id: 1, decision }, "laptop").1.is_none());
        c.command(WireCommand::Dropped { id: 1 });
        let lines = c.canceled().await;
        assert!(matches!(
            from_line(&lines[0]).unwrap(),
            AgentLine::Event(WireEvent::Pending { ids }) if ids.is_empty()
        ));
        assert_eq!(c.parked(), 0);
    }

    #[tokio::test]
    async fn a_terminal_request_goes_when_its_tool_ends() {
        let mut c = Catchup::new();
        start(&mut c, "e1");
        let (input, _keys) = mpsc::unbounded_channel();
        let (reply, _size) = oneshot::channel();
        c.event(AgentEvent::PtyOpen { id: "call1".into(), input, reply });
        assert!(shown(&c.catch_up(vec![])).contains(&"pty:call1".to_string()));
        c.event(AgentEvent::ToolEnd {
            id: "call1".into(),
            name: "bash".into(),
            output: ToolOutput {
                text: String::new(),
                is_error: false,
                display: None,
                details: None,
                meta: None,
                images: vec![],
                changes: vec![],
            },
        });
        assert_eq!(c.parked(), 0);
        assert!(!shown(&c.catch_up(vec![])).contains(&"pty:call1".to_string()));
    }
}
