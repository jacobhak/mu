//! `--acp`: Agent Client Protocol server over stdio (v1 and v2 side by side via
//! `agent-client-protocol`'s `AgentProtocolRouter`).
//! One mu `Agent` per ACP session, so each session keeps its own working directory.

mod commands;
mod router;
mod shared;
mod v1;
mod v2;

use crate::cli::select::pick_model;
use crate::run::setup::{self, Setup};
use agent_client_protocol::{Error, ErrorCode, v1 as acp_v1, v2 as acp_v2};
use anyhow::{Result, anyhow};
use commands::Parsed;
use mu_agent::agent::{self, SystemPromptOverride};
use mu_agent::handle::{AgentHandle, AgentSetup, Mode, build_agent};
use mu_base::events::{AgentEvent, Command};
use mu_base::message::UserInput;
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_session::session::list;
use mu_session::session::owner::{self, Owner};
use mu_tools::context::Context;
use mu_tools::mcp::config::McpServer;
use mu_tools::plugin::host::PluginHost;
use router::{Inbound, Wire};
use shared::{ListedSession, PAGE, mode_id, model_target, modes, page};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

pub fn run(
    model: Option<String>,
    thinking: Option<Thinking>,
    permissions: Option<PermissionMode>,
    context_limit: Option<bool>,
) -> Result<i32> {
    mu_session::session::owner::set_run_info(mu_session::session::owner::RunKind::Acp, None);
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        mu_tools::plugin::process::exit_on_signals();
        serve(model, thinking, permissions, context_limit).await
    });
    Ok(0)
}

/// What the client was last told about the session.
#[derive(Clone, PartialEq)]
struct Advertised {
    model: String,
    thinking: String,
    persistent: bool,
    mode: Option<String>,
}

enum PendingReply {
    V1Config(acp_v1::Responder<acp_v1::schema::SetSessionConfigOptionResponse>),
    V1Mode(acp_v1::Responder<acp_v1::schema::SetSessionModeResponse>),
    V2Config(acp_v2::Responder<acp_v2::schema::SetSessionConfigOptionResponse>),
}

