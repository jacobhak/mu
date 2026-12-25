//! ACP v2 wire adapter: translates between mu's agent state/events and `v2::schema` types,
//! and owns v2-specific session state (prompt queue, message IDs, display terminals, background
//! work list, and cancellable client requests).

use super::commands;
use super::shared::{
    self, ListedSession, PlanRowStatus, answers_from_map, approval_decision_by_id, approval_options_for,
    bash_exit_code, elicitation_message, job_id, job_text, mode_id, modes, offered_actions, plan_rows, raw_output_json,
    review_choice_by_id, tool_kind_str, tool_paths, tool_title,
};
use agent_client_protocol::{Client, Error, ErrorCode, v2};
use base64::Engine;
use mu_agent::agent::{SystemPromptMode, SystemPromptOverride};
use mu_base::events::{
    ActionChoice, AgentEvent, Answer, AskQuestion, JobKind, ReviewRequest, SubagentState, SubagentStatus,
};
use mu_base::message::{Image, UserInput};
use mu_base::models::Thinking;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_base::roles;
use mu_base::text::truncate_text;
use mu_base::tool::FileChange;
use mu_provider::model::pricing;
use mu_provider::provider::client::Providers;
use mu_tools::context::Context;
use mu_tools::mcp::config::McpServer;
use serde_json::json;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;
use v2::schema as s;

const PLAN_ID: &str = "todos";

pub(super) fn session_not_found(sid: &str) -> Error {
    Error::new(ErrorCode::RESOURCE_NOT_FOUND, "session not found").data(json!({"sessionId": sid}))
}

pub(super) fn initialize_response() -> s::InitializeResponse {
    let session_caps = s::SessionCapabilities::new()
        .prompt(
            s::PromptCapabilities::new()
                .image(s::PromptImageCapabilities::new())
                .embedded_context(s::PromptEmbeddedContextCapabilities::new()),
        )
        .mcp(s::McpCapabilities::new().stdio(s::McpStdioCapabilities::new()).http(s::McpHttpCapabilities::new()))
        .delete(s::SessionDeleteCapabilities::new())
        .system_prompt(s::SessionSystemPromptCapabilities::new());
    let caps = s::AgentCapabilities::new().session(session_caps);
    s::InitializeResponse::new(
        agent_client_protocol::schema::ProtocolVersion::V2,
        s::Implementation::new("mu", env!("CARGO_PKG_VERSION")).title("mu"),
    )
    .capabilities(caps)
}

pub(super) fn send_update(cx: &v2::ConnectionTo<Client>, sid: &str, update: s::SessionUpdate) {
    let _ = cx.send_notification(s::UpdateSessionNotification::new(s::SessionId::new(sid), update));
}

pub(super) fn notice(cx: &v2::ConnectionTo<Client>, sid: &str, severity: s::NoticeSeverity, msg: String) {
    send_update(cx, sid, s::SessionUpdate::Notice(s::Notice::new(severity, msg)));
}

pub(super) fn config_options(
    ctx: &Context,
    providers: &Providers,
    models: &[String],
    cur_model: &str,
    (cur_thinking, persistent): (&str, bool),
    cur_mode: Option<&str>,
) -> Vec<s::SessionConfigOption> {
    let agents: Vec<(&str, &[String])> = ctx.agents.iter().map(|a| (a.name.as_str(), a.model.as_slice())).collect();
    let mut model_opts: Vec<s::SessionConfigSelectOption> = roles::views(&providers.cfg(), &agents)
        .into_iter()
        .filter_map(|r| {
            let v = r.value.as_ref()?;
            let name = format!("@{}", r.name);
            Some(s::SessionConfigSelectOption::new(name.clone(), name).description(format!("{} · {v}", r.purpose)))
        })
        .collect();
    model_opts.extend(models.iter().map(|m| s::SessionConfigSelectOption::new(m.clone(), pricing::display_name(m))));
    let levels: Vec<s::SessionConfigSelectOption> =
        Thinking::levels(persistent).iter().map(|n| s::SessionConfigSelectOption::new(*n, *n)).collect();
    let mode_opts: Vec<s::SessionConfigSelectOption> = modes(ctx)
        .into_iter()
        .map(|(id, name, d)| s::SessionConfigSelectOption::new(id, name).description(d))
        .collect();
    let current = mode_id(cur_mode).to_string();
    vec![
        s::SessionConfigOption::select("mode", "Mode", current, mode_opts)
            .category(s::SessionConfigOptionCategory::Mode),
        s::SessionConfigOption::select("model", "Model", cur_model.to_string(), model_opts)
            .category(s::SessionConfigOptionCategory::Model),
        s::SessionConfigOption::select("thinking", "Thinking", cur_thinking.to_string(), levels)
            .category(s::SessionConfigOptionCategory::ThoughtLevel),
    ]
}

