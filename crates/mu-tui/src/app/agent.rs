//! The terminal's side of the agent's screen: `AgentView` reduces events into blocks without a width;
//! `Agent` lays them out at the width of the moment they are committed (and never re-wraps them),
//! draws the live rows and the todo HUD, and carries out the effects the reducer leaves for `App`.

use super::App;
use super::ui_msgs::UiMsg;
use crate::chat::blocks;
use crate::chat::transcript::Transcript;
use crate::host::cwd::{SET_CWD, Switched};
use crate::host::sessions::{self, Spend, SubagentRef, TreeArgs};
use crate::keymap::Keymap;
use crate::text::line::{Line, dim, styled};
use crate::theme::{self, Role};
use crate::widgets::overlay::Overlay;
use mu_base::events::{AgentEvent, JobKind, SubagentState, SubagentStatus};
use mu_base::text::truncate_text as trunc;
use mu_base::todo::{Status, Task};
use mu_front::agent_view::{AgentView, Change, Effect};
use mu_front::block::{Block, CallState, ImageRef};
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

/// The reducer and the lines it has committed.
pub(super) struct Agent {
    view: AgentView,
    pub(super) tr: Transcript,
    show_images: bool,
    /// A thinking chunk was printed and its block may go on: the blank row after it waits for what follows.
    thinking_open: bool,
    /// The running turn's prompt and what was committed after it, until the model answers: scrollback
    /// cannot take a withdrawn prompt back, so until then only the live rows show them.
    held: Vec<Held>,
    /// The model produced something in this turn.
    answered: bool,
}

/// One block's rows, as they will be committed.
struct Held {
    /// The prompt or a retry row of its request: dropped when the prompt is withdrawn.
    withdrawable: bool,
    gap_before: bool,
    lines: Vec<Line>,
    images: Vec<ImageRef>,
    gap_after: bool,
}

impl Held {
    fn commit(self, tr: &mut Transcript) {
        if self.gap_before {
            tr.commit(vec![Line::new()]);
        }
        tr.commit(self.lines);
        tr.commit_images(&self.images);
        if self.gap_after {
            tr.commit(vec![Line::new()]);
        }
    }
}

impl Deref for Agent {
    type Target = AgentView;

    fn deref(&self) -> &AgentView {
        &self.view
    }
}

impl DerefMut for Agent {
    fn deref_mut(&mut self) -> &mut AgentView {
        &mut self.view
    }
}

impl Agent {
    pub(super) fn new(view: AgentView) -> Self {
        Self {
            view,
            tr: Transcript::default(),
            show_images: false,
            thinking_open: false,
            held: Vec::new(),
            answered: false,
        }
    }

    pub(super) fn with_images(mut self, enabled: bool) -> Self {
        self.show_images = enabled;
        self
    }

    /// Applies one agent event; what it commits is laid out at `w` columns.
    pub(super) fn on_event(&mut self, e: AgentEvent, w: usize) -> Vec<Effect> {
        let restarts = matches!(e, AgentEvent::Replay(true));
        match &e {
            AgentEvent::TurnStart => self.answered = false,
            AgentEvent::Text(t) | AgentEvent::Thinking(t) if !t.trim().is_empty() => self.answered = true,
            AgentEvent::ToolCallStart { .. } | AgentEvent::ToolStart { .. } => self.answered = true,
            _ => {}
        }
        let withdrawn = matches!(e, AgentEvent::Withdrawn);
        let fx = self.view.on_event(e);
        if restarts {
            self.tr = Transcript::default();
            self.thinking_open = false;
            self.held.clear();
        }
        if withdrawn {
            self.held.retain(|h| !h.withdrawable);
            self.release();
        }
        self.lay_out(w);
        fx
    }

    /// Commits what is held back.
    fn release(&mut self) {
        for h in std::mem::take(&mut self.held) {
            h.commit(&mut self.tr);
        }
    }

    fn lay_out(&mut self, w: usize) {
        let home = self.view.home().map(str::to_string);
        if self.answered || !self.view.running {
            self.release();
        }
        for change in self.view.take_changes() {
            if change == Change::Reset {
                self.tr = Transcript::default();
                self.thinking_open = false;
                self.held.clear();
            }
            // The terminal prints a block once, when it closes.
            let Change::Closed(id) = change else { continue };
            let Some(e) = self.view.entry(id) else { continue };
            let shown_thinking = matches!(&e.block, Block::Thinking { secs: None, .. });
            let kind_gaps = match &e.block {
                Block::UserPrompt { .. } => (true, true),
                Block::Prose { .. } | Block::Result { .. } => (false, true),
                _ => (false, false),
            };
            if self.thinking_open {
                self.thinking_open = false;
                // Chunks of one thinking are joined by a gutter row; anything else follows a blank row.
                if shown_thinking {
                    self.tr.commit(vec![blocks::thinking_gap()]);
                    self.thinking_open = true;
                } else {
                    self.tr.commit(vec![Line::new()]);
                }
            }
            let images = match &e.block {
                Block::UserPrompt { images, .. } | Block::Result { images, .. } if self.show_images => images.clone(),
                _ => Vec::new(),
            };
            let prompt = matches!(e.block, Block::UserPrompt { .. });
            let block = Held {
                withdrawable: prompt || matches!(e.block, Block::Retry { .. }),
                gap_before: kind_gaps.0,
                lines: blocks::entry_lines(e, w, home.as_deref()),
                images,
                gap_after: kind_gaps.1,
            };
            let holds = prompt && self.view.running && !self.answered;
            if holds || !self.held.is_empty() {
                self.held.push(block);
            } else {
                block.commit(&mut self.tr);
            }
            self.thinking_open |= shown_thinking;
        }
        // The thinking is over: its block ends with a blank row.
        if self.thinking_open && !self.view.stream.thinking_active() {
            self.thinking_open = false;
            self.tr.commit(vec![Line::new()]);
        }
    }

    pub(super) fn tick(&mut self, now: Instant, w: usize) {
        self.view.tick(now);
        self.lay_out(w);
    }