impl PendingReply {
    fn fail(self, err: Error) {
        match self {
            Self::V1Config(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V1Mode(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V2Config(r) => {
                let _ = r.respond_with_error(err);
            }
        }
    }
}

/// A `session/set_config_option` or v1 `session/set_mode` waiting for the agent to confirm.
struct PendingCfg {
    reply: PendingReply,
    config: String,
    value: String,
}

struct Session {
    cmd: UnboundedSender<Command>,
    cwd: PathBuf,
    ctx: Rc<Context>,
    host: Rc<PluginHost>,
    task: tokio::task::JoinHandle<()>,
    /// v1 `session/prompt` in flight.
    v1_prompt: Option<acp_v1::Responder<acp_v1::schema::PromptResponse>>,
    /// The turn ended on a fatal error, and the message of the last error.
    failed: bool,
    last_error: Option<String>,
    /// Reply text has streamed since the last block or turn ended: a retry starts a visibly new reply.
    streamed: bool,
    pending_cfg: Option<PendingCfg>,
    models: Vec<String>,
    advertised: Advertised,
    used: Option<u64>,
    title: Option<String>,
    /// v1 throttled tool output and background job state.
    v1_stream: v1::Stream,
    v1_jobs: v1::Jobs,
    /// v2 prompt queue, message ids, display terminals, background work and client request tracking.
    v2: v2::SessionV2,
    /// The modes' exit tools.
    mode_tools: Vec<String>,
    /// The exit tool call in flight, which the review request refers to.
    plan_call: Option<String>,
    /// Distinguishes reopened sessions that share an id, so a closed agent's late events are dropped.
    epoch: u64,
    providers: Rc<mu_provider::provider::client::Providers>,
}

impl Session {
    fn is_busy(&self) -> bool {
        self.v1_prompt.is_some() || self.v2.active_turn || self.pending_cfg.is_some()
    }

    fn v1_config_options(&self) -> Vec<acp_v1::schema::SessionConfigOption> {
        v1::config_options(
            &self.ctx,
            &self.providers,
            &self.models,
            &self.advertised.model,
            (&self.advertised.thinking, self.advertised.persistent),
            self.advertised.mode.as_deref(),
        )
    }

    fn v2_config_options(&self) -> Vec<acp_v2::schema::SessionConfigOption> {
        v2::config_options(
            &self.ctx,
            &self.providers,
            &self.models,
            &self.advertised.model,
            (&self.advertised.thinking, self.advertised.persistent),
            self.advertised.mode.as_deref(),
        )
    }
}

enum OpenReply {
    V1New(acp_v1::Responder<acp_v1::schema::NewSessionResponse>),
    V1Load(acp_v1::Responder<acp_v1::schema::LoadSessionResponse>),
    V1Resume(acp_v1::Responder<acp_v1::schema::ResumeSessionResponse>),
    V2New(acp_v2::Responder<acp_v2::schema::NewSessionResponse>),
    V2Resume(acp_v2::Responder<acp_v2::schema::ResumeSessionResponse>),
}

impl OpenReply {
    fn fail(self, err: Error) {
        match self {
            Self::V1New(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V1Load(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V1Resume(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V2New(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V2Resume(r) => {
                let _ = r.respond_with_error(err);
            }
        }
    }
}

enum ListReply {
    V1(acp_v1::Responder<acp_v1::schema::ListSessionsResponse>),
    V2(acp_v2::Responder<acp_v2::schema::ListSessionsResponse>),
}

impl ListReply {
    fn fail(self, err: Error) {
        match self {
            Self::V1(r) => {
                let _ = r.respond_with_error(err);
            }
            Self::V2(r) => {
                let _ = r.respond_with_error(err);
            }
        }
    }
}

enum Done {
    Opened { reply: OpenReply, result: Result<Box<Opened>> },
    Models { sid: String, epoch: u64, models: Vec<String> },
    Listed { reply: ListReply, rows: Vec<ListedSession>, next: Option<String> },
    V2ClientReqFinished { sid: String, epoch: u64, req_id: acp_v2::schema::RequestId },
    V2Closed { responder: acp_v2::Responder<acp_v2::schema::CloseSessionResponse> },
}

struct Opened {
    sid: String,
    session: Session,
    ev_rx: UnboundedReceiver<AgentEvent>,
    notice_rx: UnboundedReceiver<String>,
    providers: Rc<mu_provider::provider::client::Providers>,
}

struct Server {
    model: Option<String>,
    thinking: Option<Thinking>,
    permissions: Option<PermissionMode>,
    context_limit: Option<bool>,
    wire: Option<Wire>,
    /// v1 client advertised `session.notices`.
    notices: bool,
    /// Client advertised `elicitation.form`, so the model may use `ask`.
    elicit: bool,
    sessions: HashMap<String, Session>,
    ev_tx: UnboundedSender<(String, u64, AgentEvent)>,
    next_epoch: u64,
    done_tx: UnboundedSender<Done>,
}

async fn serve(
    model: Option<String>,
    thinking: Option<Thinking>,
    permissions: Option<PermissionMode>,
    context_limit: Option<bool>,
) {
    let (in_tx, mut in_rx) = unbounded_channel();
    let (ev_tx, mut ev_rx) = unbounded_channel();
    let (done_tx, mut done_rx) = unbounded_channel();
    let transport = tokio::task::spawn_local(router::serve_stdio(in_tx));
    let mut srv = Server {
        model,
        thinking,
        permissions,
        context_limit,
        wire: None,
        notices: false,
        elicit: false,
        sessions: HashMap::new(),
        ev_tx,
        next_epoch: 0,
        done_tx,
    };
    loop {
        let due = srv.next_flush();
        tokio::select! {
            m = in_rx.recv() => match m {
                Some(msg) => srv.handle(msg),
                None => break,
            },
            Some((sid, epoch, e)) = ev_rx.recv() => srv.on_event(&sid, epoch, e),
            Some(d) = done_rx.recv() => srv.on_done(d),
            () = async {
                match due {
                    Some(t) => tokio::time::sleep_until(t.into()).await,
                    None => std::future::pending().await,
                }
            } => srv.flush_due(),
        }
    }
    srv.shutdown().await;
    let _ = transport.await;
}

fn check_cwd(cwd: &Path) -> Result<PathBuf, Error> {
    if cwd.is_absolute() && cwd.is_dir() {
        Ok(cwd.to_path_buf())
    } else {
        Err(err_msg(ErrorCode::INVALID_PARAMS, "cwd must be an absolute path to an existing directory"))
    }
}

fn parse_cursor(cursor: Option<&str>) -> Result<usize, Error> {
    match cursor {
        None => Ok(0),
        Some(c) => c.parse::<usize>().map_err(|_| err_msg(ErrorCode::INVALID_PARAMS, "invalid cursor")),
    }
}

fn err_msg(code: ErrorCode, msg: impl Into<String>) -> Error {
    Error::new(code, msg)
}

impl Server {
    fn handle(&mut self, msg: Inbound) {
        match msg {
            // ==================== ACP v1 ====================
            Inbound::V1Initialize(req, responder, cx) => {
                self.notices = req
                    .client_capabilities
                    .meta
                    .as_ref()
                    .and_then(|m| m.get("session"))
                    .and_then(|s| s.get("notices"))
                    .is_some_and(|v| v.is_object())
                    || serde_json::to_value(&req.client_capabilities)
                        .ok()
                        .and_then(|v| v.get("session")?.get("notices").map(|n| n.is_object()))
                        .unwrap_or(false);
                self.elicit = req.client_capabilities.elicitation.as_ref().is_some_and(|e| e.form.is_some());
                self.wire = Some(Wire::V1(cx));
                let _ = responder.respond(v1::initialize_response());
            }
            Inbound::V1NewSession(req, responder) => {
                let cwd = match check_cwd(&req.cwd) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let mcp = match v1::parse_mcp_servers(req.mcp_servers) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let sp = match v1::parse_system_prompt(req.system_prompt) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                self.spawn_open(OpenReply::V1New(responder), cwd, None, false, mcp, sp);
            }
            Inbound::V1ListSessions(req, responder) => {
                let want = match req.cwd {
                    None => None,
                    Some(c) if c.is_absolute() => Some(c),
                    Some(_) => {
                        let _ = responder
                            .respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, "cwd must be an absolute path"));
                        return;
                    }
                };
                let offset = match parse_cursor(req.cursor.as_deref()) {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                self.spawn_list(ListReply::V1(responder), want, offset);
            }
            Inbound::V1LoadSession(req, responder) => {
                let cwd = match check_cwd(&req.cwd) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let mcp = match v1::parse_mcp_servers(req.mcp_servers) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let sp = match v1::parse_system_prompt(req.system_prompt) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let path = match list::find_id(&cwd, req.session_id.0.as_ref()) {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = responder.respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, e.to_string()));
                        return;
                    }
                };
                if self.sessions.contains_key(&list::id_of(&path)) {
                    let _ =
                        responder.respond_with_error(err_msg(ErrorCode::INVALID_REQUEST, "session is already open"));
                    return;
                }
                self.spawn_open(OpenReply::V1Load(responder), cwd, Some(path), true, mcp, sp);
            }
            Inbound::V1ResumeSession(req, responder) => {
                let cwd = match check_cwd(&req.cwd) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let mcp = match v1::parse_mcp_servers(req.mcp_servers) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let sp = match v1::parse_system_prompt(req.system_prompt) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let path = match list::find_id(&cwd, req.session_id.0.as_ref()) {
                    Ok(p) => p,
                    Err(e) => {
                        let _ = responder.respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, e.to_string()));
                        return;
                    }
                };
                if self.sessions.contains_key(&list::id_of(&path)) {
                    let _ =
                        responder.respond_with_error(err_msg(ErrorCode::INVALID_REQUEST, "session is already open"));
                    return;
                }
                self.spawn_open(OpenReply::V1Resume(responder), cwd, Some(path), false, mcp, sp);
            }
            Inbound::V1Prompt(req, responder) => {
                self.v1_prompt(req.session_id.0.as_ref(), &req.prompt, responder);
            }
            Inbound::V1SetConfigOption(req, responder) => {
                let value = match req.value {
                    acp_v1::schema::SessionConfigOptionValue::ValueId { value } => value.0.to_string(),
                    acp_v1::schema::SessionConfigOptionValue::Boolean { value } => value.to_string(),
                    _ => {
                        let _ = responder
                            .respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, "unsupported config value"));
                        return;
                    }
                };
                self.set_config(
                    req.session_id.0.as_ref(),
                    req.config_id.0.as_ref(),
                    &value,
                    PendingReply::V1Config(responder),
                    false,
                );
            }
            Inbound::V1SetMode(req, responder) => {
                self.set_config(
                    req.session_id.0.as_ref(),
                    "mode",
                    req.mode_id.0.as_ref(),
                    PendingReply::V1Mode(responder),
                    false,
                );
            }
            Inbound::V1CloseSession(req, responder) => {
                if self.close_v1(req.session_id.0.as_ref()) {
                    let _ = responder.respond(acp_v1::schema::CloseSessionResponse::new());
                } else {
                    let _ = responder.respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, "unknown session"));
                }
            }
            Inbound::V1DeleteSession(req, responder) => {
                let sid = req.session_id.0.as_ref();
                self.close_v1(sid);
                match delete_session_file(sid) {
                    Ok(()) => {
                        let _ = responder.respond(acp_v1::schema::DeleteSessionResponse::new());
                    }
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                    }
                }
            }
            Inbound::V1Cancel(notif) => {
                if let Some(s) = self.sessions.get(notif.session_id.0.as_ref()) {
                    let _ = s.cmd.send(Command::Cancel);
                }
            }
            Inbound::V1CancelRequest(notif) => {
                if let Some(s) =
                    self.sessions.values().find(|s| s.v1_prompt.as_ref().is_some_and(|p| *p.id() == notif.request_id))
                {
                    let _ = s.cmd.send(Command::Cancel);
                }
            }

            // ==================== ACP v2 ====================
            Inbound::V2Initialize(req, responder, cx) => {
                self.elicit = req.capabilities.elicitation.as_ref().is_some_and(|e| e.form.is_some());
                self.wire = Some(Wire::V2(cx));
                let _ = responder.respond(v2::initialize_response());
            }
            Inbound::V2NewSession(req, responder) => {
                let cwd = match check_cwd(req.cwd.0.as_path()) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let mcp = match v2::parse_mcp_servers(req.mcp_servers) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let sp = match v2::parse_system_prompt(req.system_prompt) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                self.spawn_open(OpenReply::V2New(responder), cwd, None, false, mcp, sp);
            }
            Inbound::V2ListSessions(req, responder) => {
                let want = req.cwd.map(|p| p.0);
                let offset = match parse_cursor(req.cursor.as_ref().map(|c| c.0.as_ref())) {
                    Ok(o) => o,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                self.spawn_list(ListReply::V2(responder), want, offset);
            }
            Inbound::V2ResumeSession(req, responder) => {
                let sid = req.session_id.0.as_ref();
                let cwd = match check_cwd(req.cwd.0.as_path()) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let mcp = match v2::parse_mcp_servers(req.mcp_servers) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let sp = match v2::parse_system_prompt(req.system_prompt) {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                        return;
                    }
                };
                let replay = matches!(req.replay_from, Some(acp_v2::schema::ReplayFrom::Start(_)));
                let path = match list::find_id(&cwd, sid) {
                    Ok(p) => p,
                    Err(_) => {
                        let _ = responder.respond_with_error(v2::session_not_found(sid));
                        return;
                    }
                };
                if self.sessions.contains_key(&list::id_of(&path)) {
                    let _ =
                        responder.respond_with_error(err_msg(ErrorCode::INVALID_REQUEST, "session is already open"));
                    return;
                }
                self.spawn_open(OpenReply::V2Resume(responder), cwd, Some(path), replay, mcp, sp);
            }
            Inbound::V2Prompt(req, responder) => {
                self.v2_prompt(req.session_id.0.as_ref(), req.prompt, responder);
            }
            Inbound::V2SetConfigOption(req, responder) => {
                let value = match req.value {
                    acp_v2::schema::SessionConfigOptionValue::Id { value } => value.0.to_string(),
                    acp_v2::schema::SessionConfigOptionValue::Boolean { value } => value.to_string(),
                    _ => {
                        let _ = responder
                            .respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, "unsupported config value"));
                        return;
                    }
                };
                self.set_config(
                    req.session_id.0.as_ref(),
                    req.config_id.0.as_ref(),
                    &value,
                    PendingReply::V2Config(responder),
                    true,
                );
            }
            Inbound::V2CloseSession(req, responder) => {
                let sid = req.session_id.0.as_ref();
                let Some(mut s) = self.sessions.remove(sid) else {
                    let _ = responder.respond_with_error(v2::session_not_found(sid));
                    return;
                };
                if let Some(Wire::V2(cx)) = &self.wire {
                    s.v2.cancel_pending_client_reqs(cx);
                }
                s.v2.cancel_held_prompts();
                if let Some(p) = s.pending_cfg.take() {
                    p.reply.fail(err_msg(ErrorCode::INTERNAL_ERROR, "session closed"));
                }
                let _ = s.cmd.send(Command::KillJobs(None));
                let _ = s.cmd.send(Command::Cancel);
                let _ = s.cmd.send(Command::Exit);
                let done = self.done_tx.clone();
                tokio::task::spawn_local(async move {
                    let _ = s.task.await;
                    s.host.shutdown_all().await;
                    let _ = done.send(Done::V2Closed { responder });
                });
            }
            Inbound::V2DeleteSession(req, responder) => {
                let sid = req.session_id.0.as_ref();
                if let Some(mut s) = self.sessions.remove(sid) {
                    if let Some(Wire::V2(cx)) = &self.wire {
                        s.v2.cancel_pending_client_reqs(cx);
                    }
                    s.v2.cancel_held_prompts();
                    let _ = s.cmd.send(Command::KillJobs(None));
                    let _ = s.cmd.send(Command::Cancel);
                    let _ = s.cmd.send(Command::Exit);
                    tokio::task::spawn_local(async move {
                        let _ = s.task.await;
                        s.host.shutdown_all().await;
                    });
                }
                match delete_session_file(sid) {
                    Ok(()) => {
                        let _ = responder.respond(acp_v2::schema::DeleteSessionResponse::new());
                    }
                    Err(e) => {
                        let _ = responder.respond_with_error(e);
                    }
                }
            }
            Inbound::V2CancelToolCall(req, responder) => {
                let sid = req.session_id.0.as_ref();
                let Some(s) = self.sessions.get(sid) else {
                    let _ = responder.respond_with_error(v2::session_not_found(sid));
                    return;
                };
                match s.v2.cancellable_tool_call(req.tool_call_id.0.as_ref()) {
                    Some(job_name) => {
                        let _ = s.cmd.send(Command::KillJobs(Some(job_name)));
                        let _ = responder.respond(acp_v2::schema::CancelToolCallResponse::new());
                    }
                    None => {
                        let _ = responder.respond_with_error(err_msg(
                            ErrorCode::INVALID_PARAMS,
                            "tool call is unknown, finished, or not cancellable",
                        ));
                    }
                }
            }
            Inbound::V2CancelTerminal(req, responder) => {
                let sid = req.session_id.0.as_ref();
                let Some(s) = self.sessions.get(sid) else {
                    let _ = responder.respond_with_error(v2::session_not_found(sid));
                    return;
                };
                match s.v2.cancellable_terminal(req.terminal_id.0.as_ref()) {
                    Some(job_name) => {
                        let _ = s.cmd.send(Command::KillJobs(Some(job_name)));
                        let _ = responder.respond(acp_v2::schema::CancelTerminalResponse::new());
                    }
                    None => {
                        let _ = responder.respond_with_error(err_msg(
                            ErrorCode::INVALID_PARAMS,
                            "terminal is unknown, finished, or not cancellable",
                        ));
                    }
                }
            }
            Inbound::V2Cancel(notif) => {
                if let Some(s) = self.sessions.get_mut(notif.session_id.0.as_ref()) {
                    if let Some(Wire::V2(cx)) = &self.wire {
                        s.v2.cancel_pending_client_reqs(cx);
                    }
                    s.v2.cancel_held_prompts();
                    let _ = s.cmd.send(Command::Cancel);
                }
            }
            Inbound::V2CancelRequest(notif) => {
                for s in self.sessions.values_mut() {
                    if s.v2.cancel_held_by_id(&notif.request_id) {
                        break;
                    }
                }
            }
        }
    }

    fn spawn_list(&self, reply: ListReply, want: Option<PathBuf>, offset: usize) {
        let home = std::env::current_dir().unwrap_or_default();
        let done = self.done_tx.clone();
        let work = tokio::task::spawn_blocking(move || {
            let total: Vec<ListedSession> = list::list_recent(&home, want.as_deref(), offset.saturating_add(PAGE + 1))
                .into_iter()
                .filter_map(|s| {
                    let cwd = s.cwd.clone().filter(|c| c.is_absolute())?;
                    let updated_at =
                        jiff::Timestamp::try_from(s.modified).ok()?.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
                    let title = s.title.or_else(|| Some(s.first_prompt.clone()).filter(|t| !t.is_empty()));
                    Some(ListedSession { id: list::id_of(&s.path), cwd, title, updated_at })
                })
                .collect();
            page(total, offset)
        });
        tokio::task::spawn_local(async move {
            match work.await {
                Ok((rows, next)) => {
                    let _ = done.send(Done::Listed { reply, rows, next });
                }
                Err(e) => reply.fail(err_msg(ErrorCode::INTERNAL_ERROR, format!("listing failed: {e}"))),
            }
        });
    }

    fn v1_prompt(
        &mut self,
        sid: &str,
        blocks: &[acp_v1::schema::ContentBlock],
        responder: acp_v1::Responder<acp_v1::schema::PromptResponse>,
    ) {
        let Some(s) = self.sessions.get_mut(sid) else {
            let _ = responder.respond_with_error(err_msg(ErrorCode::INVALID_PARAMS, "unknown session"));
            return;
        };
        if s.v1_prompt.is_some() {
            let _ = responder.respond_with_error(err_msg(ErrorCode::INVALID_REQUEST, "a prompt is already running"));
            return;
        }
        let input = v1::flatten_blocks(blocks);
        let end_turn = |r: acp_v1::Responder<acp_v1::schema::PromptResponse>| {
            let _ = r.respond(acp_v1::schema::PromptResponse::new(acp_v1::schema::StopReason::EndTurn));
        };
        match commands::parse(&s.ctx, &input.text) {
            Parsed::Plain => {
                s.v1_prompt = Some(responder);
                let _ = s.cmd.send(Command::Prompt(input));
            }
            Parsed::Prompt(text) => {
                s.v1_prompt = Some(responder);
                let command = Some(input.text.trim().to_string());
                let _ = s.cmd.send(Command::Prompt(UserInput {
                    text,
                    images: input.images,
                    command,
                    ..Default::default()
                }));
            }
            Parsed::Compact(focus) => {
                s.v1_prompt = Some(responder);
                let _ = s.cmd.send(Command::Compact(focus));
            }
            Parsed::Review(focus) => {
                s.v1_prompt = Some(responder);
                let _ = s.cmd.send(Command::Review(focus));
            }
            Parsed::Mode { name, prompt: Some(text) } => {
                s.v1_prompt = Some(responder);
                let _ = s.cmd.send(Command::Mode { name, prompt: Some(text) });
            }
            Parsed::Mode { name, prompt: None } => {
                let _ = s.cmd.send(Command::Mode { name, prompt: None });
                end_turn(responder);
            }
            Parsed::Rename(title) => {
                let _ = s.cmd.send(Command::Rename(title));
                end_turn(responder);
            }
            Parsed::SetContextLimit(max) => {
                let _ = s.cmd.send(Command::SetContextLimit(max));
                end_turn(responder);
            }
            Parsed::Reply(text) => {
                if let Some(Wire::V1(cx)) = &self.wire {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::AgentMessageChunk(acp_v1::schema::ContentChunk::new(
                            acp_v1::schema::ContentBlock::from(format!("{text}\n")),
                        )),
                    );
                }
                end_turn(responder);
            }
        }
    }

    fn v2_prompt(
        &mut self,
        sid: &str,
        raw_blocks: Vec<acp_v2::schema::ContentBlock>,
        responder: acp_v2::Responder<acp_v2::schema::PromptResponse>,
    ) {
        let Some(s) = self.sessions.get_mut(sid) else {
            let _ = responder.respond_with_error(v2::session_not_found(sid));
            return;
        };
        let input = v2::flatten_blocks(&raw_blocks);
        if s.v2.active_turn {
            s.v2.held.push_back(v2::HeldPrompt { responder, raw_blocks, input });
            return;
        }
        let Some(Wire::V2(cx)) = self.wire.clone() else { return };
        insert_v2_prompt(&cx, sid, s, responder, raw_blocks, input);
    }

    fn set_config(&mut self, sid: &str, config: &str, value: &str, reply: PendingReply, is_v2: bool) {
        let Some(s) = self.sessions.get_mut(sid) else {
            let err =
                if is_v2 { v2::session_not_found(sid) } else { err_msg(ErrorCode::INVALID_PARAMS, "unknown session") };
            reply.fail(err);
            return;
        };
        if s.is_busy() {
            reply.fail(err_msg(ErrorCode::INVALID_REQUEST, "session is busy"));
            return;
        }
        let cmd = match config {
            "model" => {
                let providers = s.providers.clone();
                match model_target(value, &s.models, |v| {
                    providers.resolve(v).map(|(m, _)| m.id).map_err(|e| e.to_string())
                }) {
                    Ok(target) => {
                        s.pending_cfg = Some(PendingCfg { reply, config: "model".into(), value: target });
                        let _ = s.cmd.send(Command::SetModel(value.into()));
                        return;
                    }
                    Err(e) => {
                        reply.fail(err_msg(ErrorCode::INVALID_PARAMS, e));
                        return;
                    }
                }
            }
            "thinking" => {
                match Thinking::parse(value).filter(|t| *t != Thinking::Persistent || s.advertised.persistent) {
                    Some(t) => Command::SetThinking(t),
                    None => {
                        reply.fail(err_msg(ErrorCode::INVALID_PARAMS, format!("unknown thinking level {value}")));
                        return;
                    }
                }
            }
            "mode" => {
                if !modes(&s.ctx).iter().any(|m| m.0 == value) {
                    reply.fail(err_msg(ErrorCode::INVALID_PARAMS, format!("unknown mode {value}")));
                    return;
                }
                if value == mode_id(s.advertised.mode.as_deref()) {
                    match reply {
                        PendingReply::V1Mode(r) => {
                            let _ = r.respond(acp_v1::schema::SetSessionModeResponse::new());
                        }
                        PendingReply::V1Config(r) => {
                            let _ =
                                r.respond(acp_v1::schema::SetSessionConfigOptionResponse::new(s.v1_config_options()));
                        }
                        PendingReply::V2Config(r) => {
                            let _ =
                                r.respond(acp_v2::schema::SetSessionConfigOptionResponse::new(s.v2_config_options()));
                        }
                    }
                    return;
                }
                if value == "default" { Command::ExitMode } else { Command::Mode { name: value.into(), prompt: None } }
            }
            _ => {
                reply.fail(err_msg(ErrorCode::INVALID_PARAMS, format!("unknown config option {config}")));
                return;
            }
        };
        s.pending_cfg = Some(PendingCfg { reply, config: config.into(), value: value.into() });
        let _ = s.cmd.send(cmd);
    }

    fn close_v1(&mut self, sid: &str) -> bool {
        let Some(mut s) = self.sessions.remove(sid) else { return false };
        let _ = s.cmd.send(Command::Cancel);
        let _ = s.cmd.send(Command::Exit);
        if let Some(p) = s.v1_prompt.take() {
            let _ = p.respond(acp_v1::schema::PromptResponse::new(acp_v1::schema::StopReason::Cancelled));
        }
        if let Some(p) = s.pending_cfg.take() {
            p.reply.fail(err_msg(ErrorCode::INTERNAL_ERROR, "session closed"));
        }
        tokio::task::spawn_local(async move {
            let _ = s.task.await;
            s.host.shutdown_all().await;
        });
        true
    }

    fn spawn_open(
        &mut self,
        reply: OpenReply,
        cwd: PathBuf,
        resume: Option<PathBuf>,
        replay: bool,
        mcp_servers: Vec<McpServer>,
        system_prompt: Option<SystemPromptOverride>,
    ) {
        self.next_epoch += 1;
        let epoch = self.next_epoch;
        let (model, thinking, done, elicit) = (self.model.clone(), self.thinking, self.done_tx.clone(), self.elicit);
        let permissions = self.permissions;
        let context_limit = self.context_limit;
        let wire = self.wire.clone();
        tokio::task::spawn_local(async move {
            let result = open_session(
                model,
                thinking,
                permissions,
                context_limit,
                epoch,
                cwd,
                resume,
                replay,
                elicit,
                mcp_servers,
                system_prompt,
                wire,
            )
            .await;
            let _ = done.send(Done::Opened { reply, result });
        });
    }

    fn on_done(&mut self, d: Done) {
        match d {
            Done::Listed { reply, rows, next } => match reply {
                ListReply::V1(r) => {
                    let _ = r.respond(v1::list_response(rows, next));
                }
                ListReply::V2(r) => {
                    let _ = r.respond(v2::list_response(rows, next));
                }
            },
            Done::Models { sid, epoch, models } => {
                let Some(s) = self.sessions.get_mut(&sid).filter(|s| s.epoch == epoch) else { return };
                let before = s.models.len();
                for m in models {
                    if !s.models.contains(&m) {
                        s.models.push(m);
                    }
                }
                if s.models.len() != before {
                    match &self.wire {
                        Some(Wire::V1(cx)) => v1::send_update(
                            cx,
                            &sid,
                            acp_v1::schema::SessionUpdate::ConfigOptionUpdate(acp_v1::schema::ConfigOptionUpdate::new(
                                s.v1_config_options(),
                            )),
                        ),
                        Some(Wire::V2(cx)) => v2::send_update(
                            cx,
                            &sid,
                            acp_v2::schema::SessionUpdate::ConfigOptionUpdate(acp_v2::schema::ConfigOptionUpdate::new(
                                s.v2_config_options(),
                            )),
                        ),
                        None => {}
                    }
                }
            }
            Done::V2ClientReqFinished { sid, epoch, req_id } => {
                if let (Some(Wire::V2(cx)), Some(s)) =
                    (&self.wire, self.sessions.get_mut(&sid).filter(|s| s.epoch == epoch))
                {
                    s.v2.finish_client_req(cx, &sid, &req_id);
                }
            }
            Done::V2Closed { responder } => {
                let _ = responder.respond(acp_v2::schema::CloseSessionResponse::new());
            }
            Done::Opened { reply, result } => {
                let o = match result {
                    Ok(o) => o,
                    Err(e) => {
                        reply.fail(err_msg(ErrorCode::INTERNAL_ERROR, e.to_string()));
                        return;
                    }
                };
                let Opened { sid, session, ev_rx, notice_rx, providers } = *o;
                if self.sessions.contains_key(&sid) {
                    let _ = session.cmd.send(Command::Exit);
                    tokio::task::spawn_local(async move {
                        let _ = session.task.await;
                        session.host.shutdown_all().await;
                    });
                    reply.fail(err_msg(ErrorCode::INVALID_REQUEST, "session is already open"));
                    return;
                }
                let epoch = session.epoch;
                tokio::task::spawn_local(forward_events(sid.clone(), epoch, ev_rx, self.ev_tx.clone()));
                tokio::task::spawn_local(forward(
                    sid.clone(),
                    epoch,
                    notice_rx,
                    self.ev_tx.clone(),
                    AgentEvent::Notice,
                ));
                self.sessions.insert(sid.clone(), session);
                let s = &self.sessions[&sid];
                match reply {
                    OpenReply::V1New(r) => {
                        let resp = acp_v1::schema::NewSessionResponse::new(sid.clone())
                            .config_options(s.v1_config_options())
                            .modes(v1::session_modes(&s.ctx, s.advertised.mode.as_deref()));
                        let _ = r.respond(resp);
                        if let Some(Wire::V1(cx)) = &self.wire {
                            v1::send_update(
                                cx,
                                &sid,
                                acp_v1::schema::SessionUpdate::AvailableCommandsUpdate(
                                    acp_v1::schema::AvailableCommandsUpdate::new(v1::available_commands(&s.ctx)),
                                ),
                            );
                        }
                    }
                    OpenReply::V1Load(r) => {
                        let resp = acp_v1::schema::LoadSessionResponse::new()
                            .config_options(s.v1_config_options())
                            .modes(v1::session_modes(&s.ctx, s.advertised.mode.as_deref()));
                        let _ = r.respond(resp);
                        if let Some(Wire::V1(cx)) = &self.wire {
                            v1::send_update(
                                cx,
                                &sid,
                                acp_v1::schema::SessionUpdate::AvailableCommandsUpdate(
                                    acp_v1::schema::AvailableCommandsUpdate::new(v1::available_commands(&s.ctx)),
                                ),
                            );
                        }
                    }
                    OpenReply::V1Resume(r) => {
                        let resp = acp_v1::schema::ResumeSessionResponse::new()
                            .config_options(s.v1_config_options())
                            .modes(v1::session_modes(&s.ctx, s.advertised.mode.as_deref()));
                        let _ = r.respond(resp);
                        if let Some(Wire::V1(cx)) = &self.wire {
                            v1::send_update(
                                cx,
                                &sid,
                                acp_v1::schema::SessionUpdate::AvailableCommandsUpdate(
                                    acp_v1::schema::AvailableCommandsUpdate::new(v1::available_commands(&s.ctx)),
                                ),
                            );
                        }
                    }
                    OpenReply::V2New(r) => {
                        let resp = acp_v2::schema::NewSessionResponse::new(sid.clone())
                            .config_options(s.v2_config_options())
                            .available_commands(v2::available_commands(&s.ctx));
                        let _ = r.respond(resp);
                    }
                    OpenReply::V2Resume(r) => {
                        // v2 requires a current state_update before every session/resume response.
                        if let Some(Wire::V2(cx)) = &self.wire {
                            v2::send_update(cx, &sid, s.v2.current_state_update());
                        }
                        let resp = acp_v2::schema::ResumeSessionResponse::new()
                            .config_options(s.v2_config_options())
                            .available_commands(v2::available_commands(&s.ctx));
                        let _ = r.respond(resp);
                    }
                }
                let done = self.done_tx.clone();
                tokio::task::spawn_local(async move {
                    if let Ok(Ok(rows)) =
                        tokio::time::timeout(Duration::from_secs(10), providers.gateway_models()).await
                    {
                        let models = rows.into_iter().map(|m| m.id).collect();
                        let _ = done.send(Done::Models { sid, epoch, models });
                    }
                });
            }
        }
    }

    fn on_event(&mut self, sid: &str, epoch: u64, e: AgentEvent) {
        if self.sessions.get(sid).is_none_or(|s| s.epoch != epoch) {
            return;
        }
        if matches!(e, AgentEvent::Exit) {
            if let Some(mut s) = self.sessions.remove(sid) {
                if let Some(p) = s.v1_prompt.take() {
                    let _ = p.respond_with_error(err_msg(ErrorCode::INTERNAL_ERROR, "agent exited"));
                }
                if let Some(Wire::V2(cx)) = &self.wire {
                    s.v2.cancel_pending_client_reqs(cx);
                    if s.v2.active_turn {
                        s.v2.active_turn = false;
                        v2::send_update(
                            cx,
                            sid,
                            s.v2.state_idle(Some(acp_v2::schema::StopReason::Error(
                                acp_v2::schema::ErrorStopReason::new().error(acp_v2::schema::Error::new(
                                    ErrorCode::INTERNAL_ERROR.value(),
                                    "agent exited",
                                )),
                            ))),
                        );
                    }
                }
                s.v2.cancel_held_prompts();
                if let Some(p) = s.pending_cfg.take() {
                    p.reply.fail(err_msg(ErrorCode::INTERNAL_ERROR, "agent exited"));
                }
            }
            return;
        }
        let Some(wire) = self.wire.clone() else { return };
        match wire {
            Wire::V1(cx) => self.on_event_v1(&cx, sid, e),
            Wire::V2(cx) => self.on_event_v2(&cx, sid, epoch, e),
        }
    }

    fn on_event_v1(&mut self, cx: &acp_v1::ConnectionTo<agent_client_protocol::Client>, sid: &str, e: AgentEvent) {
        let (notices, elicit) = (self.notices, self.elicit);
        let Some(s) = self.sessions.get_mut(sid) else { return };
        match &e {
            AgentEvent::Text(_) => s.streamed = true,
            AgentEvent::BlockEnd | AgentEvent::TurnEnd { .. } => s.streamed = false,
            _ => {}
        }
        match e {
            AgentEvent::Status(st) => {
                if !s.models.contains(&st.model_id) {
                    s.models.push(st.model_id.clone());
                }
                let cur = Advertised {
                    model: st.model_id.clone(),
                    thinking: st.thinking.clone(),
                    persistent: st.persistent,
                    mode: st.mode.clone(),
                };
                let changed = s.advertised != cur;
                let mode_changed = s.advertised.mode != cur.mode;
                let satisfied = s.pending_cfg.as_ref().is_some_and(|p| match p.config.as_str() {
                    "model" => cur.model == p.value || s.advertised.model != cur.model,
                    "thinking" => cur.thinking == p.value,
                    _ => mode_id(cur.mode.as_deref()) == p.value,
                });
                s.advertised = cur;
                if satisfied {
                    let p = s.pending_cfg.take().expect("checked above");
                    match p.reply {
                        PendingReply::V1Mode(r) => {
                            let _ = r.respond(acp_v1::schema::SetSessionModeResponse::new());
                        }
                        PendingReply::V1Config(r) => {
                            let _ =
                                r.respond(acp_v1::schema::SetSessionConfigOptionResponse::new(s.v1_config_options()));
                        }
                        PendingReply::V2Config(_) => {}
                    }
                } else if changed {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::ConfigOptionUpdate(acp_v1::schema::ConfigOptionUpdate::new(
                            s.v1_config_options(),
                        )),
                    );
                }
                if mode_changed {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::CurrentModeUpdate(acp_v1::schema::CurrentModeUpdate::new(
                            mode_id(s.advertised.mode.as_deref()).to_string(),
                        )),
                    );
                }
                if let Some(used) = st.context_tokens.filter(|_| st.context_window > 0)
                    && s.used != Some(used)
                {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::UsageUpdate(acp_v1::schema::UsageUpdate::new(
                            used,
                            u64::from(st.context_window),
                        )),
                    );
                }
                s.used = st.context_tokens;
                if st.title != s.title {
                    if let Some(t) = &st.title {
                        v1::send_update(
                            cx,
                            sid,
                            acp_v1::schema::SessionUpdate::SessionInfoUpdate(
                                acp_v1::schema::SessionInfoUpdate::new().title(t.clone()),
                            ),
                        );
                    }
                    s.title = st.title;
                }
            }
            AgentEvent::TurnFailed => s.failed = true,
            AgentEvent::TurnEnd { aborted } => {
                s.v1_stream.clear();
                s.plan_call = None;
                let failed = std::mem::take(&mut s.failed);
                let reason = s.last_error.take();
                if let Some(p) = s.v1_prompt.take() {
                    if failed {
                        let _ = p.respond_with_error(err_msg(
                            ErrorCode::INTERNAL_ERROR,
                            reason.unwrap_or_else(|| "the turn failed".into()),
                        ));
                    } else {
                        let stop = if aborted {
                            acp_v1::schema::StopReason::Cancelled
                        } else {
                            acp_v1::schema::StopReason::EndTurn
                        };
                        let _ = p.respond(acp_v1::schema::PromptResponse::new(stop));
                    }
                }
            }
            AgentEvent::Error(m) => {
                s.last_error = Some(m.clone());
                if let Some(p) = s.pending_cfg.take() {
                    p.reply.fail(err_msg(ErrorCode::INVALID_PARAMS, m));
                } else {
                    eprintln!("{m}");
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::AgentMessageChunk(acp_v1::schema::ContentChunk::new(
                            acp_v1::schema::ContentBlock::from(format!("**Error:** {m}\n\n")),
                        )),
                    );
                }
            }
            AgentEvent::Notice(m) => {
                v1::notice(cx, notices, s.v1_prompt.is_some(), sid, acp_v1::schema::NoticeSeverity::Info, m)
            }
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                if std::mem::take(&mut s.streamed) {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::AgentMessageChunk(acp_v1::schema::ContentChunk::new(
                            acp_v1::schema::ContentBlock::from("\n\n— retrying; the reply starts over below —\n\n"),
                        )),
                    );
                }
                v1::notice(
                    cx,
                    notices,
                    s.v1_prompt.is_some(),
                    sid,
                    acp_v1::schema::NoticeSeverity::Warning,
                    mu_base::events::retry_notice(attempt, max_attempts, delay, &reason),
                );
            }
            AgentEvent::Failover { from, to, attempt, total } => {
                if std::mem::take(&mut s.streamed) {
                    v1::send_update(
                        cx,
                        sid,
                        acp_v1::schema::SessionUpdate::AgentMessageChunk(acp_v1::schema::ContentChunk::new(
                            acp_v1::schema::ContentBlock::from(
                                "\n\n— rate-limited attempt abandoned; the reply starts over below —\n\n",
                            ),
                        )),
                    );
                }
                s.v1_stream.clear();
                v1::notice(
                    cx,
                    notices,
                    s.v1_prompt.is_some(),
                    sid,
                    acp_v1::schema::NoticeSeverity::Warning,
                    format!("{from} unavailable. Trying failover {attempt}/{total}: {to}"),
                );
            }
            AgentEvent::FailoverEnd { model, success } => {
                let msg = if success {
                    format!("Switched session model to {model}")
                } else {
                    format!("Failover stopped; session model remains {model}")
                };
                v1::notice(cx, notices, s.v1_prompt.is_some(), sid, acp_v1::schema::NoticeSeverity::Info, msg);
            }
            AgentEvent::Compacted { before, after } => v1::notice(
                cx,
                notices,
                s.v1_prompt.is_some(),
                sid,
                acp_v1::schema::NoticeSeverity::Info,
                format!("compacted {before}→{after} tokens"),
            ),
            AgentEvent::ToolOutput { id, chunk } => {
                if let Some(u) = s.v1_stream.append(&id, &chunk, &s.cwd) {
                    v1::send_update(cx, sid, u);
                }
            }
            AgentEvent::ToolStart { id, name, args, builtin } => {
                if s.mode_tools.contains(&name) {
                    s.plan_call = Some(id.clone());
                }
                for u in
                    v1::translate_with(&s.cwd, AgentEvent::ToolStart { id, name, args, builtin }, true, &s.mode_tools)
                {
                    v1::send_update(cx, sid, u);
                }
            }
            AgentEvent::ToolEnd { id, name, output } => {
                s.v1_stream.end(&id);
                for u in v1::translate_with(&s.cwd, AgentEvent::ToolEnd { id, name, output }, true, &s.mode_tools) {
                    v1::send_update(cx, sid, u);
                }
            }
            AgentEvent::Jobs(list) => {
                for u in s.v1_jobs.update(&list, &mut s.v1_stream, &s.cwd) {
                    v1::send_update(cx, sid, u);
                }
            }
            AgentEvent::JobOutput { id, tail } => {
                if let Some(u) = s.v1_jobs.output(&id, tail, &mut s.v1_stream, &s.cwd) {
                    v1::send_update(cx, sid, u);
                }
            }
            AgentEvent::Approve { request, reply } => {
                tokio::task::spawn_local(v1::approve_tool(cx.clone(), sid.to_string(), request, reply));
            }
            AgentEvent::Ask { questions, reply } => {
                if elicit {
                    tokio::task::spawn_local(v1::ask_user(cx.clone(), sid.to_string(), questions, reply));
                }
            }
            AgentEvent::Review { request, reply } => {
                let call = s.plan_call.take().unwrap_or_else(|| "plan-review".to_string());
                tokio::task::spawn_local(v1::review(cx.clone(), sid.to_string(), call, request, reply));
            }
            e => {
                for u in v1::translate_with(&s.cwd, e, true, &s.mode_tools) {
                    v1::send_update(cx, sid, u);
                }
            }
        }
    }

    fn on_event_v2(
        &mut self,
        cx: &acp_v2::ConnectionTo<agent_client_protocol::Client>,
        sid: &str,
        epoch: u64,
        e: AgentEvent,
    ) {
        let elicit = self.elicit;
        let done_tx = self.done_tx.clone();
        let Some(s) = self.sessions.get_mut(sid) else { return };
        match &e {
            AgentEvent::Text(_) => s.streamed = true,
            AgentEvent::BlockEnd => {
                s.streamed = false;
                s.v2.reset_block();
            }
            AgentEvent::TurnEnd { .. } => {
                s.streamed = false;
                s.v2.reset_block();
            }
            _ => {}
        }
        match e {
            AgentEvent::Status(st) => {
                if !s.models.contains(&st.model_id) {
                    s.models.push(st.model_id.clone());
                }
                let cur = Advertised {
                    model: st.model_id.clone(),
                    thinking: st.thinking.clone(),
                    persistent: st.persistent,
                    mode: st.mode.clone(),
                };
                let changed = s.advertised != cur;
                let satisfied = s.pending_cfg.as_ref().is_some_and(|p| match p.config.as_str() {
                    "model" => cur.model == p.value || s.advertised.model != cur.model,
                    "thinking" => cur.thinking == p.value,
                    _ => mode_id(cur.mode.as_deref()) == p.value,
                });
                s.advertised = cur;
                if satisfied {
                    let p = s.pending_cfg.take().expect("checked above");
                    if let PendingReply::V2Config(r) = p.reply {
                        let _ = r.respond(acp_v2::schema::SetSessionConfigOptionResponse::new(s.v2_config_options()));
                    }
                } else if changed {
                    v2::send_update(
                        cx,
                        sid,
                        acp_v2::schema::SessionUpdate::ConfigOptionUpdate(acp_v2::schema::ConfigOptionUpdate::new(
                            s.v2_config_options(),
                        )),
                    );
                }
                if let Some(used) = st.context_tokens.filter(|_| st.context_window > 0)
                    && s.used != Some(used)
                {
                    v2::send_update(
                        cx,
                        sid,
                        acp_v2::schema::SessionUpdate::UsageUpdate(
                            acp_v2::schema::UsageUpdate::new().used(used).size(u64::from(st.context_window)),
                        ),
                    );
                }
                s.used = st.context_tokens;
                if st.title != s.title {
                    if let Some(t) = &st.title {
                        v2::send_update(
                            cx,
                            sid,
                            acp_v2::schema::SessionUpdate::SessionInfoUpdate(
                                acp_v2::schema::SessionInfoUpdate::new().title(t.clone()),
                            ),
                        );
                    }
                    s.title = st.title;
                }
            }
            AgentEvent::TurnFailed => s.failed = true,
            AgentEvent::TurnEnd { aborted } => {
                s.plan_call = None;
                let failed = std::mem::take(&mut s.failed);
                let reason = s.last_error.take();
                if s.v2.active_turn {
                    s.v2.active_turn = false;
                    let stop = if failed {
                        acp_v2::schema::StopReason::Error(acp_v2::schema::ErrorStopReason::new().error(
                            acp_v2::schema::Error::new(
                                ErrorCode::INTERNAL_ERROR.value(),
                                reason.unwrap_or_else(|| "the turn failed".into()),
                            ),
                        ))
                    } else if aborted {
                        acp_v2::schema::StopReason::Cancelled
                    } else {
                        acp_v2::schema::StopReason::EndTurn
                    };
                    v2::send_update(cx, sid, s.v2.state_idle(Some(stop)));
                    if !aborted && !failed {
                        while !s.v2.active_turn
                            && let Some(held) = s.v2.held.pop_front()
                        {
                            insert_v2_prompt(cx, sid, s, held.responder, held.raw_blocks, held.input);
                        }
                    }
                }
            }
            AgentEvent::Error(m) => {
                s.last_error = Some(m.clone());
                if let Some(p) = s.pending_cfg.take() {
                    p.reply.fail(err_msg(ErrorCode::INVALID_PARAMS, m));
                } else {
                    eprintln!("{m}");
                    let msg_id = s.v2.agent_message_id();
                    v2::send_update(
                        cx,
                        sid,
                        acp_v2::schema::SessionUpdate::AgentMessageChunk(acp_v2::schema::ContentChunk::new(
                            acp_v2::schema::ContentBlock::from(format!("**Error:** {m}\n\n")),
                            msg_id,
                        )),
                    );
                }
            }
            AgentEvent::Notice(m) => v2::notice(cx, sid, acp_v2::schema::NoticeSeverity::Info, m),
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                if std::mem::take(&mut s.streamed) {
                    s.v2.reset_block();
                    let msg_id = s.v2.agent_message_id();
                    v2::send_update(
                        cx,
                        sid,
                        acp_v2::schema::SessionUpdate::AgentMessageChunk(acp_v2::schema::ContentChunk::new(
                            acp_v2::schema::ContentBlock::from("\n\n— retrying; the reply starts over below —\n\n"),
                            msg_id,
                        )),
                    );
                    s.v2.reset_block();
                }
                v2::notice(
                    cx,
                    sid,
                    acp_v2::schema::NoticeSeverity::Warning,
                    mu_base::events::retry_notice(attempt, max_attempts, delay, &reason),
                );
            }
            AgentEvent::Failover { from, to, attempt, total } => {
                if std::mem::take(&mut s.streamed) {
                    s.v2.reset_block();
                    let msg_id = s.v2.agent_message_id();
                    v2::send_update(
                        cx,
                        sid,
                        acp_v2::schema::SessionUpdate::AgentMessageChunk(acp_v2::schema::ContentChunk::new(
                            acp_v2::schema::ContentBlock::from(
                                "\n\n— rate-limited attempt abandoned; the reply starts over below —\n\n",
                            ),
                            msg_id,
                        )),
                    );
                    s.v2.reset_block();
                }
                v2::notice(
                    cx,
                    sid,
                    acp_v2::schema::NoticeSeverity::Warning,
                    format!("{from} unavailable. Trying failover {attempt}/{total}: {to}"),
                );
            }
            AgentEvent::FailoverEnd { model, success } => {
                let msg = if success {
                    format!("Switched session model to {model}")
                } else {
                    format!("Failover stopped; session model remains {model}")
                };
                v2::notice(cx, sid, acp_v2::schema::NoticeSeverity::Info, msg);
            }
            AgentEvent::Compacted { before, after } => {
                v2::notice(cx, sid, acp_v2::schema::NoticeSeverity::Info, format!("compacted {before}→{after} tokens"))
            }
            AgentEvent::ToolOutput { id, chunk } => {
                if let Some(u) = s.v2.on_tool_output(&id, &chunk, &s.cwd) {
                    v2::send_update(cx, sid, u);
                }
            }
            AgentEvent::ToolStart { id, name, args, builtin } => {
                if s.mode_tools.contains(&name) {
                    s.plan_call = Some(id.clone());
                }
                for u in s.v2.translate(&s.cwd, AgentEvent::ToolStart { id, name, args, builtin }, true, &s.mode_tools)
                {
                    v2::send_update(cx, sid, u);
                }
            }
            AgentEvent::ToolEnd { id, name, output } => {
                for u in s.v2.translate(&s.cwd, AgentEvent::ToolEnd { id, name, output }, true, &s.mode_tools) {
                    v2::send_update(cx, sid, u);
                }
            }
            AgentEvent::Jobs(list) => {
                for u in s.v2.on_jobs(&list, &s.cwd) {
                    v2::send_update(cx, sid, u);
                }
            }
            AgentEvent::JobOutput { id, tail } => {
                if let Some(u) = s.v2.on_job_output(&id, tail, &s.cwd) {
                    v2::send_update(cx, sid, u);
                }
            }
            AgentEvent::Approve { request, reply } => {
                let sid_owned = sid.to_string();
                let done = done_tx.clone();
                if let Some(req_id) = v2::start_approve_tool(cx.clone(), sid_owned.clone(), request, reply, move |id| {
                    let _ = done.send(Done::V2ClientReqFinished { sid: sid_owned, epoch, req_id: id });
                }) {
                    s.v2.track_client_req(cx, sid, req_id);
                }
            }
            AgentEvent::Ask { questions, reply } => {
                if elicit {
                    let sid_owned = sid.to_string();
                    let done = done_tx.clone();
                    let req_id = v2::start_ask_user(cx.clone(), sid_owned.clone(), questions, reply, move |id| {
                        let _ = done.send(Done::V2ClientReqFinished { sid: sid_owned, epoch, req_id: id });
                    });
                    s.v2.track_client_req(cx, sid, req_id);
                }
            }
            AgentEvent::Review { request, reply } => {
                let call = s.plan_call.take().unwrap_or_else(|| "plan-review".to_string());
                let sid_owned = sid.to_string();
                let done = done_tx.clone();
                let req_id = v2::start_review(cx.clone(), sid_owned.clone(), call, request, reply, move |id| {
                    let _ = done.send(Done::V2ClientReqFinished { sid: sid_owned, epoch, req_id: id });
                });
                s.v2.track_client_req(cx, sid, req_id);
            }
            e => {
                for u in s.v2.translate(&s.cwd, e, true, &s.mode_tools) {
                    v2::send_update(cx, sid, u);
                }
            }
        }
    }

    fn next_flush(&self) -> Option<Instant> {
        self.sessions.values().filter_map(|s| s.v1_stream.next_due()).min()
    }

    fn flush_due(&mut self) {
        let Some(Wire::V1(cx)) = &self.wire else { return };
        let now = Instant::now();
        for (sid, s) in &mut self.sessions {
            for u in s.v1_stream.due(now, &s.cwd) {
                v1::send_update(cx, sid, u);
            }
        }
    }

    async fn shutdown(&mut self) {
        let sessions: Vec<Session> = self.sessions.drain().map(|(_, s)| s).collect();
        for mut s in sessions {
            if let Some(Wire::V2(cx)) = &self.wire {
                s.v2.cancel_pending_client_reqs(cx);
            }
            s.v2.cancel_held_prompts();
            let _ = s.cmd.send(Command::KillJobs(None));
            let _ = s.cmd.send(Command::Cancel);
            let _ = s.cmd.send(Command::Exit);
            let _ = s.task.await;
            s.host.shutdown_all().await;
        }
    }
}