pub(super) fn available_commands(ctx: &Context) -> Vec<s::AvailableCommand> {
    commands::available(ctx)
        .into_iter()
        .map(|c| {
            let mut cmd = s::Command::new(c.name, c.description);
            if let Some(h) = c.hint {
                cmd = cmd.input(s::AvailableCommandInput::Text(s::TextCommandInput::new(h)));
            }
            s::AvailableCommand::Command(cmd)
        })
        .collect()
}

pub(super) fn list_response(rows: Vec<ListedSession>, next: Option<String>) -> s::ListSessionsResponse {
    let sessions: Vec<s::SessionInfo> = rows
        .into_iter()
        .filter_map(|r| {
            if !r.cwd.is_absolute() {
                return None;
            }
            let mut info = s::SessionInfo::new(r.id, s::AbsolutePath::from(r.cwd)).updated_at(r.updated_at);
            if let Some(t) = r.title {
                info = info.title(t);
            }
            Some(info)
        })
        .collect();
    let mut resp = s::ListSessionsResponse::new(sessions);
    if let Some(c) = next {
        resp = resp.next_cursor(s::SessionListCursor::new(c));
    }
    resp
}

pub(super) fn parse_mcp_servers(servers: Vec<s::McpServer>) -> Result<Vec<McpServer>, Error> {
    let mut out = Vec::with_capacity(servers.len());
    for srv in servers {
        match srv {
            s::McpServer::Stdio(m) => {
                let env = m.env.into_iter().map(|e| (e.name, e.value)).collect();
                out.push(shared::stdio_mcp_server(
                    m.name,
                    m.command.0.as_path().to_string_lossy().into_owned(),
                    m.args,
                    env,
                ));
            }
            s::McpServer::Http(m) => {
                let headers = m.headers.into_iter().map(|h| (h.name, h.value)).collect();
                out.push(shared::http_mcp_server(m.name, m.url, headers));
            }
            _ => {
                return Err(Error::invalid_params().data("unsupported MCP transport"));
            }
        }
    }
    Ok(out)
}

pub(super) fn parse_system_prompt(sp: Option<s::SystemPrompt>) -> Result<Option<SystemPromptOverride>, Error> {
    let Some(sp) = sp else { return Ok(None) };
    let mode = match sp.mode {
        s::SystemPromptMode::Append => SystemPromptMode::Append,
        s::SystemPromptMode::Override => SystemPromptMode::Override,
        _ => return Err(Error::invalid_params().data("unsupported systemPrompt mode")),
    };
    let content = flatten_blocks(&sp.content).text;
    Ok(Some(SystemPromptOverride { mode, content }))
}

pub(super) fn flatten_blocks(blocks: &[s::ContentBlock]) -> UserInput {
    let mut parts: Vec<String> = Vec::new();
    let mut images = Vec::new();
    for b in blocks {
        match b {
            s::ContentBlock::Text(t) => parts.push(t.text.clone()),
            s::ContentBlock::Image(img) => images.push(mu_base::image::externalize(Image {
                data: img.data.clone(),
                mime_type: img.mime_type.0.to_string(),
                ..Default::default()
            })),
            s::ContentBlock::Resource(r) => match &r.resource {
                s::EmbeddedResourceResource::TextResourceContents(t) => {
                    parts.push(format!("<resource uri=\"{}\">\n{}\n</resource>", t.uri, t.text));
                }
                s::EmbeddedResourceResource::BlobResourceContents(b) => {
                    parts.push(format!("[binary resource {}]", b.uri));
                }
                _ => {}
            },
            s::ContentBlock::ResourceLink(l) => {
                let name = if l.name.is_empty() { l.uri.as_str() } else { l.name.as_str() };
                parts.push(format!("[{name}]({})", l.uri));
            }
            _ => {}
        }
    }
    UserInput { text: parts.join("\n\n"), images, ..Default::default() }
}

/// A prompt received while foreground work is active, held in FIFO order until the turn ends.
pub(super) struct HeldPrompt {
    pub responder: v2::Responder<s::PromptResponse>,
    pub raw_blocks: Vec<s::ContentBlock>,
    pub input: UserInput,
}

/// Tracks a background job reported to a v2 client.
struct BgJob {
    kind: JobKind,
    state: SubagentState,
    tail: String,
}