    pub(super) fn toggle_thinking(&mut self, w: usize) {
        let show = !self.view.thinking_default();
        self.view.set_thinking_default(show);
        self.lay_out(w);
    }

    /// A finished subagent's row closes with what its session cost.
    pub(super) fn subagent_cost(&mut self, name: &str, cost: Option<f64>, w: usize) {
        self.view.subagent_cost(name, cost);
        self.lay_out(w);
    }

    /// Adds a block of the terminal's own: a notice or an error.
    pub(super) fn local(&mut self, b: Block, w: usize) {
        self.view.local(b);
        self.lay_out(w);
    }

    /// The rows of what is happening now: open text, running tools, streaming calls and running
    /// jobs. Also returns where the pty's cursor is, when a pty is open.
    pub(super) fn live_lines(&self, w: usize, spin: char, km: &Keymap) -> (Vec<Line>, Option<(usize, usize)>) {
        let v = &self.view;
        let mut pty_cursor = None;
        let mut out: Vec<Line> = Vec::new();
        for h in &self.held {
            if h.gap_before {
                out.push(Line::new());
            }
            out.extend(h.lines.iter().cloned());
            if h.gap_after {
                out.push(Line::new());
            }
        }
        out.extend(self.tr.live_lines(&v.stream, w, spin));
        let calls = v.open_calls();
        let mut cards = self.tr.cards.borrow_mut();
        cards.retain(|id| calls.iter().any(|(e, _)| e.id == id), |name| v.jobs.iter().any(|j| j.name == name));
        for (e, t) in calls.iter().filter(|(_, c)| c.state == CallState::Running) {
            if let Some(p) = v.pty.as_ref().filter(|p| p.id == t.id) {
                let screen = p.screen();
                let rows = screen.text_rows();
                let (lines, c) =
                    blocks::pty_live(&t.args, &rows, screen.cursor, t.started.elapsed().as_secs(), p.waiting, w);
                pty_cursor = c.map(|c| (out.len() + c.0, c.1));
                out.extend(lines);
                continue;
            }
            out.extend(cards.call(e, t, spin, w));
        }
        for (e, c) in calls.iter().filter(|(_, c)| c.state == CallState::Streaming) {
            out.extend(cards.call(e, c, spin, w));
        }
        for j in v.jobs.iter().filter(|j| j.state == SubagentState::Running) {
            let now = SystemTime::now();
            let cost = j.session.as_ref().and_then(|p| v.child_costs.get(p)).copied();
            let focused = (v.job_focus.as_deref() == Some(j.name.as_str())).then_some(km);
            let expanded = v.default_fold.expanded();
            out.extend(blocks::job_live(j, now, spin, cost, !expanded, focused, w));
            if expanded {
                out.extend(cards.job_details(j, now, v.job_out.get(&j.name).map(String::as_str), w));
            }
        }
        if v.compacting {
            out.push(styled(format!("{spin} Compacting context…"), |_| theme::get().fg(Role::Warn)));
        }
        if let Some((id, left)) = v.retry_countdown()
            && let Some(Block::Retry { attempt, max, .. }) = v.entry(id).map(|e| &e.block)
        {
            let left = mu_base::events::wait_text(left);
            let text = format!("{spin} Retrying in {left} (attempt {attempt}/{max}) · Esc cancels");
            out.push(styled(trunc(&text, w), |_| theme::get().fg(Role::Warn)));
        } else if let Some(phase) = v.request.line(Instant::now()) {
            let retry = km.label(&crate::keymap::RESTART_REQUEST);
            let hint = if retry == "unbound" || v.observing { String::new() } else { format!(" · {retry} retries") };
            let text = format!("{spin} {phase}{hint}");
            let mut shown = trunc(&text, w);
            if shown != text && !hint.is_empty() {
                let detail = phase.split_once(" · ").map_or(phase.as_str(), |(_, detail)| detail);
                shown = trunc(&format!("{spin} {retry} retries · {detail}"), w);
            }
            out.push(styled(shown, |_| theme::get().fg(Role::Warn)));
        }
        (out, pty_cursor)
    }

    /// The todo list in a few rows above the composer: the counts, the task in progress and the next ones.
    pub(super) fn todo_hud(&self, w: usize) -> Vec<Line> {
        let todo = &self.view.todo;
        let all: Vec<&Task> = todo.iter().flat_map(|p| p.tasks.iter()).collect();
        if all.is_empty() {
            return vec![];
        }
        let open = |t: &Task| matches!(t.status, Status::Pending | Status::InProgress);
        let Some(phase) = todo.iter().find(|p| p.tasks.iter().any(open)) else { return vec![] };
        let done = all.iter().filter(|t| matches!(t.status, Status::Completed | Status::Abandoned)).count();
        let mut out = vec![styled(trunc(&format!("todo {done}/{} · {}", all.len(), phase.name), w), |_| dim())];
        for t in phase.tasks.iter().filter(|t| t.status == Status::InProgress).take(1) {
            out.push(styled(trunc(&format!("  ▸ {}", t.content), w), |_| theme::get().fg(Role::Warn)));
        }
        for t in phase.tasks.iter().filter(|t| t.status == Status::Pending).take(3) {
            out.push(styled(trunc(&format!("  ○ {}", t.content), w), |_| dim()));
        }
        out.truncate(6);
        out
    }
}

impl App {
    /// Streamed text and thinking go to the transcript; this applies one agent event to the
    /// view and carries out the effects it leaves.
    pub(super) fn on_agent(&mut self, e: AgentEvent) {
        self.screen.dirty = true;
        // A new session path or a job's progress can change what the subagents have spent.
        let spend = matches!(e, AgentEvent::Status(_) | AgentEvent::Jobs(_));
        let status = matches!(e, AgentEvent::Status(_));
        let lifecycle = matches!(e, AgentEvent::Lifecycle);
        if matches!(e, AgentEvent::TurnStart) {
            // A turn runs only in an Active session.
            self.membership = None;
        }
        let fx = self.agent.on_event(e, self.screen.renderer.size().0);
        for effect in fx {
            self.apply(effect);
        }
        if status {
            self.prompt.composer.persistent_thinking = self.agent.status.persistent;
            self.note_opened_session();
            self.onboarding_status();
        }
        if lifecycle {
            self.refresh_membership();
        }
        self.close_stale_dialogs();
        self.open_next_dialog();
        if spend {
            self.poll_spend();
        }
        self.drop_finished_forwards();
    }

