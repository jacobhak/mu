//! ACP v1 wire adapter: translates between mu's agent state/events and `v1::schema` types.

use super::commands;
use super::shared::{
    self, ListedSession, PlanRowStatus, answers_from_map, approval_decision_by_id, approval_options_for,
    elicitation_message, job_id, job_text, mode_id, modes, offered_actions, plan_rows, raw_output_json,
    review_choice_by_id, tool_kind_str, tool_paths, tool_title,
};
use agent_client_protocol::{Client, Error, v1};
use mu_agent::agent::{SystemPromptMode, SystemPromptOverride};
use mu_base::events::{
    ActionChoice, AgentEvent, Answer, AskQuestion, JobKind, ReviewRequest, SubagentState, SubagentStatus,
};
use mu_base::message::{Image, UserInput};
use mu_base::models::Thinking;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_base::roles;
use mu_base::text::truncate_text;
use mu_provider::model::pricing;
use mu_provider::provider::client::Providers;
use mu_tools::context::Context;
use mu_tools::mcp::config::McpServer;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use v1::schema as s;

/// Newest bytes of a running call's output sent to the client.
const KEEP: usize = 16 * 1024;
/// Least time between two updates of one running call.
const EVERY: Duration = Duration::from_millis(250);

pub(super) fn initialize_response() -> s::InitializeResponse {
    let caps = s::AgentCapabilities::new()
        .load_session(true)
        .prompt_capabilities(s::PromptCapabilities::new().image(true).embedded_context(true))
        .mcp_capabilities(s::McpCapabilities::new().http(true))
        .session_capabilities(
            s::SessionCapabilities::new()
                .list(s::SessionListCapabilities::new())
                .resume(s::SessionResumeCapabilities::new())
                .close(s::SessionCloseCapabilities::new())
                .delete(s::SessionDeleteCapabilities::new())
                .system_prompt(s::SessionSystemPromptCapabilities::new()),
        );
    s::InitializeResponse::new(agent_client_protocol::schema::ProtocolVersion::V1)
        .agent_capabilities(caps)
        .agent_info(s::Implementation::new("mu", env!("CARGO_PKG_VERSION")).title("mu"))
}

pub(super) fn send_update(cx: &v1::ConnectionTo<Client>, sid: &str, update: s::SessionUpdate) {
    let _ = cx.send_notification(s::SessionNotification::new(s::SessionId::new(sid), update));
}