/// Per-session ACP v2 state.
#[derive(Default)]
pub(super) struct SessionV2 {
    pub active_turn: bool,
    pub held: VecDeque<HeldPrompt>,
    next_msg_id: u64,
    agent_msg: Option<s::MessageId>,
    thought_msg: Option<s::MessageId>,
    plan_active: bool,
    /// Active foreground bash tool call ids -> terminal ids (`term:<call_id>`).
    fg_terminals: HashMap<String, String>,
    /// Background jobs reported as terminals (bash) or tool calls (subagents).
    bg_jobs: HashMap<String, BgJob>,
    /// In-flight client requests (permissions / elicitation) that must be cancelled on cancel/close.
    pending_reqs: HashSet<s::RequestId>,
}

impl SessionV2 {
    pub fn next_message_id(&mut self) -> s::MessageId {
        self.next_msg_id += 1;
        s::MessageId::new(format!("msg-{}", self.next_msg_id))
    }

    pub fn agent_message_id(&mut self) -> s::MessageId {
        if let Some(id) = &self.agent_msg {
            return id.clone();
        }
        let id = self.next_message_id();
        self.agent_msg = Some(id.clone());
        id
    }

    pub fn thought_message_id(&mut self) -> s::MessageId {
        if let Some(id) = &self.thought_msg {
            return id.clone();
        }
        let id = self.next_message_id();
        self.thought_msg = Some(id.clone());
        id
    }

    pub fn reset_block(&mut self) {
        self.agent_msg = None;
        self.thought_msg = None;
    }