    /// A job's forwarded ports go when it stops: they name a process that is gone.
    fn drop_finished_forwards(&mut self) {
        let running: Vec<&str> =
            self.agent.jobs.iter().filter(|j| j.state == SubagentState::Running).map(|j| j.name.as_str()).collect();
        for job in self.forwards.stale(|j| running.contains(&j)) {
            let forwards = self.forwards.take_job(&job);
            self.unforward(forwards);
        }
    }

    /// The working directory changed: this view's copy, the host's copy and its context follow. The
    /// host reloads the context where it runs, so an attached client whose agent is on another
    /// machine asks that machine, and a directory this one cannot read only changes the display.
    fn on_cwd(&mut self, cwd: PathBuf) {
        if cwd == self.cwd {
            return;
        }
        self.prompt.composer.set_cwd(&cwd);
        self.cwd = cwd.clone();
        let quiet = self.agent.catching_up;
        self.host_call(SET_CWD, &cwd, move |app, r: Result<Switched, String>| match r {
            Ok(s) => {
                if s.applied {
                    app.refresh_commands();
                }
                if s.untrusted_mcp > 0 && !quiet {
                    app.notice("this directory's MCP servers are off until you trust them: /mcp trust");
                }
                if !s.refused_imports.is_empty() && !quiet {
                    app.notice_refused_imports(&s.refused_imports);
                }
            }
            Err(e) if !quiet => app.error(&format!("cannot reload the context for the new directory: {e}")),
            Err(_) => {}
        });
    }

    /// Asks the host for what the subagents have spent; it reads their session files when that is
    /// due and answers with the total.
    pub(super) fn poll_spend(&mut self) {
        if self.agent.spend.asked {
            self.agent.spend.again = true;
            return;
        }
        let root = self.agent.status.session_path.as_deref().map(PathBuf::from);
        let children: Vec<SubagentRef> = self
            .agent
            .jobs
            .iter()
            .filter(|j| j.kind == JobKind::Subagent)
            .filter_map(|j| Some(SubagentRef { path: j.session.clone()?, running: j.state == SubagentState::Running }))
            .collect();
        self.agent.spend.asked = true;
        self.agent.spend.last = Some(Instant::now());
        self.host_call(sessions::TREE_COST, &TreeArgs { root, children }, |app, r: Result<Spend, String>| {
            app.agent.spend.asked = false;
            if let Ok(s) = r {
                app.agent.subagent_cost = s.total;
                app.agent.child_costs = s.costs.into_iter().collect();
            }
            // The jobs or the session may have moved on while the files were read.
            if std::mem::take(&mut app.agent.spend.again) {
                app.poll_spend();
            }
        });
    }

    /// Shows a finished subagent's row with what its session cost (`None` when that is unknown).
    fn commit_subagent(&mut self, row: SubagentStatus, cost: Option<f64>) {
        let w = self.width();
        self.agent.subagent_cost(&row.name, cost, w);
    }

    fn apply(&mut self, effect: Effect) {
        match effect {
            Effect::Notify(_) => self.ring(),
            Effect::Restarted => {
                if !self.screen.child_busy {
                    let _ = self.screen.renderer.clear_all();
                }
            }
            // Committed media can use the bytes already held by this client; old uncached history
            // keeps its text label rather than fetching every image on attach.
            Effect::ImageBytes { .. } => {}
            Effect::Cwd(p) => self.on_cwd(p),
            Effect::Ask { questions, reply } => self.start_ask(questions, reply),
            Effect::Approve { request, reply } => self.start_approve(request, reply),
            Effect::WebSetup { reply } => self.start_web_wizard(Some(reply)),
            Effect::Review { request, reply } => {
                if let Some(file) = &request.file {
                    self.host.hand_out(file);
                }
                self.set_aside_approval();
                let context = self.agent.review_context();
                self.with_plan_tiers(move |app, tiers| {
                    let review = crate::panels::doc_review::DocReview::new(request, context, tiers);
                    app.open_overlay(Overlay::Review { review: Box::new(review), reply: Some(reply) });
                });
            }
            Effect::PlanList(list) => self.show_plans(list),
            Effect::RewindPoints(list) => self.show_rewind(list),
            Effect::SubagentCost(row) => match row.session.clone() {
                Some(p) => self.host_call(sessions::SESSION_COST, &p, |app, r: Result<f64, String>| {
                    app.commit_subagent(row, r.ok())
                }),
                None => {
                    let _ = self.ui_tx.send(UiMsg::Host(Box::new(move |app| app.commit_subagent(row, None))));
                }
            },
            Effect::JobsChanged => {
                if let Some(Overlay::Jobs { st }) = &mut self.dialogs.shown {
                    st.set_jobs(self.agent.jobs.clone());
                }
            }
            Effect::JobOutput(id) => {
                if let (Some(Overlay::Jobs { st }), Some(tail)) = (&mut self.dialogs.shown, self.agent.job_out.get(&id))
                {
                    st.set_output(&id, tail);
                }
            }
            Effect::TurnEnded { aborted } => {
                self.agent.turn_aborted = aborted;
                // A cancelled turn drops its approval: close a dialog nobody will answer.
                if matches!(&self.dialogs.shown, Some(Overlay::Approve(a)) if a.reply_closed()) {
                    self.dialogs.shown = None;
                }
                // Prompts whose deadline passed during the turn go out now.
                self.deliver_scheduled();
                if !aborted && !self.agent.catching_up {
                    self.note_turn_end();
                }
            }
            Effect::Restore { queued } => {
                if !self.agent.turn_aborted {
                    self.notice("queued messages were not sent; they are back in the composer");
                }
                self.restore_queued(queued);
            }
            Effect::Popped(p) => self.restore_queued(vec![p]),
        }
    }
}