pub(super) fn notice(
    cx: &v1::ConnectionTo<Client>,
    enabled: bool,
    in_turn: bool,
    sid: &str,
    severity: s::NoticeSeverity,
    msg: String,
) {
    if enabled {
        send_update(cx, sid, s::SessionUpdate::Notice(s::Notice::new(severity, msg)));
        return;
    }
    eprintln!("{msg}");
    if in_turn {
        send_update(
            cx,
            sid,
            s::SessionUpdate::AgentMessageChunk(s::ContentChunk::new(s::ContentBlock::from(format!(
                "\n\n*{msg}*\n\n"
            )))),
        );
    }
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

pub(super) fn session_modes(ctx: &Context, cur_mode: Option<&str>) -> s::SessionModeState {
    let available: Vec<s::SessionMode> =
        modes(ctx).into_iter().map(|(id, name, d)| s::SessionMode::new(id, name).description(d)).collect();
    s::SessionModeState::new(mode_id(cur_mode).to_string(), available)
}

pub(super) fn available_commands(ctx: &Context) -> Vec<s::AvailableCommand> {
    commands::available(ctx)
        .into_iter()
        .map(|c| {
            let mut cmd = s::AvailableCommand::new(c.name, c.description);
            if let Some(h) = c.hint {
                cmd = cmd.input(s::AvailableCommandInput::Unstructured(s::UnstructuredCommandInput::new(h)));
            }
            cmd
        })
        .collect()
}

pub(super) fn list_response(rows: Vec<ListedSession>, next: Option<String>) -> s::ListSessionsResponse {
    let sessions: Vec<s::SessionInfo> = rows
        .into_iter()
        .map(|r| {
            let mut info = s::SessionInfo::new(r.id, r.cwd).updated_at(r.updated_at);
            if let Some(t) = r.title {
                info = info.title(t);
            }
            info
        })
        .collect();
    let mut resp = s::ListSessionsResponse::new(sessions);
    if let Some(c) = next {
        resp = resp.next_cursor(c);
    }
    resp
}

pub(super) fn parse_mcp_servers(servers: Vec<s::McpServer>) -> Result<Vec<McpServer>, Error> {
    let mut out = Vec::with_capacity(servers.len());
    for srv in servers {
        match srv {
            s::McpServer::Stdio(m) => {
                let env = m.env.into_iter().map(|e| (e.name, e.value)).collect();
                out.push(shared::stdio_mcp_server(m.name, m.command.to_string_lossy().into_owned(), m.args, env));
            }
            s::McpServer::Http(m) => {
                let headers = m.headers.into_iter().map(|h| (h.name, h.value)).collect();
                out.push(shared::http_mcp_server(m.name, m.url, headers));
            }
            s::McpServer::Sse(m) => {
                return Err(Error::invalid_params().data(format!("unsupported MCP transport sse for {}", m.name)));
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
                mime_type: img.mime_type.clone(),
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

fn text_content(t: impl Into<String>) -> s::ToolCallContent {
    s::ToolCallContent::Content(s::Content::new(s::ContentBlock::from(t.into())))
}

/// ACP v1 `session/update` payloads for one agent event. `live` is false while replaying history.
pub(super) fn translate_with(cwd: &Path, e: AgentEvent, live: bool, mode_tools: &[String]) -> Vec<s::SessionUpdate> {
    match e {
        AgentEvent::UserPrompt { text: t, .. } if !live => {
            vec![s::SessionUpdate::UserMessageChunk(s::ContentChunk::new(s::ContentBlock::from(t)))]
        }
        AgentEvent::Text(t) => {
            vec![s::SessionUpdate::AgentMessageChunk(s::ContentChunk::new(s::ContentBlock::from(t)))]
        }
        AgentEvent::Thinking(t) => {
            vec![s::SessionUpdate::AgentThoughtChunk(s::ContentChunk::new(s::ContentBlock::from(t)))]
        }
        AgentEvent::ToolStart { id, name, args, .. } => {
            let paths = tool_paths(cwd, &name, &args);
            let title = tool_title(cwd, &name, &args, &paths);
            let mut call = s::ToolCall::new(id, title)
                .name(name.clone())
                .kind(tool_kind(&name, mode_tools))
                .status(s::ToolCallStatus::InProgress)
                .raw_input(args);
            if !paths.is_empty() {
                call = call.locations(paths.into_iter().map(s::ToolCallLocation::new).collect());
            }
            vec![s::SessionUpdate::ToolCall(call)]
        }
        AgentEvent::ToolEnd { id, output, .. } => {
            let status = if output.is_error { s::ToolCallStatus::Failed } else { s::ToolCallStatus::Completed };
            let mut content: Vec<s::ToolCallContent> = output
                .changes
                .iter()
                .map(|c| {
                    let mut d = s::Diff::new(c.path.clone(), c.new.clone().unwrap_or_default());
                    if let Some(old) = &c.old {
                        d = d.old_text(old.clone());
                    }
                    s::ToolCallContent::Diff(d)
                })
                .collect();
            if !output.text.is_empty() {
                content.push(text_content(output.text.clone()));
            }
            let mut fields = s::ToolCallUpdateFields::new().status(status).raw_output(raw_output_json(&output));
            if !content.is_empty() {
                fields = fields.content(content);
            }
            vec![s::SessionUpdate::ToolCallUpdate(s::ToolCallUpdate::new(id, fields))]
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
            if entries.is_empty() && !live { vec![] } else { vec![s::SessionUpdate::Plan(s::Plan::new(entries))] }
        }
        _ => vec![],
    }
}

/// Output of running calls in v1: newest bytes sent as throttled `in_progress` tool call updates.
#[derive(Default)]
pub(super) struct Stream {
    calls: HashMap<String, Live>,
}

struct Live {
    text: String,
    sent: Option<Instant>,
    dirty: bool,
}

fn running_update(id: &str, text: &str, cwd: &Path) -> s::SessionUpdate {
    let from = {
        let mut f = text.len().saturating_sub(KEEP);
        while !text.is_char_boundary(f) {
            f += 1;
        }
        f
    };
    let tail = mu_base::secrets::redact(&text[from..], cwd).text;
    let fields = s::ToolCallUpdateFields::new().status(s::ToolCallStatus::InProgress).content(vec![text_content(tail)]);
    s::SessionUpdate::ToolCallUpdate(s::ToolCallUpdate::new(id.to_string(), fields))
}

impl Stream {
    pub fn append(&mut self, id: &str, chunk: &str, cwd: &Path) -> Option<s::SessionUpdate> {
        let live = self.calls.entry(id.into()).or_insert(Live { text: String::new(), sent: None, dirty: false });
        live.text.push_str(chunk);
        if live.text.len() > 2 * KEEP {
            let mut cut = live.text.len() - KEEP;
            while !live.text.is_char_boundary(cut) {
                cut += 1;
            }
            live.text.drain(..cut);
        }
        live.dirty = true;
        Self::send_if_due(id, live, Instant::now(), cwd)
    }

    pub fn replace(&mut self, id: &str, text: String, cwd: &Path) -> Option<s::SessionUpdate> {
        let live = self.calls.entry(id.into()).or_insert(Live { text: String::new(), sent: None, dirty: false });
        if live.text == text {
            return None;
        }
        live.text = text;
        live.dirty = true;
        Self::send_if_due(id, live, Instant::now(), cwd)
    }

    fn send_if_due(id: &str, live: &mut Live, now: Instant, cwd: &Path) -> Option<s::SessionUpdate> {
        if !live.dirty || live.sent.is_some_and(|t| now.duration_since(t) < EVERY) {
            return None;
        }
        live.dirty = false;
        live.sent = Some(now);
        Some(running_update(id, &live.text, cwd))
    }

    pub fn due(&mut self, now: Instant, cwd: &Path) -> Vec<s::SessionUpdate> {
        let mut ids: Vec<String> = self.calls.keys().cloned().collect();
        ids.sort();
        ids.iter().filter_map(|id| self.calls.get_mut(id).and_then(|l| Self::send_if_due(id, l, now, cwd))).collect()
    }

    pub fn next_due(&self) -> Option<Instant> {
        self.calls.values().filter(|l| l.dirty).filter_map(|l| l.sent.map(|t| t + EVERY)).min()
    }

    pub fn end(&mut self, id: &str) {
        self.calls.remove(id);
    }

    pub fn clear(&mut self) {
        self.calls.clear();
    }
}

struct Seen {
    state: SubagentState,
    tail: String,
}

#[derive(Default)]
pub(super) struct Jobs {
    seen: HashMap<String, Seen>,
}

fn job_status(st: &SubagentState) -> s::ToolCallStatus {
    match st {
        SubagentState::Queued => s::ToolCallStatus::Pending,
        SubagentState::Running => s::ToolCallStatus::InProgress,
        SubagentState::Done => s::ToolCallStatus::Completed,
        SubagentState::Failed => s::ToolCallStatus::Failed,
    }
}

impl Jobs {
    pub fn update(&mut self, list: &[SubagentStatus], stream: &mut Stream, cwd: &Path) -> Vec<s::SessionUpdate> {
        let mut out = Vec::new();
        for j in list {
            let id = job_id(&j.name);
            let prev = self.seen.get(&j.name).map(|s| s.state.clone());
            if prev.is_none() {
                let title = match j.kind {
                    JobKind::Subagent => format!("subagent {} ({})", j.name, j.agent),
                    JobKind::Bash => format!("bash job {}: {}", j.name, truncate_text(&j.task, 80)),
                };
                let name = if j.kind == JobKind::Bash { "bash" } else { "task" };
                let kind = if j.kind == JobKind::Bash { s::ToolKind::Execute } else { s::ToolKind::Other };
                let call = s::ToolCall::new(id.clone(), title)
                    .name(name)
                    .kind(kind)
                    .status(job_status(&j.state))
                    .raw_input(json!({"agent": j.agent, "task": j.task, "cwd": j.cwd}));
                out.push(s::SessionUpdate::ToolCall(call));
            }
            match j.state {
                SubagentState::Queued => {}
                SubagentState::Running => {
                    if prev == Some(SubagentState::Queued) {
                        let fields = s::ToolCallUpdateFields::new().status(job_status(&j.state));
                        out.push(s::SessionUpdate::ToolCallUpdate(s::ToolCallUpdate::new(id.clone(), fields)));
                    }
                    if j.kind == JobKind::Subagent {
                        out.extend(stream.replace(&id, job_text(j), cwd));
                    }
                }
                _ if prev.as_ref() != Some(&j.state) => {
                    stream.end(&id);
                    let mut fields = s::ToolCallUpdateFields::new().status(job_status(&j.state));
                    let mut text = job_text(j);
                    if let Some(tail) = self.seen.get(&j.name).map(|s| s.tail.trim_end()).filter(|t| !t.is_empty()) {
                        text = if text.is_empty() { tail.to_string() } else { format!("{tail}\n{text}") };
                    }
                    if !text.is_empty() {
                        fields = fields.content(vec![text_content(text)]);
                    }
                    out.push(s::SessionUpdate::ToolCallUpdate(s::ToolCallUpdate::new(id, fields)));
                }
                _ => {}
            }
            let tail = self.seen.get(&j.name).map(|s| s.tail.clone()).unwrap_or_default();
            self.seen.insert(j.name.clone(), Seen { state: j.state.clone(), tail });
        }
        out
    }

    pub fn output(&mut self, name: &str, tail: String, stream: &mut Stream, cwd: &Path) -> Option<s::SessionUpdate> {
        let seen = self.seen.get_mut(name).filter(|s| s.state.is_active())?;
        seen.tail = tail.clone();
        stream.replace(&job_id(name), tail, cwd)
    }
}

pub(super) async fn approve_tool(
    cx: v1::ConnectionTo<Client>,
    sid: String,
    req: ApprovalRequest,
    reply: oneshot::Sender<ApprovalDecision>,
) {
    if req.secret.is_some() {
        let _ = reply.send(ApprovalDecision::Unavailable);
        return;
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
    let text = format!("{}\n\n{}", req.reason, req.body);
    let tc = s::ToolCallUpdate::new(
        req.call_id,
        s::ToolCallUpdateFields::new()
            .title(req.title)
            .status(s::ToolCallStatus::Pending)
            .content(vec![text_content(text)]),
    );
    let request = s::RequestPermissionRequest::new(sid, tc, options);
    let (tx, rx) = oneshot::channel();
    let _ = cx.send_request(request).on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    let decision = match rx.await {
        Ok(Ok(resp)) => match resp.outcome {
            s::RequestPermissionOutcome::Selected(sel) => approval_decision_by_id(Some(sel.option_id.0.as_ref())),
            _ => ApprovalDecision::Deny { note: None },
        },
        _ => ApprovalDecision::Deny { note: None },
    };
    let _ = reply.send(decision);
}

pub(super) async fn review(
    cx: v1::ConnectionTo<Client>,
    sid: String,
    call_id: String,
    req: ReviewRequest,
    reply: oneshot::Sender<ActionChoice>,
) {
    let options: Vec<s::PermissionOption> = offered_actions(&req)
        .into_iter()
        .map(|a| {
            let kind =
                if a.approves { s::PermissionOptionKind::AllowOnce } else { s::PermissionOptionKind::RejectOnce };
            s::PermissionOption::new(a.id.clone(), a.label.clone(), kind)
        })
        .collect();
    let tc = s::ToolCallUpdate::new(
        call_id,
        s::ToolCallUpdateFields::new()
            .title(format!("{}: {}", req.header, req.title))
            .kind(s::ToolKind::SwitchMode)
            .status(s::ToolCallStatus::Pending)
            .content(vec![text_content(req.content.clone())]),
    );
    let request = s::RequestPermissionRequest::new(sid, tc, options);
    let (tx, rx) = oneshot::channel();
    let _ = cx.send_request(request).on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    if let Ok(Ok(resp)) = rx.await
        && let s::RequestPermissionOutcome::Selected(sel) = resp.outcome
        && let Some(choice) = review_choice_by_id(sel.option_id.0.as_ref(), &req)
    {
        let _ = reply.send(choice);
    }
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

pub(super) async fn ask_user(
    cx: v1::ConnectionTo<Client>,
    sid: String,
    questions: Vec<AskQuestion>,
    reply: oneshot::Sender<Option<Vec<Answer>>>,
) {
    let mut props = BTreeMap::new();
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
        props.insert(format!("q{i}"), pick);
        props.insert(
            format!("q{i}_other"),
            s::ElicitationPropertySchema::String(
                s::StringPropertySchema::new()
                    .title("Other")
                    .description("Your own answer, instead of the choices above"),
            ),
        );
    }
    let mut schema = s::ElicitationSchema::new();
    schema.properties = props;
    let mode = s::ElicitationMode::Form(s::ElicitationFormMode::new(
        s::ElicitationScope::Session(s::ElicitationSessionScope::new(sid)),
        schema,
    ));
    let request = s::CreateElicitationRequest::new(mode, elicitation_message(&questions));
    let (tx, rx) = oneshot::channel();
    let _ = cx.send_request(request).on_receiving_result(move |res| async move {
        let _ = tx.send(res);
        Ok(())
    });
    let answers = match rx.await {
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
}