    pub fn background_list(&self) -> Vec<s::BackgroundWork> {
        let mut names: Vec<&String> =
            self.bg_jobs.iter().filter(|(_, j)| j.state.is_active()).map(|(k, _)| k).collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let id = job_id(name);
                match self.bg_jobs[name].kind {
                    JobKind::Bash => s::BackgroundWork::Terminal(s::BackgroundTerminal::new(id)),
                    JobKind::Subagent => s::BackgroundWork::ToolCall(s::BackgroundToolCall::new(id)),
                }
            })
            .collect()
    }

    pub fn state_running(&self) -> s::SessionUpdate {
        s::SessionUpdate::StateUpdate(s::StateUpdate::Running(
            s::RunningStateUpdate::new().background(self.background_list()),
        ))
    }

    pub fn state_requires_action(&self) -> s::SessionUpdate {
        s::SessionUpdate::StateUpdate(s::StateUpdate::RequiresAction(
            s::RequiresActionStateUpdate::new().background(self.background_list()),
        ))
    }

    pub fn state_idle(&self, stop_reason: Option<s::StopReason>) -> s::SessionUpdate {
        let mut u = s::IdleStateUpdate::new().background(self.background_list());
        if let Some(r) = stop_reason {
            u = u.stop_reason(r);
        }
        s::SessionUpdate::StateUpdate(s::StateUpdate::Idle(u))
    }

    pub fn current_state_update(&self) -> s::SessionUpdate {
        if !self.pending_reqs.is_empty() {
            self.state_requires_action()
        } else if self.active_turn {
            self.state_running()
        } else {
            self.state_idle(None)
        }
    }

    pub fn track_client_req(&mut self, cx: &v2::ConnectionTo<Client>, sid: &str, req_id: s::RequestId) {
        let was_empty = self.pending_reqs.is_empty();
        self.pending_reqs.insert(req_id);
        if was_empty {
            send_update(cx, sid, self.state_requires_action());
        }
    }

    pub fn finish_client_req(&mut self, cx: &v2::ConnectionTo<Client>, sid: &str, req_id: &s::RequestId) {
        if self.pending_reqs.remove(req_id) && self.pending_reqs.is_empty() {
            send_update(cx, sid, self.current_state_update());
        }
    }

    pub fn cancel_pending_client_reqs(&mut self, cx: &v2::ConnectionTo<Client>) {
        for req_id in self.pending_reqs.drain() {
            let _ = cx.send_notification(s::CancelRequestNotification::new(req_id));
        }
    }

    pub fn cancel_held_prompts(&mut self) {
        while let Some(held) = self.held.pop_front() {
            let _ = held.responder.respond_with_error(Error::request_cancelled());
        }
    }

    pub fn cancel_held_by_id(&mut self, id: &s::RequestId) -> bool {
        if let Some(pos) = self.held.iter().position(|h| h.responder.id() == id)
            && let Some(held) = self.held.remove(pos)
        {
            let _ = held.responder.respond_with_error(Error::request_cancelled());
            return true;
        }
        false
    }

    /// Returns the job name if `tool_call_id` refers to an active cancellable background job.
    pub fn cancellable_tool_call(&self, tool_call_id: &str) -> Option<String> {
        let name = tool_call_id.strip_prefix("job:")?;
        self.bg_jobs.get(name).filter(|j| j.state.is_active()).map(|_| name.to_string())
    }

    /// Returns the job name if `terminal_id` refers to an active cancellable background bash job.
    pub fn cancellable_terminal(&self, terminal_id: &str) -> Option<String> {
        let name = terminal_id.strip_prefix("job:")?;
        self.bg_jobs.get(name).filter(|j| j.kind == JobKind::Bash && j.state.is_active()).map(|_| name.to_string())
    }

    pub fn on_tool_output(&mut self, id: &str, chunk: &str, cwd: &Path) -> Option<s::SessionUpdate> {
        let redacted = mu_base::secrets::redact(chunk, cwd).text;
        if redacted.is_empty() {
            return None;
        }
        if let Some(term_id) = self.fg_terminals.get(id) {
            let data = base64::engine::general_purpose::STANDARD.encode(redacted.as_bytes());
            return Some(s::SessionUpdate::TerminalOutputChunk(s::TerminalOutputChunk::new(term_id.clone(), data)));
        }
        Some(s::SessionUpdate::ToolCallContentChunk(s::ToolCallContentChunk::new(id, text_content(redacted))))
    }

    pub fn on_jobs(&mut self, list: &[SubagentStatus], cwd: &Path) -> Vec<s::SessionUpdate> {
        let mut out = Vec::new();
        let before_bg = self.background_list();
        for j in list {
            let id = job_id(&j.name);
            let prev = self.bg_jobs.get(&j.name).map(|b| b.state.clone());
            let active = j.state.is_active();
            if prev.is_none() {
                let title = match j.kind {
                    JobKind::Subagent => format!("subagent {} ({})", j.name, j.agent),
                    JobKind::Bash => format!("bash job {}: {}", j.name, truncate_text(&j.task, 80)),
                };
                let name = if j.kind == JobKind::Bash { "bash" } else { "task" };
                let kind = if j.kind == JobKind::Bash { s::ToolKind::Execute } else { s::ToolKind::Other };
                let mut tc = s::ToolCallUpdate::new(id.clone())
                    .name(name)
                    .title(title)
                    .kind(kind)
                    .status(job_status(&j.state))
                    .raw_input(json!({"agent": j.agent, "task": j.task, "cwd": j.cwd}));
                if active {
                    tc = tc.capabilities(s::ToolCallCapabilities::new().cancel(s::ToolCallCancelCapabilities::new()));
                }
                if j.kind == JobKind::Bash {
                    let mut tu = s::TerminalUpdate::new(id.clone()).command(j.task.clone());
                    if j.cwd.is_absolute() {
                        tu = tu.cwd(s::AbsolutePath::from(j.cwd.clone()));
                    }
                    if active {
                        tu = tu
                            .capabilities(s::TerminalCapabilities::new().cancel(s::TerminalCancelCapabilities::new()));
                    }
                    out.push(s::SessionUpdate::TerminalUpdate(tu));
                    tc = tc.content(vec![s::ToolCallContent::Terminal(s::Terminal::new(id.clone()))]);
                }
                out.push(s::SessionUpdate::ToolCallUpdate(tc));
            }
            match j.state {
                SubagentState::Queued => {}
                SubagentState::Running => {
                    if prev == Some(SubagentState::Queued) {
                        out.push(s::SessionUpdate::ToolCallUpdate(
                            s::ToolCallUpdate::new(id.clone()).status(job_status(&j.state)),
                        ));
                    }
                    if j.kind == JobKind::Subagent {
                        let text = job_text(j);
                        if !text.is_empty() {
                            out.push(s::SessionUpdate::ToolCallUpdate(
                                s::ToolCallUpdate::new(id.clone()).content(vec![text_content(text)]),
                            ));
                        }
                    }
                }
                _ if prev.as_ref() != Some(&j.state) => {
                    let mut tc = s::ToolCallUpdate::new(id.clone()).status(job_status(&j.state)).capabilities(None);
                    if j.kind == JobKind::Bash {
                        let code = if j.state == SubagentState::Done { 0 } else { 1 };
                        let mut tu = s::TerminalUpdate::new(id.clone())
                            .exit_status(s::TerminalExitStatus::new().exit_code(code))
                            .capabilities(None);
                        if let Some(tail) = self.bg_jobs.get(&j.name).map(|b| &b.tail).filter(|t| !t.is_empty()) {
                            let red = mu_base::secrets::redact(tail, cwd).text;
                            let data = base64::engine::general_purpose::STANDARD.encode(red.as_bytes());
                            tu = tu.output(s::TerminalOutput::new(data));
                        }
                        out.push(s::SessionUpdate::TerminalUpdate(tu));
                    } else {
                        let text = job_text(j);
                        if !text.is_empty() {
                            tc = tc.content(vec![text_content(text)]);
                        }
                    }
                    out.push(s::SessionUpdate::ToolCallUpdate(tc));
                }
                _ => {}
            }
            let tail = self.bg_jobs.get(&j.name).map(|b| b.tail.clone()).unwrap_or_default();
            self.bg_jobs.insert(j.name.clone(), BgJob { kind: j.kind, state: j.state.clone(), tail });
        }
        let after_bg = self.background_list();
        if after_bg != before_bg {
            out.push(self.current_state_update());
        }
        out
    }

    pub fn on_job_output(&mut self, name: &str, tail: String, cwd: &Path) -> Option<s::SessionUpdate> {
        let job = self.bg_jobs.get_mut(name).filter(|j| j.state.is_active())?;
        if job.tail == tail {
            return None;
        }
        let prev_len = job.tail.len();
        let appended = tail.starts_with(&job.tail).then(|| &tail[prev_len..]);
        let id = job_id(name);
        let update = if job.kind == JobKind::Bash {
            if let Some(delta) = appended {
                let red = mu_base::secrets::redact(delta, cwd).text;
                let data = base64::engine::general_purpose::STANDARD.encode(red.as_bytes());
                s::SessionUpdate::TerminalOutputChunk(s::TerminalOutputChunk::new(id, data))
            } else {
                let red = mu_base::secrets::redact(&tail, cwd).text;
                let data = base64::engine::general_purpose::STANDARD.encode(red.as_bytes());
                s::SessionUpdate::TerminalUpdate(s::TerminalUpdate::new(id).output(s::TerminalOutput::new(data)))
            }
        } else {
            let red = mu_base::secrets::redact(&tail, cwd).text;
            s::SessionUpdate::ToolCallUpdate(s::ToolCallUpdate::new(id).content(vec![text_content(red)]))
        };
        job.tail = tail;
        Some(update)
    }

    /// Translates one `AgentEvent` into v2 `SessionUpdate`s. `live` is false while replaying history.
    pub fn translate(&mut self, cwd: &Path, e: AgentEvent, live: bool, mode_tools: &[String]) -> Vec<s::SessionUpdate> {
        match e {
            AgentEvent::UserPrompt { text: t, .. } if !live => {
                self.reset_block();
                let id = self.next_message_id();
                vec![s::SessionUpdate::UserMessageChunk(s::ContentChunk::new(s::ContentBlock::from(t), id))]
            }
            AgentEvent::Text(t) => {
                let id = self.agent_message_id();
                vec![s::SessionUpdate::AgentMessageChunk(s::ContentChunk::new(s::ContentBlock::from(t), id))]
            }
            AgentEvent::Thinking(t) => {
                let id = self.thought_message_id();
                vec![s::SessionUpdate::AgentThoughtChunk(s::ContentChunk::new(s::ContentBlock::from(t), id))]
            }
            AgentEvent::ToolStart { id, name, args, .. } => {
                self.reset_block();
                let paths = tool_paths(cwd, &name, &args);
                let title = tool_title(cwd, &name, &args, &paths);
                let mut out = Vec::new();
                let mut tc = s::ToolCallUpdate::new(id.clone())
                    .name(name.clone())
                    .title(title)
                    .kind(tool_kind(&name, mode_tools))
                    .status(s::ToolCallStatus::InProgress)
                    .raw_input(args.clone());
                if !paths.is_empty() {
                    let locs: Vec<s::ToolCallLocation> = paths
                        .into_iter()
                        .filter(|p| p.is_absolute())
                        .map(|p| s::ToolCallLocation::new(s::AbsolutePath::from(p)))
                        .collect();
                    if !locs.is_empty() {
                        tc = tc.locations(locs);
                    }
                }
                if name == "bash" {
                    let term_id = format!("term:{id}");
                    let cmd = args["command"].as_str().unwrap_or("").to_string();
                    let mut tu = s::TerminalUpdate::new(term_id.clone());
                    if !cmd.is_empty() {
                        tu = tu.command(cmd);
                    }
                    if cwd.is_absolute() {
                        tu = tu.cwd(s::AbsolutePath::from(cwd.to_path_buf()));
                    }
                    out.push(s::SessionUpdate::TerminalUpdate(tu));
                    tc = tc.content(vec![s::ToolCallContent::Terminal(s::Terminal::new(term_id.clone()))]);
                    self.fg_terminals.insert(id, term_id);
                }
                out.push(s::SessionUpdate::ToolCallUpdate(tc));
                out
            }
            AgentEvent::ToolEnd { id, output, .. } => {
                let status = if output.is_error { s::ToolCallStatus::Failed } else { s::ToolCallStatus::Completed };
                let mut out = Vec::new();
                let is_bash_term = self.fg_terminals.remove(&id);
                if let Some(term_id) = is_bash_term {
                    let mut exit = s::TerminalExitStatus::new();
                    if let Some(code) = bash_exit_code(&output) {
                        exit = exit.exit_code(code);
                    }
                    let mut tu = s::TerminalUpdate::new(term_id).exit_status(exit);
                    if !live && !output.text.is_empty() {
                        let red = mu_base::secrets::redact(&output.text, cwd).text;
                        let data = base64::engine::general_purpose::STANDARD.encode(red.as_bytes());
                        tu = tu.output(s::TerminalOutput::new(data));
                    }
                    out.push(s::SessionUpdate::TerminalUpdate(tu));
                    let tc = s::ToolCallUpdate::new(id).status(status).raw_output(raw_output_json(&output));
                    out.push(s::SessionUpdate::ToolCallUpdate(tc));
                    return out;
                }
                let mut content: Vec<s::ToolCallContent> = Vec::new();
                if !output.changes.is_empty()
                    && let Some(diff) = build_diff(cwd, &output.changes)
                {
                    content.push(s::ToolCallContent::Diff(Box::new(diff)));
                }
                if !output.text.is_empty() {
                    content.push(text_content(output.text.clone()));
                }
                let mut tc = s::ToolCallUpdate::new(id).status(status).raw_output(raw_output_json(&output));
                if !content.is_empty() {
                    tc = tc.content(content);
                }
                out.push(s::SessionUpdate::ToolCallUpdate(tc));
                out
            }
            AgentEvent::Todo(v) => {
                let entries: Vec<s::PlanEntry> = plan_rows(&v)
                    .into_iter()
                    .map(|r| {
                        let status = match r.status {
                            PlanRowStatus::Pending => s::PlanEntryStatus::Pending,
                            PlanRowStatus::InProgress => s::PlanEntryStatus::InProgress,
                            PlanRowStatus::Completed => s::PlanEntryStatus::Completed,
                        };
                        s::PlanEntry::new(r.content, s::PlanEntryPriority::Medium, status)
                    })
                    .collect();
                if entries.is_empty() {
                    if self.plan_active {
                        self.plan_active = false;
                        vec![s::SessionUpdate::PlanRemoved(s::PlanRemoved::new(PLAN_ID))]
                    } else {
                        vec![]
                    }
                } else {
                    self.plan_active = true;
                    vec![s::SessionUpdate::PlanUpdate(s::PlanUpdate::new(s::PlanUpdateContent::Items(
                        s::PlanItems::new(PLAN_ID, entries),
                    )))]
                }
            }
            _ => vec![],
        }
    }
}