/// Inserts a v2 prompt: acknowledges with `{messageId}`, emits `user_message` with that id,
/// transitions to `running`, and dispatches the command.
fn insert_v2_prompt(
    cx: &acp_v2::ConnectionTo<agent_client_protocol::Client>,
    sid: &str,
    s: &mut Session,
    responder: acp_v2::Responder<acp_v2::schema::PromptResponse>,
    raw_blocks: Vec<acp_v2::schema::ContentBlock>,
    input: UserInput,
) {
    let msg_id = s.v2.next_message_id();
    let _ = responder.respond(acp_v2::schema::PromptResponse::new(msg_id.clone()));
    v2::send_update(
        cx,
        sid,
        acp_v2::schema::SessionUpdate::UserMessage(acp_v2::schema::UserMessage::new(msg_id).content(raw_blocks)),
    );
    s.v2.active_turn = true;
    v2::send_update(cx, sid, s.v2.state_running());

    let finish_sync = |s: &mut Session| {
        s.v2.active_turn = false;
        v2::send_update(cx, sid, s.v2.state_idle(Some(acp_v2::schema::StopReason::EndTurn)));
    };

    match commands::parse(&s.ctx, &input.text) {
        Parsed::Plain => {
            let _ = s.cmd.send(Command::Prompt(input));
        }
        Parsed::Prompt(text) => {
            let command = Some(input.text.trim().to_string());
            let _ =
                s.cmd.send(Command::Prompt(UserInput { text, images: input.images, command, ..Default::default() }));
        }
        Parsed::Compact(focus) => {
            let _ = s.cmd.send(Command::Compact(focus));
        }
        Parsed::Review(focus) => {
            let _ = s.cmd.send(Command::Review(focus));
        }
        Parsed::Mode { name, prompt: Some(text) } => {
            let _ = s.cmd.send(Command::Mode { name, prompt: Some(text) });
        }
        Parsed::Mode { name, prompt: None } => {
            let _ = s.cmd.send(Command::Mode { name, prompt: None });
            finish_sync(s);
        }
        Parsed::Rename(title) => {
            let _ = s.cmd.send(Command::Rename(title));
            finish_sync(s);
        }
        Parsed::SetContextLimit(max) => {
            let _ = s.cmd.send(Command::SetContextLimit(max));
            finish_sync(s);
        }
        Parsed::Reply(text) => {
            let reply_id = s.v2.next_message_id();
            v2::send_update(
                cx,
                sid,
                acp_v2::schema::SessionUpdate::AgentMessageChunk(acp_v2::schema::ContentChunk::new(
                    acp_v2::schema::ContentBlock::from(format!("{text}\n")),
                    reply_id,
                )),
            );
            finish_sync(s);
        }
    }
}