/// A stored conversation as the live transcript would have drawn it, at `width` columns: a view fed
/// the stored history, its closed blocks, then what would still be running (a tool call that has no
/// result yet). Thinking shows as `◇ Thought for Ns`. Appended messages are fed to the same view,
/// so what is already drawn is not laid out again.
pub(crate) struct HistoryRender {
    agent: Agent,
    width: usize,
    /// How many messages have been fed in.
    rendered: usize,
    /// Where the closed blocks end in the caller's lines; the running rows follow.
    committed: usize,
}

impl HistoryRender {
    /// Draws after the first `at` lines of what `update` is given.
    pub(crate) fn new(width: usize, home: Option<&str>, at: usize) -> Self {
        let agent = Agent::new(AgentView::new(false, false).with_home(home.map(str::to_string)));
        Self { agent, width, rendered: 0, committed: at }
    }

    pub(crate) fn rendered(&self) -> usize {
        self.rendered
    }

    /// Brings `out` up to `messages`, which starts with the messages of the earlier calls.
    pub(crate) fn update(&mut self, messages: &[mu_base::message::Message], out: &mut Vec<Line>) {
        use mu_base::message::{Message, history_events};
        let new = &messages[self.rendered..];
        // A result can say its call was a plugin's after the call was fed in as a built-in's.
        let plugin: Vec<AgentEvent> = self
            .agent
            .view
            .open_calls()
            .into_iter()
            .filter(|(_, c)| {
                new.iter().any(|m| {
                    matches!(m, Message::ToolResult { tool_call_id, details, .. } if *tool_call_id == c.id
                        && mu_base::tool::ToolOutput::stored_builtin(details.as_ref()) == Some(false))
                })
            })
            .map(|(_, c)| AgentEvent::ToolStart {
                id: c.id.clone(),
                name: c.name.clone(),
                args: c.args.clone(),
                builtin: false,
            })
            .collect();
        // The message before can hide the next one, so it is projected again and its events skipped.
        let from = self.rendered.saturating_sub(1);
        let seen = history_events(&messages[from..self.rendered]).len();
        for e in plugin.into_iter().chain(history_events(&messages[from..]).into_iter().skip(seen)) {
            let _ = self.agent.on_event(e, self.width);
        }
        self.rendered = messages.len();
        out.truncate(self.committed);
        out.append(&mut self.agent.tr.pending);
        self.committed = out.len();
        out.extend(self.agent.live_lines(self.width, '◌', &Keymap::defaults()).0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::test_app;
    use super::*;
    use crate::text::line::line_text;
    use mu_base::events::{JobKind, StatusSnapshot};
    use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
    use mu_front::block::Fold;
    use serde_json::json;
    use std::time::Duration;
    use tokio::sync::oneshot;

    const W: usize = 80;

    fn agent() -> Agent {
        Agent::new(AgentView::new(true, false))
    }

    fn pending(a: &Agent) -> String {
        a.tr.pending.iter().map(line_text).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn folded_and_replayed_presentations_show_titles_paths_captions_and_charts_once() {
        use mu_base::present::{Item, ItemKind, Presented};
        use mu_base::tool::ToolOutput;
        let part = |kind, title: &str, path: &str, caption: &str| Item {
            kind,
            title: title.into(),
            path: path.into(),
            caption: caption.into(),
            blob: "a".repeat(64),
            mime: String::new(),
            bytes: 42,
            width: 0,
            height: 0,
            thumb: None,
            images: Vec::new(),
        };
        let record = Presented {
            items: vec![
                part(ItemKind::Image, "Build screenshot", "out/screen.png", "Clean build"),
                part(ItemKind::Report, "Build report", "out/report.md", "Full timings"),
            ],
            notes: vec!["One illustration was unavailable".into()],
        };
        let mut a = agent();
        for replay in [false, true] {
            let mut out = ToolOutput::ok("Internal summary");
            out.details = Some(record.details());
            if replay {
                a.on_event(AgentEvent::Replay(true), W);
            }
            let chart = json!({"kind": "spark", "title": "Build trend", "values": [1,3,2]});
            for (name, args, output) in [("present", json!({}), out), ("chart", chart, ToolOutput::ok("Chart"))] {
                a.on_event(AgentEvent::ToolStart { id: name.into(), name: name.into(), args, builtin: true }, W);
                a.on_event(AgentEvent::ToolEnd { id: name.into(), name: name.into(), output }, W);
            }
            let text = pending(&a);
            for label in [
                "Build screenshot",
                "out/screen.png",
                "Clean build",
                "Build report",
                "out/report.md",
                "Full timings",
                "One illustration was unavailable",
                "Build trend",
            ] {
                assert_eq!(text.matches(label).count(), 1, "{text}");
            }
            assert!(!text.contains("Internal summary"), "{text}");
        }
    }

    fn job(name: &str, state: SubagentState, kind: JobKind) -> SubagentStatus {
        SubagentStatus {
            name: name.into(),
            agent: "task".into(),
            tools: 0,
            last: String::new(),
            state,
            kind,
            cwd: PathBuf::from("/"),
            task: "do it".into(),
            started: SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: None,
            result_line: None,
        }
    }

    fn live(a: &Agent) -> String {
        a.live_lines(W, '*', &Keymap::defaults()).0.iter().map(line_text).collect::<Vec<_>>().join("\n")
    }

    /// The notices a turn that ends (failing or not) hands the terminal, under `switches`.
    fn turn_notices(switches: mu_base::config::MuNotify, fail: bool) -> Vec<mu_base::config::NotifyKind> {
        let mut a = Agent::new(AgentView::new(true, false).with_notify(switches));
        a.on_event(AgentEvent::TurnStart, W);
        if fail {
            a.on_event(AgentEvent::TurnFailed, W);
        }
        a.on_event(AgentEvent::TurnEnd { aborted: false }, W)
            .iter()
            .filter_map(|e| match e {
                Effect::Notify(k) => Some(*k),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_notify_switches_decide_what_the_terminal_rings_for() {
        use mu_base::config::{MuNotify, NotifyKind};
        assert_eq!(turn_notices(MuNotify::default(), false), [NotifyKind::TurnEnd]);
        assert_eq!(turn_notices(MuNotify::default(), true), [NotifyKind::TurnEnd], "a failure rings as a turn end");
        let failed = MuNotify { turn_failed: true, ..MuNotify::default() };
        assert_eq!(turn_notices(failed, true), [NotifyKind::TurnFailed]);
        assert!(turn_notices(MuNotify { turn_end: false, ..MuNotify::default() }, false).is_empty());

        let switches = MuNotify { job_done: true, ..MuNotify::default() };
        let mut a = Agent::new(AgentView::new(true, false).with_notify(switches));
        let fx = a.on_event(AgentEvent::Jobs(vec![job("bg_1", SubagentState::Done, JobKind::Bash)]), W);
        assert!(fx.iter().any(|e| matches!(e, Effect::Notify(NotifyKind::JobDone))));
    }

    #[test]
    fn committed_blocks_are_laid_out_when_they_arrive_and_never_again() {
        let mut a = agent();
        a.on_event(AgentEvent::Notice("a notice that is quite long, long enough to wrap at twenty".into()), 20);
        let at_20 = a.tr.pending.clone();
        a.on_event(AgentEvent::Notice("x".into()), 80);
        assert_eq!(a.tr.pending[..at_20.len()], at_20[..], "a later, wider layout leaves the earlier rows alone");
        assert_eq!(a.tr.pending.len(), at_20.len() + 1);
    }

    #[test]
    fn open_text_is_live_rows_until_it_is_committed() {
        let mut a = agent();
        assert!(a.on_event(AgentEvent::Text("Hello".into()), W).is_empty());
        assert!(live(&a).contains("Hello"), "{}", live(&a));
        a.on_event(AgentEvent::BlockEnd, W);
        assert!(pending(&a).contains("Hello"));
        assert!(!live(&a).contains("Hello"));
    }

    fn prompt_turn(a: &mut Agent, text: &str) {
        a.on_event(AgentEvent::TurnStart, W);
        a.on_event(AgentEvent::UserPrompt { text: text.into(), images: Vec::new(), command: None }, W);
    }

    #[test]
    fn an_unanswered_prompt_reaches_scrollback_only_once_answered() {
        let mut a = agent();
        prompt_turn(&mut a, "hello there");
        assert!(live(&a).contains("hello there"), "{}", live(&a));
        assert!(!pending(&a).contains("hello there"));
        a.on_event(AgentEvent::Text("Hi".into()), W);
        assert!(pending(&a).contains("hello there"));
        assert!(!live(&a).contains("hello there"));
    }

    #[test]
    fn a_withdrawn_prompt_never_reaches_scrollback() {
        let mut a = agent();
        prompt_turn(&mut a, "hello there");
        a.on_event(AgentEvent::Withdrawn, W);
        a.on_event(AgentEvent::TurnEnd { aborted: true }, W);
        assert!(!pending(&a).contains("hello there") && !pending(&a).contains("[aborted]"), "{}", pending(&a));
        assert!(!live(&a).contains("hello there"));
    }

    #[test]
    fn a_cancelled_prompt_that_is_not_withdrawn_is_printed() {
        let mut a = agent();
        prompt_turn(&mut a, "hello there");
        a.on_event(AgentEvent::TurnEnd { aborted: true }, W);
        let out = pending(&a);
        assert!(out.find("hello there").unwrap() < out.find("[aborted]").unwrap(), "{out}");
    }

    #[test]
    fn a_replay_start_drops_what_was_committed_before() {
        let mut a = agent();
        a.on_event(AgentEvent::Notice("old".into()), W);
        a.on_event(AgentEvent::Replay(true), W);
        assert!(a.tr.pending.is_empty());
    }

    #[test]
    fn a_narrow_stall_row_keeps_the_retry_key_and_phase() {
        use mu_base::request::{RequestUpdate, STALL_AFTER};
        let mut a = agent();
        let sent = RequestUpdate::Sent { model: "anthropic/claude-haiku-5-5".into() };
        a.view.on_event_at(AgentEvent::Request(sent), Instant::now() - STALL_AFTER);
        let rows = a.live_lines(56, '*', &Keymap::defaults()).0;
        let text = rows.iter().map(line_text).collect::<String>();
        assert!(text.contains("F5 retries") && text.contains("waiting for a response"), "{text}");
    }

    #[test]
    fn a_short_retry_counts_down_in_the_live_rows_without_reprinting_in_scrollback() {
        let mut a = agent();
        let now = Instant::now();
        let e = AgentEvent::Retry { attempt: 1, max_attempts: 3, delay: Duration::from_secs(4), reason: "429".into() };
        a.view.on_event_at(e, now);
        a.lay_out(W);
        let scrollback = pending(&a);
        assert!(scrollback.contains("retrying in 4s"));
        assert!(live(&a).contains("Retrying in 4s (attempt 1/3) · Esc cancels"), "{}", live(&a));
        a.tick(now + Duration::from_secs(2), W);
        assert!(live(&a).contains("Retrying in 2s"), "{}", live(&a));
        a.tick(now + Duration::from_secs(4), W);
        assert!(!live(&a).contains("Retrying"));
        assert_eq!(pending(&a), scrollback);
    }

    #[test]
    fn the_todo_list_shows_above_the_composer() {
        use mu_base::todo::Phase;
        let phase = Phase {
            name: "Build".into(),
            tasks: vec![Task { content: "compile".into(), status: Status::InProgress, blocker: None }],
        };
        let mut a = agent();
        a.on_event(AgentEvent::Todo(serde_json::to_value(vec![phase]).unwrap()), W);
        assert!(a.todo_hud(80).iter().any(|l| line_text(l).contains("compile")));
        a.on_event(AgentEvent::Todo(json!([])), W);
        assert!(a.todo_hud(80).is_empty());
    }

    #[test]
    fn a_running_job_has_a_live_row() {
        let mut a = agent();
        a.on_event(AgentEvent::Jobs(vec![job("j2", SubagentState::Running, JobKind::Subagent)]), W);
        assert!(a.tr.pending.is_empty());
        assert!(live(&a).contains("j2"));
    }

    #[test]
    fn expanding_adds_detail_rows_under_a_running_job() {
        let mut a = agent();
        a.on_event(AgentEvent::Jobs(vec![job("b1", SubagentState::Running, JobKind::Bash)]), W);
        a.on_event(AgentEvent::JobOutput { id: "b1".into(), tail: "compiling\n".into() }, W);
        let rows = |a: &Agent| a.live_lines(80, ' ', &Keymap::defaults()).0.len();
        let collapsed = rows(&a);
        a.set_default_fold(Fold::Expanded);
        assert!(rows(&a) > collapsed);
        assert!(live(&a).contains("compiling"));
    }

    #[test]
    fn the_marked_job_shows_the_marker_and_its_keys() {
        let mut a = agent();
        let jobs = ["a", "b"].map(|n| job(n, SubagentState::Running, JobKind::Bash)).to_vec();
        a.on_event(AgentEvent::Jobs(jobs), W);
        a.focus_job(1);
        assert!(live(&a).contains("▸") && live(&a).contains("k cancel"), "{}", live(&a));
    }

    fn approval(tool: &str, body: &str) -> ApprovalRequest {
        ApprovalRequest {
            tool: tool.into(),
            call_id: "c1".into(),
            title: format!("{tool}: {body}"),
            reason: "ask mode: bash needs approval".into(),
            body: body.into(),
            from: None,
            grant: Some(mu_base::permissions::Grant {
                tool: tool.into(),
                patterns: vec!["touch *".into()],
                wider: vec![
                    mu_base::permissions::GrantWidth {
                        label: "its directory".into(),
                        patterns: vec!["touch dir/*".into()],
                    },
                    mu_base::permissions::GrantWidth { label: "everything".into(), patterns: vec!["touch /*".into()] },
                ],
            }),
            models: Vec::new(),
            secret: None,
        }
    }

    fn open_approval(app: &mut App, req: ApprovalRequest) -> oneshot::Receiver<ApprovalDecision> {
        let (tx, rx) = oneshot::channel();
        app.on_agent(AgentEvent::Approve { request: req, reply: tx });
        rx
    }

    fn press(app: &mut App, code: crossterm::event::KeyCode) {
        app.overlay_key(mu_testutil::key(code));
    }

    #[test]
    fn an_approval_opens_and_y_enter_allows_once() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut rx = open_approval(&mut app, approval("bash", "touch a.txt"));
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))));
        press(&mut app, crossterm::event::KeyCode::Char('y'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert!(app.dialogs.shown.is_none());
        assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Allow { scope: ApprovalScope::Once, note: None, .. })));
        let line = format!("answered on {}: allow once", mu_common::host::name());
        assert!(super::super::keys::tests::transcript_text(&app).contains(&line), "the answer leaves a line");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_answer_from_another_client_closes_the_dialog_and_prints_who_answered() {
        use mu_base::wire::{ClientAdapter, Incoming, WireEvent};
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let (out, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let adapter = ClientAdapter::new(out);
        let feed = |app: &mut App, w: WireEvent| match adapter.incoming(w) {
            Incoming::Event(e) => app.on_agent(e),
            Incoming::Skip => {}
            _ => panic!("not an event"),
        };
        feed(&mut app, WireEvent::Approve { id: 3, request: approval("bash", "touch a.txt") });
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))));
        let answered = WireEvent::Answered {
            id: 3,
            approval: true,
            summary: "bash: touch a.txt".into(),
            host: "devbox".into(),
            answer: "deny".into(),
        };
        feed(&mut app, answered);
        assert!(super::super::keys::tests::transcript_text(&app).contains("answered on devbox: deny"));
        // The request's reply handle is closed when the runtime next runs; the next event closes the dialog.
        tokio::task::yield_now().await;
        feed(&mut app, WireEvent::Event(AgentEvent::Notice("x".into())));
        assert!(app.dialogs.shown.is_none(), "the request was answered elsewhere");
        assert!(sent.try_recv().is_err(), "the agent is not told: it answered");
    }

    #[test]
    fn a_model_row_answers_yes_on_that_model_and_no_stays_last() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut req = approval("enter_mode", "plan");
        req.grant = None;
        req.models = ["@smol", "@slow"]
            .map(|s| mu_base::permissions::ModelChoice {
                label: format!("Yes, on {s}"),
                detail: "a/b".into(),
                selector: s.into(),
            })
            .to_vec();
        let mut rx = open_approval(&mut app, req.clone());
        press(&mut app, crossterm::event::KeyCode::Char('3'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        match rx.try_recv() {
            Ok(ApprovalDecision::Allow { scope: ApprovalScope::Once, model: Some(m), .. }) => assert_eq!(m, "@slow"),
            other => panic!("expected yes on @slow, got {other:?}"),
        }
        let mut rx = open_approval(&mut app, req.clone());
        press(&mut app, crossterm::event::KeyCode::Char('y'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert!(
            matches!(rx.try_recv(), Ok(ApprovalDecision::Allow { model: None, .. })),
            "plain yes keeps the default"
        );
        let mut rx = open_approval(&mut app, req);
        press(&mut app, crossterm::event::KeyCode::Char('n'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Deny { note: None })));
    }

    #[test]
    fn a_width_then_a_scope_grants_the_directory() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        // Widths: once, the exact call, its directory, everything, then No.
        let mut rx = open_approval(&mut app, approval("bash", "touch a.txt"));
        press(&mut app, crossterm::event::KeyCode::Char('3'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))), "the scope step comes next");
        press(&mut app, crossterm::event::KeyCode::Char('1'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        match rx.try_recv() {
            Ok(ApprovalDecision::Allow { scope: ApprovalScope::Session, patterns: Some(p), .. }) => {
                assert_eq!(p, ["touch dir/*"])
            }
            other => panic!("expected the session's directory, got {other:?}"),
        }
    }

    #[test]
    fn a_typed_pattern_is_asked_for_and_grants_what_it_names() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut rx = open_approval(&mut app, approval("bash", "touch a.txt"));
        press(&mut app, crossterm::event::KeyCode::Char('e'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        press(&mut app, crossterm::event::KeyCode::Char('2'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        match rx.try_recv() {
            Ok(ApprovalDecision::Allow { scope: ApprovalScope::Project, patterns: Some(p), .. }) => {
                assert_eq!(p, ["touch dir/*"], "the prefill is kept when it is submitted untouched")
            }
            other => panic!("expected the project scope for the typed pattern, got {other:?}"),
        }
    }

    #[test]
    fn esc_at_the_scope_step_goes_back_to_the_widths() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut rx = open_approval(&mut app, approval("bash", "touch a.txt"));
        press(&mut app, crossterm::event::KeyCode::Char('3'));
        press(&mut app, crossterm::event::KeyCode::Enter);
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))), "back on the widths, nothing answered");
        assert!(rx.try_recv().is_err());
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Deny { note: None })), "Esc on the widths denies");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_pending_list_without_the_request_closes_its_dialog_through_the_wire() {
        use mu_base::wire::{ClientAdapter, Incoming, WireEvent};
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let (out, mut sent) = tokio::sync::mpsc::unbounded_channel();
        let adapter = ClientAdapter::new(out);
        let feed = |app: &mut App, w: WireEvent| match adapter.incoming(w) {
            Incoming::Event(e) => app.on_agent(e),
            Incoming::Skip => {}
            _ => panic!("not an event"),
        };
        feed(&mut app, WireEvent::Approve { id: 7, request: approval("bash", "touch a.txt") });
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))));

        feed(&mut app, WireEvent::Pending { ids: vec![7] });
        tokio::task::yield_now().await;
        feed(&mut app, WireEvent::Event(AgentEvent::Notice("x".into())));
        assert!(
            matches!(app.dialogs.shown, Some(Overlay::Approve(_))),
            "a request the agent still waits on stays open"
        );

        feed(&mut app, WireEvent::Pending { ids: vec![] });
        tokio::task::yield_now().await;
        feed(&mut app, WireEvent::Event(AgentEvent::Notice("y".into())));
        assert!(app.dialogs.shown.is_none(), "a request the agent forgot closes its dialog");
        assert!(sent.try_recv().is_err(), "and the agent is not told: it no longer has the request");
    }

    #[test]
    fn n_then_a_note_denies_with_the_reason() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut rx = open_approval(&mut app, approval("write", "b.txt"));
        press(&mut app, crossterm::event::KeyCode::Char('n'));
        press(&mut app, crossterm::event::KeyCode::Tab);
        for c in "why".chars() {
            press(&mut app, crossterm::event::KeyCode::Char(c));
        }
        press(&mut app, crossterm::event::KeyCode::Enter);
        assert!(app.dialogs.shown.is_none());
        match rx.try_recv() {
            Ok(ApprovalDecision::Deny { note: Some(n) }) => assert_eq!(n, "why"),
            other => panic!("expected a deny with a note, got {other:?}"),
        }
    }

    #[test]
    fn a_second_approval_waits_until_the_first_is_answered() {
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut first = open_approval(&mut app, approval("bash", "touch a.txt"));
        let mut second = open_approval(&mut app, approval("bash", "touch b.txt"));
        assert_eq!(app.dialogs.approvals_len(), 1);
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))), "the queued one takes over");
        assert!(matches!(first.try_recv(), Ok(ApprovalDecision::Deny { note: None })));
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert!(app.dialogs.shown.is_none() && app.dialogs.approvals_len() == 0);
        assert!(matches!(second.try_recv(), Ok(ApprovalDecision::Deny { note: None })));
    }

    #[test]
    fn a_picker_opened_over_an_approval_waits_and_the_approval_is_not_answered() {
        use crate::widgets::picker::Picker;
        use crate::widgets::select::Select;
        let mut app = test_app(std::env::temp_dir().join("mu-approve-history.jsonl"));
        let mut rx = open_approval(&mut app, approval("bash", "touch a.txt"));
        let picker = || Overlay::Logout { pick: Picker::placeholder(vec![], |items| Select::new("t", items)) };
        app.open_overlay(picker());
        app.open_overlay(picker());
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))), "the approval stays on screen");
        assert_eq!(app.dialogs.parked_len(), 1, "one picker per kind is kept");
        assert!(rx.try_recv().is_err(), "the approval is unanswered");
        press(&mut app, crossterm::event::KeyCode::Esc);
        assert!(matches!(app.dialogs.shown, Some(Overlay::Logout { .. })), "the queued picker opens next");
        assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Deny { note: None })));
    }

    #[test]
    fn a_cwd_event_moves_the_app_and_reloads_the_hosts_context_with_either_host() {
        for deferred in [false, true] {
            let mut app = test_app(std::env::temp_dir().join("mu-cwd-history.jsonl"));
            let mut rx = with_host(&mut app, deferred);
            let dir = std::env::temp_dir().join(format!("mu-cwd-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            super::super::keys::tests::in_local(async {
                app.on_agent(AgentEvent::Cwd(dir.clone()));
                assert_eq!(app.cwd, dir);
                assert!(app.prompt.commands.is_empty(), "the list is rebuilt once the context is loaded");
                // The switch's answer asks for the completion list; a host may answer that inline or as a second message.
                while app.prompt.commands.is_empty() {
                    let m = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
                    app.on_ui(m);
                }
            });
            assert!(!app.prompt.commands.is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_cwd_event_for_the_directory_already_held_asks_nothing_of_the_host() {
        let mut app = test_app(std::env::temp_dir().join("mu-cwd-same-history.jsonl"));
        let mut rx = with_host(&mut app, true);
        app.on_agent(AgentEvent::Cwd(app.cwd.clone()));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn cd_sends_the_directory_and_bare_cd_shows_the_current_one() {
        use super::super::keys::tests::{test_app_with_commands, transcript_text};
        use mu_base::events::Command;
        let (mut app, mut cmds) = test_app_with_commands(std::env::temp_dir().join("mu-cd-history.jsonl"));
        app.cwd = PathBuf::from("/work/here");
        app.submit("/cd /elsewhere".into(), false);
        assert!(matches!(cmds.try_recv(), Ok(Command::SetCwd(p)) if p == std::path::Path::new("/elsewhere")));
        app.submit("/cd sub".into(), false);
        assert!(matches!(cmds.try_recv(), Ok(Command::SetCwd(p)) if p == std::path::Path::new("/work/here/sub")));
        app.submit("/cd".into(), false);
        assert!(cmds.try_recv().is_err());
        assert!(transcript_text(&app).contains("/work/here"));
    }

    #[test]
    fn retry_sends_the_retry_command_and_echoes_nothing() {
        use super::super::keys::tests::{test_app_with_commands, transcript_text};
        use mu_base::events::Command;
        let (mut app, mut cmds) = test_app_with_commands(std::env::temp_dir().join("mu-retry-history.jsonl"));
        app.submit("/retry".into(), false);
        assert!(matches!(cmds.try_recv(), Ok(Command::Retry)));
        assert!(!app.agent.running, "the agent's turn start marks it running");
        assert!(!transcript_text(&app).contains("retry"), "the command leaves no line behind");
    }

    fn subagent_session(cost: f64) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mu-subcost-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("2026-01-01T00-00-01-000Z_kid.jsonl");
        let reply = json!({"role":"assistant","content":[],"usage":{"input":1,"output":1,"cacheRead":0,
            "cacheWrite":0,"totalTokens":2,"cost":{"total":cost}},"stopReason":"stop","timestamp":1});
        let entry = json!({"type":"message","id":"a","parentId":null,"message":reply});
        std::fs::write(&path, format!("{{\"type\":\"session\",\"id\":\"kid\"}}\n{entry}\n")).unwrap();
        path
    }

    fn with_host(app: &mut App, deferred: bool) -> tokio::sync::mpsc::UnboundedReceiver<UiMsg> {
        use crate::host::{Deferred, local::LocalHost};
        use std::rc::Rc;
        let local = LocalHost::new(app.services.providers.clone(), app.ctx.clone(), app.plugins.clone(), "/".into());
        app.host = if deferred { Rc::new(Deferred(local)) } else { Rc::new(local) };
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        app.ui_tx = tx;
        rx
    }

    #[test]
    fn a_finished_subagents_cost_is_read_through_the_host_with_either_host() {
        for deferred in [false, true] {
            let mut app = test_app(std::env::temp_dir().join("mu-subcost-history.jsonl"));
            let mut rx = with_host(&mut app, deferred);
            let row = SubagentStatus {
                session: Some(subagent_session(0.25)),
                state: SubagentState::Done,
                ..job("scout", SubagentState::Done, JobKind::Subagent)
            };
            super::super::keys::tests::in_local(async {
                // The finish is seen first: its row opens, and the read of its session closes it.
                app.on_agent(AgentEvent::Jobs(vec![row]));
                while !pending(&app.agent).contains("0.25") {
                    let m = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
                    app.on_ui(m);
                }
            });
        }
    }

    #[test]
    fn the_subagent_spend_comes_back_through_the_host_and_one_read_is_out_at_a_time() {
        use mu_base::events::AgentEvent;
        let kid = subagent_session(0.25);
        let root = kid.with_file_name("2026-01-01T00-00-00-000Z_root.jsonl");
        std::fs::write(&root, "{\"type\":\"session\",\"id\":\"root\"}\n").unwrap();
        let mut app = test_app(std::env::temp_dir().join("mu-spend-history.jsonl"));
        let mut rx = with_host(&mut app, true);
        let child = SubagentStatus {
            session: Some(kid),
            state: SubagentState::Done,
            ..job("scout", SubagentState::Done, JobKind::Subagent)
        };
        super::super::keys::tests::in_local(async {
            let status =
                StatusSnapshot { session_path: Some(root.to_string_lossy().into_owned()), ..Default::default() };
            app.on_agent(AgentEvent::Status(status));
            assert!(app.agent.spend.asked, "the read is out");
            app.on_agent(AgentEvent::Jobs(vec![child]));
            while app.agent.subagent_cost == 0.0 {
                let m = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
                app.on_ui(m);
            }
        });
        assert!((app.agent.subagent_cost - 0.25).abs() < 1e-9);
        assert!(!app.agent.spend.asked);
    }

    #[test]
    fn command_secret_approval_masks_input_and_sends_secret_once() {
        use crossterm::event::KeyCode;
        let mut app = test_app(std::env::temp_dir().join("mu-secret-approve.jsonl"));
        let mut req = approval("bash", "gh pr checks 482");
        req.grant = None;
        req.secret = Some(Box::new(mu_base::permissions::SecretRequest {
            label: "GitHub token".into(),
            env: "GH_TOKEN".into(),
            cwd: "~/code/web".into(),
            host: "devbox".into(),
        }));
        let mut rx = open_approval(&mut app, req);
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))));
        // Empty Enter does not submit.
        press(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_err(), "empty enter must not submit");
        assert!(matches!(app.dialogs.shown, Some(Overlay::Approve(_))));
        // Type a secret and verify it is masked in the overlay.
        for c in "s3cr3t!".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        if let Some(Overlay::Approve(a)) = &app.dialogs.shown {
            assert!(a.select().text.masked, "secret input is masked");
        }
        press(&mut app, KeyCode::Enter);
        match rx.try_recv() {
            Ok(ApprovalDecision::Allow { scope: ApprovalScope::Once, secret: Some(s), .. }) => {
                assert_eq!(s.expose(), "s3cr3t!");
            }
            other => panic!("expected Allow with secret, got {other:?}"),
        }
        assert!(app.dialogs.shown.is_none());
    }
}