fn tool_kind(name: &str, mode_tools: &[String]) -> s::ToolKind {
    match tool_kind_str(name, mode_tools) {
        "read" => s::ToolKind::Read,
        "search" => s::ToolKind::Search,
        "edit" => s::ToolKind::Edit,
        "execute" => s::ToolKind::Execute,
        "fetch" => s::ToolKind::Fetch,
        "switch_mode" => s::ToolKind::SwitchMode,
        _ => s::ToolKind::Other,
    }
}

fn job_status(st: &SubagentState) -> s::ToolCallStatus {
    match st {
        SubagentState::Queued => s::ToolCallStatus::Pending,
        SubagentState::Running => s::ToolCallStatus::InProgress,
        SubagentState::Done => s::ToolCallStatus::Completed,
        SubagentState::Failed => s::ToolCallStatus::Failed,
    }
}

fn text_content(t: impl Into<String>) -> s::ToolCallContent {
    s::ToolCallContent::Content(Box::new(s::Content::new(s::ContentBlock::from(t.into()))))
}

pub(super) fn build_diff(cwd: &Path, changes: &[FileChange]) -> Option<s::Diff> {
    let mut diff_changes = Vec::new();
    let mut patch_text = String::new();
    for c in changes {
        let p = PathBuf::from(&c.path);
        if !p.is_absolute() {
            continue;
        }
        let abs = s::AbsolutePath::from(p);
        let op = match (&c.old, &c.new) {
            (None, Some(_)) => s::DiffChangeOperation::Add(s::DiffPathChange::new(abs)),
            (Some(_), None) => s::DiffChangeOperation::Delete(s::DiffPathChange::new(abs)),
            _ => s::DiffChangeOperation::Modify(s::DiffPathChange::new(abs)),
        };
        diff_changes.push(s::DiffChange::new(op).file_type(s::DiffFileType::Text));
        let rel = Path::new(&c.path).strip_prefix(cwd).unwrap_or(Path::new(&c.path)).display().to_string();
        let rel = rel.trim_start_matches('/');
        let old = c.old.as_deref().unwrap_or("");
        let new = c.new.as_deref().unwrap_or("");
        let hunks = mu_tools::tools::diff::unified(old, new);
        if !hunks.is_empty() {
            let from = if c.old.is_none() { "/dev/null".to_string() } else { format!("a/{rel}") };
            let to = if c.new.is_none() { "/dev/null".to_string() } else { format!("b/{rel}") };
            patch_text.push_str(&format!("diff --git a/{rel} b/{rel}\n--- {from}\n+++ {to}\n{hunks}"));
        }
    }
    if diff_changes.is_empty() {
        return None;
    }
    let mut diff = s::Diff::new(diff_changes);
    if !patch_text.is_empty() {
        diff.patch = Some(s::DiffPatch::new(patch_text));
    }
    Some(diff)
}