fn delete_session_file(sid: &str) -> Result<(), Error> {
    let cwd = std::env::current_dir().unwrap_or_default();
    match list::find_id(&cwd, sid) {
        Ok(path) => {
            match owner::owner(&path) {
                Owner::Free => {}
                Owner::Live { pid, .. } if pid == std::process::id() => {}
                Owner::Live { pid, .. } => {
                    return Err(err_msg(ErrorCode::INVALID_REQUEST, format!("session is open in process {pid}")));
                }
                Owner::Unknown => {
                    return Err(err_msg(ErrorCode::INVALID_REQUEST, "session is in use"));
                }
            }
            std::fs::remove_file(&path)
                .map_err(|e| err_msg(ErrorCode::INTERNAL_ERROR, format!("cannot delete the session: {e}")))
        }
        Err(_) => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_session(
    model: Option<String>,
    thinking: Option<Thinking>,
    permissions: Option<PermissionMode>,
    context_limit: Option<bool>,
    epoch: u64,
    cwd: PathBuf,
    resume: Option<PathBuf>,
    replay: bool,
    elicit: bool,
    mcp_servers: Vec<McpServer>,
    system_prompt: Option<SystemPromptOverride>,
    wire: Option<Wire>,
) -> Result<Box<Opened>> {
    let mut loaded = {
        let cwd = cwd.clone();
        tokio::task::spawn_blocking(move || setup::load(&cwd))
            .await
            .map_err(|e| anyhow!("loading the config failed: {e}"))?
    };
    if !mcp_servers.is_empty() {
        loaded.merge_mcp_servers(mcp_servers);
    }
    let Setup { cfgs, ctx, host, providers, notice_tx, notice_rx } = setup::build(&cwd, loaded);
    let (spec, level, thinking_source) = pick_model(&cfgs, &providers, model.clone(), thinking)?;
    drop(notice_tx);
    let run = agent::RunConfig {
        pin_model: model.is_some() && resume.is_some(),
        model_selector: crate::cli::select::selector_provenance(&cfgs, model.as_deref()),
        thinking_source,
        pin_thinking: thinking.is_some() && resume.is_some(),
        permission_mode: permissions,
        excluded: if elicit { vec!["chart", "diagram", "present"] } else { vec!["ask", "chart", "diagram", "present"] },
        system_prompt,
        ..Default::default()
    };
    let AgentHandle { cmd: cmd_tx, ev: mut ev_rx, task, .. } = build_agent(
        AgentSetup {
            providers: providers.clone(),
            plugins: host.clone(),
            ctx: ctx.clone(),
            model: spec,
            thinking: level,
            deliver: crate::workflow::deliver::detached_starter(),
            run,
            output_schema: None,
        },
        cwd.clone(),
        Mode::Acp,
    );
    let mode_tools: Vec<String> = ctx.modes.iter().map(|m| m.exit.tool.clone()).collect();
    let known = resume.as_deref().map(list::id_of);
    let _ = cmd_tx.send(match resume {
        Some(p) => Command::Resume(p),
        None => Command::EnsureSession,
    });
    if let Some(max) = context_limit {
        let _ = cmd_tx.send(Command::SetContextLimit(max));
    }

    let mut v2_state = v2::SessionV2::default();
    let ready = loop {
        match ev_rx.recv().await {
            Some(AgentEvent::Status(s)) if s.session_path.is_some() => break Ok(s),
            Some(AgentEvent::Error(e)) => break Err(anyhow!(e)),
            Some(AgentEvent::Exit) | None => break Err(anyhow!("agent exited during startup")),
            Some(e) => {
                if let (true, Some(sid)) = (replay, &known) {
                    match &wire {
                        Some(Wire::V1(cx)) => {
                            for u in v1::translate_with(&cwd, e, false, &mode_tools) {
                                v1::send_update(cx, sid, u);
                            }
                        }
                        Some(Wire::V2(cx)) => {
                            for u in v2_state.translate(&cwd, e, false, &mode_tools) {
                                v2::send_update(cx, sid, u);
                            }
                        }
                        None => {}
                    }
                }
            }
        }
    };
    if let (true, Some(sid), Some(Wire::V2(cx))) = (replay, &known, &wire)
        && ready.is_ok()
    {
        v2::send_update(cx, sid, acp_v2::schema::SessionUpdate::ReplayComplete(acp_v2::schema::ReplayComplete::new()));
    }
    let st = match ready {
        Ok(st) => st,
        Err(e) => {
            let _ = cmd_tx.send(Command::Exit);
            let _ = task.await;
            host.shutdown_all().await;
            return Err(e);
        }
    };
    let sid = known.unwrap_or_else(|| list::id_of(Path::new(st.session_path.as_deref().unwrap_or(""))));
    let mut models: Vec<String> = providers.cached_models().into_iter().map(|m| m.id).collect();
    if !models.contains(&st.model_id) {
        models.push(st.model_id.clone());
    }
    let session = Session {
        cmd: cmd_tx,
        cwd,
        ctx,
        host,
        task,
        v1_prompt: None,
        failed: false,
        last_error: None,
        streamed: false,
        pending_cfg: None,
        models,
        advertised: Advertised { model: st.model_id, thinking: st.thinking, persistent: st.persistent, mode: st.mode },
        providers: providers.clone(),
        used: st.context_tokens,
        title: st.title,
        v1_stream: v1::Stream::default(),
        v1_jobs: v1::Jobs::default(),
        v2: v2_state,
        mode_tools,
        plan_call: None,
        epoch,
    };
    Ok(Box::new(Opened { sid, session, ev_rx, notice_rx, providers }))
}

async fn forward_events(
    sid: String,
    epoch: u64,
    rx: UnboundedReceiver<AgentEvent>,
    tx: UnboundedSender<(String, u64, AgentEvent)>,
) {
    forward(sid.clone(), epoch, rx, tx.clone(), |e| e).await;
    let _ = tx.send((sid, epoch, AgentEvent::Exit));
}

async fn forward<T: 'static>(
    sid: String,
    epoch: u64,
    mut rx: UnboundedReceiver<T>,
    tx: UnboundedSender<(String, u64, AgentEvent)>,
    f: fn(T) -> AgentEvent,
) {
    while let Some(e) = rx.recv().await {
        if tx.send((sid.clone(), epoch, f(e))).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_dead_agent_task_ends_its_session() {
        let (etx, erx) = tokio::sync::mpsc::unbounded_channel();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(mu_common::unwind::catch_future(async move {
            let _etx = etx;
            panic!("agent died");
        }));
        assert!(task.await.expect("task completed").is_err());
        forward_events("s".into(), 3, erx, tx).await;
        let (sid, epoch, e) = rx.recv().await.expect("an event");
        assert_eq!((sid.as_str(), epoch), ("s", 3));
        assert!(matches!(e, AgentEvent::Exit));
    }

    #[test]
    fn session_ids_cannot_escape_the_session_dir() {
        assert!(list::valid_id("0198abcd"));
        assert!(!list::valid_id(""));
        assert!(!list::valid_id("../x"));
    }
}