/// Sends a tool approval request over v2, returning its `RequestId` for cancellation tracking
/// and spawning the response bridge.
pub(super) fn start_approve_tool(
    cx: v2::ConnectionTo<Client>,
    sid: String,
    req: ApprovalRequest,
    reply: oneshot::Sender<ApprovalDecision>,
    on_finish: impl FnOnce(s::RequestId) + 'static,
) -> Option<s::RequestId> {
    if req.secret.is_some() {
        let _ = reply.send(ApprovalDecision::Unavailable);
        return None;
    }
    let options: Vec<s::PermissionOption> = approval_options_for(&req)
        .map(|(id, name, always)| {
            let kind = match (id, always) {
                ("deny", _) => s::PermissionOptionKind::RejectOnce,
                (_, true) => s::PermissionOptionKind::AllowAlways,
                _ => s::PermissionOptionKind::AllowOnce,
            };
            s::PermissionOption::new(id, name, kind)
        })
        .collect();
    let body = format!("{}\n\n{}", req.reason, req.body);
    let tc = s::ToolCallUpdate::new(req.call_id)
        .title(req.title.clone())
        .status(s::ToolCallStatus::Pending)
        .content(vec![text_content(body)]);
    let subject = s::RequestPermissionSubject::ToolCall(Box::new(s::ToolCallPermissionSubject::new(tc)));
    let request = s::RequestPermissionRequest::new(sid, req.title, options).description(req.reason).subject(subject);
    let sent = cx.send_request(request);
    let req_id = sent.id().clone();
    let (tx, rx) = oneshot::channel();
    let _ = sent.on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    let done_id = req_id.clone();
    tokio::task::spawn_local(async move {
        let decision = match rx.await {
            Ok(Ok(resp)) => match resp.outcome {
                s::RequestPermissionOutcome::Selected(sel) => approval_decision_by_id(Some(sel.option_id.0.as_ref())),
                _ => ApprovalDecision::Deny { note: None },
            },
            _ => ApprovalDecision::Deny { note: None },
        };
        on_finish(done_id);
        let _ = reply.send(decision);
    });
    Some(req_id)
}

pub(super) fn start_review(
    cx: v2::ConnectionTo<Client>,
    sid: String,
    call_id: String,
    req: ReviewRequest,
    reply: oneshot::Sender<ActionChoice>,
    on_finish: impl FnOnce(s::RequestId) + 'static,
) -> s::RequestId {
    let options: Vec<s::PermissionOption> = offered_actions(&req)
        .into_iter()
        .map(|a| {
            let kind =
                if a.approves { s::PermissionOptionKind::AllowOnce } else { s::PermissionOptionKind::RejectOnce };
            s::PermissionOption::new(a.id.clone(), a.label.clone(), kind)
        })
        .collect();
    let title = format!("{}: {}", req.header, req.title);
    let tc = s::ToolCallUpdate::new(call_id)
        .title(title.clone())
        .kind(s::ToolKind::SwitchMode)
        .status(s::ToolCallStatus::Pending)
        .content(vec![text_content(req.content.clone())]);
    let subject = s::RequestPermissionSubject::ToolCall(Box::new(s::ToolCallPermissionSubject::new(tc)));
    let request = s::RequestPermissionRequest::new(sid, title, options).subject(subject);
    let sent = cx.send_request(request);
    let req_id = sent.id().clone();
    let (tx, rx) = oneshot::channel();
    let _ = sent.on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    let done_id = req_id.clone();
    tokio::task::spawn_local(async move {
        let outcome = rx.await;
        on_finish(done_id);
        if let Ok(Ok(resp)) = outcome
            && let s::RequestPermissionOutcome::Selected(sel) = resp.outcome
            && let Some(choice) = review_choice_by_id(sel.option_id.0.as_ref(), &req)
        {
            let _ = reply.send(choice);
        }
    });
    req_id
}

fn enum_options(q: &AskQuestion) -> Vec<s::EnumOption> {
    q.options
        .iter()
        .map(|o| {
            let title = match o.description.as_deref().filter(|d| !d.is_empty()) {
                Some(d) => format!("{} — {d}", o.label),
                None => o.label.clone(),
            };
            s::EnumOption::new(o.label.clone(), title)
        })
        .collect()
}

pub(super) fn start_ask_user(
    cx: v2::ConnectionTo<Client>,
    sid: String,
    questions: Vec<AskQuestion>,
    reply: oneshot::Sender<Option<Vec<Answer>>>,
    on_finish: impl FnOnce(s::RequestId) + 'static,
) -> s::RequestId {
    let mut schema = s::ElicitationSchema::new();
    for (i, q) in questions.iter().enumerate() {
        let title = q.header.clone().unwrap_or_else(|| format!("Question {}", i + 1));
        let description = match q.context.as_deref().filter(|c| !c.is_empty()) {
            Some(c) => format!("{}\n{c}", q.question),
            None => q.question.clone(),
        };
        let pick = if q.multi {
            let mut ms = s::MultiSelectPropertySchema::new(Vec::new()).title(title).description(description);
            ms.items = s::MultiSelectItems::Titled(s::TitledMultiSelectItems::new(enum_options(q)));
            s::ElicitationPropertySchema::Array(ms)
        } else {
            let mut sp = s::StringPropertySchema::new().title(title).description(description).one_of(enum_options(q));
            if let Some(r) = q.recommended.and_then(|r| q.options.get(r)) {
                sp = sp.default_value(r.label.clone());
            }
            s::ElicitationPropertySchema::String(sp)
        };
        schema.properties.insert(format!("q{i}"), pick);
        schema.properties.insert(
            format!("q{i}_other"),
            s::ElicitationPropertySchema::String(
                s::StringPropertySchema::new()
                    .title("Other")
                    .description("Your own answer, instead of the choices above"),
            ),
        );
    }
    let mode = s::ElicitationMode::Form(s::ElicitationFormMode::new(
        s::ElicitationScope::Session(s::ElicitationSessionScope::new(sid)),
        schema,
    ));
    let request = s::CreateElicitationRequest::new(mode, elicitation_message(&questions));
    let sent = cx.send_request(request);
    let req_id = sent.id().clone();
    let (tx, rx) = oneshot::channel();
    let _ = sent.on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    let done_id = req_id.clone();
    tokio::task::spawn_local(async move {
        let outcome = rx.await;
        on_finish(done_id);
        let answers = match outcome {
            Ok(Ok(resp)) => match resp.action {
                s::ElicitationAction::Accept(acc) => {
                    let content = acc.content.unwrap_or_default();
                    Some(answers_from_map(
                        &questions,
                        |k| match content.get(k) {
                            Some(s::ElicitationContentValue::String(v)) => Some(v.clone()),
                            _ => None,
                        },
                        |k| match content.get(k) {
                            Some(s::ElicitationContentValue::StringArray(v)) => Some(v.clone()),
                            _ => None,
                        },
                    ))
                }
                _ => None,
            },
            _ => None,
        };
        let _ = reply.send(answers);
    });
    req_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_diff_produces_changes_and_git_patch() {
        let changes = vec![
            FileChange { path: "/w/a.rs".into(), old: Some("a\n".into()), new: Some("b\n".into()) },
            FileChange { path: "/w/new.rs".into(), old: None, new: Some("hello\n".into()) },
            FileChange { path: "/w/old.rs".into(), old: Some("bye\n".into()), new: None },
        ];
        let diff = build_diff(Path::new("/w"), &changes).expect("diff");
        assert_eq!(diff.changes.len(), 3);
        assert!(matches!(diff.changes[0].operation, s::DiffChangeOperation::Modify(_)));
        assert!(matches!(diff.changes[1].operation, s::DiffChangeOperation::Add(_)));
        assert!(matches!(diff.changes[2].operation, s::DiffChangeOperation::Delete(_)));
        let patch = diff.patch.expect("git patch");
        assert_eq!(patch.format, s::DiffPatchFormat::GitPatch);
        assert!(patch.text.contains("diff --git a/a.rs b/a.rs"));
        assert!(patch.text.contains("--- /dev/null\n+++ b/new.rs"));
        assert!(patch.text.contains("--- a/old.rs\n+++ /dev/null"));
    }
}
