//! Daily conversation beyond sending: older history, slash commands, model and thinking, retry and the artifacts of
//! a question. Every operation is the agent's own wire command or host call; what this device cannot do says so.

use std::collections::HashSet;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_base::tool::ToolOutput;
use mu_front::commands::{COMMANDS, busy_refusal, is_builtin};
use mu_front::context_cmd::{self, ContextCmd};
use mu_front::host::complete::score;
use mu_front::host::completion::{COMPLETIONS, Completions, EXPAND, Expanded};
use mu_front::host::history::{HISTORY_PAGE, Page};
use mu_front::host::images::{IMAGE_BYTES, ImageBytes, ImageReply};
use mu_front::host::models::{MODEL_ROWS, ModelKind, ModelRows, SET_MODEL_EXCLUDED, SetModelExcluded};
use mu_front::limits::PAGE_BYTES;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::live_host::AttachedCall;
use crate::settings::HostChannel;
use crate::wire::{Action, ArtifactType, IMAGE_MAX, snapshot_token};
use crate::{MobileClient, MobileError, Snapshot, failed};

/// The largest artifact fetched for display, in bytes of the stored copy: one host reply holds its base64.
pub const ARTIFACT_MAX: u64 = 4 << 20;
const MAX_NAME: usize = 200;
const SNAPSHOT_PAGE_WAIT: Duration = Duration::from_secs(30);
/// The `history_page` budget sent with a request for one tool output.
const TOOL_BUDGET: usize = 24 * 1024;
const OUTPUT_GONE: &str = "The transcript changed while loading this output";

/// Whether the row of call `id` still waits for the output `token` names.
fn awaits_output(snapshot: &Snapshot, id: &str, token: &str) -> bool {
    snapshot.rows.iter().any(|r| r.tool.as_ref().is_some_and(|t| t.id == id && t.deferred.as_deref() == Some(token)))
}

fn has_output(snapshot: &Snapshot, id: &str, token: &str) -> bool {
    snapshot
        .rows
        .iter()
        .any(|r| r.tool.as_ref().is_some_and(|t| t.id == id && t.loaded_token.as_deref() == Some(token)))
}

impl MobileClient {
    fn session_command(&self, name: &str, arg: String) -> Result<(), MobileError> {
        let command = session_command(name, arg)?;
        let (reply, result) = oneshot::channel();
        self.dispatch(Action::SessionCommand { command, reply }, None)?;
        result.blocking_recv().map_err(|_| failed("Session ended before sending the command"))?.map_err(failed)
    }

    pub(crate) fn stored_bytes(&self, blob: String) -> Result<Vec<u8>, MobileError> {
        let args = serde_json::to_value(ImageBytes { blob }).map_err(failed)?;
        let reply: ImageReply = self.host_answer(IMAGE_BYTES, args)?;
        STANDARD.decode(reply.data_b64).map_err(|e| failed(format!("bad artifact data: {e}")))
    }

    fn turn_running(&self) -> bool {
        self.state.lock().unwrap().session.as_ref().is_some_and(|session| session.view.borrow().running)
    }

    fn require_idle(&self, what: &str) -> Result<(), MobileError> {
        if self.turn_running() {
            Err(failed(format!("Finish or interrupt the running turn to {what}")))
        } else {
            Ok(())
        }
    }
}

const AGENT_COMMANDS: &[&str] = &[
    "retry",
    "model",
    "thinking",
    "rename",
    "permissions",
    "compact",
    "cd",
    "refresh",
    "reload",
    "fork",
    "debug",
    "handoff",
];
const NATIVE_COMMANDS: &[(&str, &str)] = &[
    ("session", "Show the session details and estimated context usage"),
    ("rewind", "Return to a point in the conversation"),
    ("new", "Open the new agent form"),
    ("agents", "Open the agents list"),
    ("copy", "Select transcript blocks to copy"),
    ("jobs", "Inspect background jobs"),
    ("message", "Send a message to another agent"),
    ("plans", "Browse parked plans"),
    ("deliver", "Run a parked plan in its own worktree"),
    ("schedule", "Manage scheduled prompts"),
    ("skills", "Inspect available skills"),
    ("plugins", "Inspect host plugins"),
    ("context", "Manage context trust, or /context limit max|reset"),
    ("usage", "Show costs, tokens and provider limits"),
    ("image", "Choose an image from this device"),
    ("upload", "Send a photo or file from this device to the host"),
    ("open", "Browse, share and open files on the host"),
    ("move", "Move this idle session to another saved connection"),
    ("resume", "Search and resume a saved session"),
    ("archive", "Archive this session, or accept the agent's offer"),
    ("unarchive", "Return this archived session to the active ones"),
    ("roles", "Open model roles in Settings"),
    ("modelset", "Open model sets in Settings"),
    ("web", "Open web search in Settings"),
    ("login", "Open accounts in Settings"),
    ("logout", "Open stored sign-ins and keys in Settings"),
    ("memory", "Open memory in Settings"),
    ("dependencies", "Open dependencies in Settings"),
    ("mcp", "Open MCP servers in Settings"),
    ("settings", "Open Settings"),
];

fn native_command(name: &str) -> Option<&'static str> {
    NATIVE_COMMANDS.iter().find_map(|&(id, desc)| (name == id).then_some(desc))
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Suggestion {
    /// Without the leading `/`.
    pub name: String,
    pub desc: String,
    pub needs_arg: bool,
    /// Words the command takes as its argument, such as thinking levels.
    pub args: Vec<String>,
    pub available: bool,
    /// Why an unavailable command is, or what an available one needs.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelChoice {
    /// `provider/model`, or `@role`.
    pub id: String,
    pub detail: String,
    /// Whether the user took the model out of the switcher; `None` for a role and on a host that cannot hide.
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ArtifactContent {
    pub kind: ArtifactType,
    pub name: String,
    pub mime_type: String,
    pub text: Option<String>,
    pub image: Option<Vec<u8>>,
}

fn unavailable(name: &str) -> String {
    match name {
        "detach" | "exit" | "quit" => "Use Detach in the toolbar.".into(),
        "reconnect" => "Use Reconnect in the conversation when disconnected.".into(),
        "review" => "Use Changes to inspect the worktree. Plan review opens when the agent asks.".into(),
        "reply" => "Use Select and Quote in the conversation.".into(),
        "todo" => "Use the progress button in the conversation.".into(),
        "hotkeys" => "Open Settings > Hardware Shortcuts.".into(),
        "theme" => "Not available on iPhone or iPad: open Settings > Appearance.".into(),
        "remote" => "Connect directly to saved hosts from Agents, or edit remotes in Settings > Remotes.".into(),
        _ => "Not available on iPhone or iPad: use a desktop or terminal client.".into(),
    }
}

fn suggestion(name: &str, desc: &str, needs_arg: bool, args: Vec<String>) -> Suggestion {
    if let Some(desc) = native_command(name) {
        return Suggestion {
            name: name.into(),
            desc: desc.into(),
            needs_arg: false,
            args: Vec::new(),
            available: true,
            note: String::new(),
        };
    }
    if name == "cd" {
        return Suggestion {
            name: name.into(),
            desc: desc.into(),
            needs_arg: true,
            args,
            available: true,
            note: String::new(),
        };
    }
    let builtin = is_builtin(name);
    let (available, note) = match (builtin, AGENT_COMMANDS.contains(&name)) {
        (true, false) => (false, unavailable(name)),
        (true, true) => (true, String::new()),
        (false, _) => (true, String::new()),
    };
    Suggestion { name: name.into(), desc: desc.into(), needs_arg, args, available, note }
}

/// The built-in commands alone, for a host that cannot list its own.
#[uniffi::export]
pub fn builtin_suggestions() -> Vec<Suggestion> {
    COMMANDS
        .iter()
        .map(|c| suggestion(c.name, c.desc, c.needs_arg, command_args(c.name)))
        .chain(
            NATIVE_COMMANDS
                .iter()
                .filter(|(name, _)| !is_builtin(name))
                .map(|(name, desc)| suggestion(name, desc, false, Vec::new())),
        )
        .collect()
}

fn command_args(name: &str) -> Vec<String> {
    match name {
        "thinking" => Thinking::levels(false).iter().map(|n| (*n).to_owned()).collect(),
        "permissions" => PermissionMode::NAMES.iter().map(|n| (*n).to_owned()).collect(),
        "debug" => vec!["request".into()],
        _ => Vec::new(),
    }
}

fn from_completions(c: Completions) -> Vec<Suggestion> {
    let mut seen = HashSet::new();
    let mut list: Vec<_> = c
        .entries
        .into_iter()
        .filter(|e| seen.insert(e.name.clone()))
        .map(|e| {
            let args = if is_builtin(&e.name) { command_args(&e.name) } else { Vec::new() };
            suggestion(&e.name, &e.desc, e.needs_arg, args)
        })
        .collect();
    list.extend(builtin_suggestions().into_iter().filter(|s| seen.insert(s.name.clone())));
    list
}

/// The commands matching what follows the slash, best first; an empty query lists them all.
#[uniffi::export]
pub fn rank_suggestions(all: Vec<Suggestion>, query: String) -> Vec<Suggestion> {
    let mut hits: Vec<(u32, Suggestion)> =
        all.into_iter().filter_map(|s| score(&query, &s.name).map(|n| (n, s))).collect();
    hits.sort_by(|(a, x), (b, y)| {
        (b / 1000).cmp(&(a / 1000)).then(y.available.cmp(&x.available)).then(b.cmp(a)).then(x.name.cmp(&y.name))
    });
    hits.into_iter().map(|(_, s)| s).collect()
}

/// The name a line starts with, when it is a slash command: `/retry`, `/thinking high`. A path such as `/tmp/x` is
/// a message.
#[uniffi::export]
pub fn slash_name(line: String) -> Option<String> {
    let rest = line.trim().strip_prefix('/')?;
    let name = rest.split_whitespace().next()?;
    (!name.contains('/')).then(|| name.to_owned())
}

fn words(line: &str) -> (String, String) {
    let rest = line.trim().trim_start_matches('/');
    match rest.split_once(char::is_whitespace) {
        Some((name, arg)) => (name.to_owned(), arg.trim().to_owned()),
        None => (rest.to_owned(), String::new()),
    }
}

fn session_command(name: &str, arg: String) -> Result<mu_base::events::Command, MobileError> {
    use mu_base::events::Command;
    if arg.len() > crate::wire::MAX_PROMPT_BYTES {
        return Err(failed("Command argument is too long"));
    }
    Ok(match name {
        "compact" => Command::Compact((!arg.is_empty()).then_some(arg)),
        "context" => match context_cmd::parse(&arg).map_err(failed)? {
            ContextCmd::Limit(max) => Command::SetContextLimit(max),
            _ => return Err(failed("Unknown session action")),
        },
        "cd" if !arg.is_empty() && !hidden(&arg) => Command::SetCwd(arg.into()),
        "refresh" if arg.is_empty() || arg == "status" => Command::RefreshStatus,
        "reload" if arg.is_empty() => Command::ReloadConfig,
        "handoff" if arg == "--local" => Command::Handoff,
        "handoff" => return Err(failed("usage: /handoff --local")),
        "cd" => return Err(failed("usage: /cd <directory>")),
        "refresh" => return Err(failed("usage: /refresh [status]")),
        "reload" => return Err(failed("usage: /reload")),
        _ => return Err(failed("Unknown session action")),
    })
}

fn permissions_usage() -> MobileError {
    failed("usage: /permissions ask|edits|yolo")
}

fn hidden(s: &str) -> bool {
    s.chars().any(crate::wire::hides)
}

fn blob_name(blob: &str) -> bool {
    !blob.is_empty() && blob.len() <= 128 && blob.chars().all(|c| c.is_ascii_alphanumeric())
}

fn detail(kind: &ModelKind) -> String {
    match kind {
        ModelKind::Direct { provider, .. } => provider.clone(),
        ModelKind::Gateway { native, .. } => native.clone().unwrap_or_else(|| "gateway".into()),
        ModelKind::Runtime { runtime, .. } => runtime.clone(),
        ModelKind::Listed => "listed".into(),
    }
}

#[uniffi::export]
impl HostChannel {
    /// Runtime model caches belong to the host process, so refresh and read on the same stream.
    pub fn model_choices(&self, refresh: bool) -> Result<Vec<ModelChoice>, MobileError> {
        if refresh {
            self.models_refresh()?;
        }
        let rows: ModelRows = self.typed(MODEL_ROWS, &())?;
        let roles = rows.roles.iter().filter(|r| r.value.is_some()).map(|r| ModelChoice {
            id: format!("@{}", r.name),
            detail: r.row(),
            hidden: None,
        });
        let models = rows.rows.into_iter().map(|r| ModelChoice {
            detail: detail(&r.kind),
            hidden: rows.excluded.as_ref().map(|e| e.contains(&r.id)),
            id: r.id,
        });
        Ok(roles.chain(models).collect())
    }

    /// Takes a concrete model out of the session switcher, or puts it back.
    pub fn set_model_excluded(&self, id: String, excluded: bool) -> Result<(), MobileError> {
        self.typed::<_, ModelRows>(SET_MODEL_EXCLUDED, &SetModelExcluded { id, excluded }).map(drop)
    }
}

#[uniffi::export]
impl MobileClient {
    /// Reads the page before the transcript's first row and puts it in front. An observer can page too.
    pub fn load_earlier(&self) -> Result<(), MobileError> {
        let (upto, session_path, input, mut view) = {
            let state = self.state.lock().unwrap();
            let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
            let snapshot = session.view.borrow();
            let upto = snapshot.earlier.clone().ok_or_else(|| failed("There is no earlier history"))?;
            (upto, snapshot.session_path.clone(), session.input.clone(), session.view.clone())
        };
        if snapshot_token(&upto) {
            let (reply, result) = oneshot::channel();
            input
                .try_send(Action::LoadSnapshotPage { upto, reply })
                .map_err(|_| failed("Session busy or disconnected"))?;
            return self
                .runtime
                .block_on(async { timeout(SNAPSHOT_PAGE_WAIT, result).await })
                .map_err(|_| failed("Loading earlier history timed out"))?
                .map_err(|_| failed("The session changed while the page was read"))?
                .map_err(failed);
        }
        if session_path.is_empty() {
            return Err(failed("The agent has not said where its session is stored"));
        }
        let args = json!({
            "session": session_path, "upto": upto, "budget": PAGE_BYTES, "timings": true, "compact": true,
            "usage": true,
        });
        let page: Page = self.host_answer(HISTORY_PAGE, args)?;
        input
            .try_send(Action::Prepend { upto: upto.clone(), events: page.events, earlier: page.earlier })
            .map_err(|_| failed("The session changed while the page was read"))?;
        self.runtime.block_on(async {
            timeout(SNAPSHOT_PAGE_WAIT, view.wait_for(|s| !s.ready || s.earlier.as_ref() != Some(&upto)))
                .await
                .map_err(|_| failed("Loading earlier history timed out"))?
                .map(|_| ())
                .map_err(|_| failed("The session changed while the page was read"))
        })
    }

    /// Fetches the output a tool row holds back and publishes the row with it. An observer can read it too.
    pub fn load_tool_result(&self, id: String, token: String) -> Result<(), MobileError> {
        let session_path = {
            let state = self.state.lock().unwrap();
            let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
            let snapshot = session.view.borrow();
            if !awaits_output(&snapshot, &id, &token) {
                return if has_output(&snapshot, &id, &token) { Ok(()) } else { Err(failed(OUTPUT_GONE)) };
            }
            snapshot.session_path.clone()
        };
        let output: ToolOutput = if snapshot_token(&token) {
            self.attached_call(|reply| AttachedCall::ToolResult { token: token.clone(), reply })?
        } else {
            if session_path.is_empty() {
                return Err(failed("The agent has not said where its session is stored"));
            }
            let args = json!({
                "session": session_path, "upto": token, "budget": TOOL_BUDGET, "tool": id, "timings": true,
            });
            self.host_answer(HISTORY_PAGE, args)?
        };
        let action = Action::ToolResult { id: id.clone(), token: token.clone(), output: Box::new(output) };
        let mut view = self.control_session(action)?;
        let loaded = self.runtime.block_on(async {
            timeout(SNAPSHOT_PAGE_WAIT, view.wait_for(|s| !s.ready || !awaits_output(s, &id, &token)))
                .await
                .map(|s| s.map(|s| s.ready && has_output(&s, &id, &token)))
        });
        match loaded {
            Ok(Ok(true)) => Ok(()),
            Ok(_) => Err(failed(OUTPUT_GONE)),
            Err(_) => Err(failed("Loading the output timed out")),
        }
    }

    /// The agent's commands for the composer's menu, built-ins this client cannot run marked unavailable. A host
    /// that cannot list falls back to the built-ins alone, which is not an error.
    pub fn slash_suggestions(&self, cwd: String) -> Vec<Suggestion> {
        let cwd = Some(cwd.as_str()).filter(|c| !c.trim().is_empty());
        match self.host_answer_in::<Completions>(cwd, COMPLETIONS, Value::Null) {
            Ok(c) => from_completions(c),
            Err(_) => builtin_suggestions(),
        }
    }

    /// Runs `/name arg`: a command this client supports, or a skill or custom command the host expands to a prompt.
    pub fn run_slash(&self, line: String, cwd: String) -> Result<(), MobileError> {
        let (name, arg) = words(&line);
        if name.is_empty() {
            return Err(failed("Type a command after the slash"));
        }
        let context_limit = name == "context" && arg.split_whitespace().next() == Some("limit");
        if !context_limit && native_command(&name).is_some() {
            return Err(failed(format!("/{name} opens a native control")));
        }
        if is_builtin(&name) {
            if !context_limit && !AGENT_COMMANDS.contains(&name.as_str()) {
                return Err(failed(format!("/{name}: {}", unavailable(&name))));
            }
            if let Some(why) = busy_refusal(&name, &arg, self.turn_running()) {
                return Err(failed(why));
            }
            return match name.as_str() {
                "retry" => self.retry(),
                "debug" if arg == "request" => {
                    let (reply, result) = oneshot::channel();
                    self.control_session(Action::DebugRequest(reply))?;
                    result
                        .blocking_recv()
                        .map_err(|_| failed("Session ended before running /debug request"))?
                        .map_err(failed)
                }
                "debug" => Err(failed("usage: /debug request")),
                "model" => self.set_model(arg),
                "thinking" => self.set_thinking(arg),
                "permissions" if arg.is_empty() => self.dispatch(Action::ShowPermissions, None),
                "permissions" => self.set_permissions(arg),
                "rename" => self.rename(arg),
                "fork" if arg.is_empty() => self.fork_session(),
                "fork" => Err(failed("usage: /fork")),
                _ => self.session_command(&name, arg),
            };
        }
        let cwd = Some(cwd.as_str()).filter(|c| !c.trim().is_empty());
        match self.host_answer_in::<Expanded>(cwd, EXPAND, json!((&name, arg)))? {
            Expanded::Prompt(text) => {
                let steer = self.turn_running();
                // The typed invocation travels with the prompt: the host trusts its own skill and command files to
                // grant what they declare.
                self.submit_invocation(text, line.trim().to_owned(), steer)
            }
            Expanded::Mode { name, prompt } => self.enter_mode(name, prompt),
            Expanded::UnknownSkill | Expanded::UnknownCommand => Err(failed(format!("Unknown command /{name}"))),
        }
    }

    /// `/<mode> [prompt]`: the agent turns the mode on and runs the prompt; the same name with the mode already on
    /// and no prompt leaves it. Refused while a turn runs.
    pub fn enter_mode(&self, name: String, prompt: Option<String>) -> Result<(), MobileError> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > MAX_NAME || hidden(&name) {
            return Err(failed("A mode name is one visible line"));
        }
        let prompt = prompt.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty());
        self.require_idle("change mode")?;
        self.dispatch(Action::EnterMode { name, prompt }, None)
    }

    pub fn exit_mode(&self) -> Result<(), MobileError> {
        self.require_idle("leave the mode")?;
        if self.snapshot().mode.is_empty() {
            return Err(failed("No mode is on"));
        }
        self.dispatch(Action::ExitMode, None)
    }

    /// `/retry`: resends the last request after a failed or aborted turn, without a new prompt.
    pub fn retry(&self) -> Result<(), MobileError> {
        if !self.snapshot().can_retry {
            return Err(failed("Nothing to retry: the last turn did not fail or stop"));
        }
        self.dispatch(Action::Retry, None)
    }

    /// Resends only the active HTTP request, without aborting the turn or interrupting a tool.
    pub fn restart_request(&self) -> Result<(), MobileError> {
        let (reply, result) = oneshot::channel();
        self.dispatch(Action::RestartRequest(reply), None)?;
        result.blocking_recv().map_err(|_| failed("Session ended before restarting the request"))?.map_err(failed)
    }

    pub fn set_model(&self, id: String) -> Result<(), MobileError> {
        let id = id.trim().to_owned();
        if id.is_empty() {
            return Err(failed("Choose a model: /model <provider/model>"));
        }
        if id.chars().count() > MAX_NAME || hidden(&id) {
            return Err(failed("A model name is one visible line"));
        }
        self.dispatch(Action::SetModel(id), None)
    }

    /// The levels a model with thinking takes, lowest first.
    pub fn thinking_levels(&self) -> Vec<String> {
        Thinking::levels(self.snapshot().persistent).iter().map(|n| (*n).to_owned()).collect()
    }

    pub fn set_thinking(&self, level: String) -> Result<(), MobileError> {
        let parsed = Thinking::parse(level.trim().to_lowercase().as_str())
            .ok_or_else(|| failed(format!("Thinking is one of {}", Thinking::NAMES.join(", "))))?;
        if !self.snapshot().reasoning {
            return Err(failed("This model has no thinking levels"));
        }
        self.dispatch(Action::SetThinking(parsed), None)
    }

    /// Sets this session's permission mode (`ask`, `edits`, `yolo`); allowed while a turn runs. Other sessions and
    /// the host's default are not touched.
    pub fn set_permissions(&self, mode: String) -> Result<(), MobileError> {
        let mode = PermissionMode::parse(mode.trim()).ok_or_else(permissions_usage)?;
        self.dispatch(Action::SetPermissions(mode), None)
    }

    /// The bytes of a transcript image whose row did not carry them, from the agent's host. Blocks on the network.
    pub fn transcript_image(&self, blob: String) -> Result<Vec<u8>, MobileError> {
        if !blob_name(&blob) {
            return Err(failed("This image has no stored copy"));
        }
        let bytes = self.stored_bytes(blob)?;
        if bytes.len() > IMAGE_MAX {
            return Err(failed("The image is too large to view here"));
        }
        if mu_base::image::sniff(&bytes).is_none() {
            return Err(failed("The stored image is not a png, jpeg, gif or webp image"));
        }
        Ok(bytes)
    }

    /// The artifact of an option of the question on screen: an image or document fetched from the agent's host, on
    /// the user's request. A web link is opened by the app after confirming; a path on the agent's machine is not
    /// shown.
    pub fn open_artifact(&self, request: u64, question: u32, option: u32) -> Result<ArtifactContent, MobileError> {
        let shown = self
            .snapshot()
            .request
            .filter(|r| r.id == request)
            .ok_or_else(|| failed("This request is no longer pending"))?;
        let artifact = shown
            .questions
            .get(question as usize)
            .and_then(|q| q.artifacts.get(option as usize))
            .and_then(Option::as_ref)
            .ok_or_else(|| failed("This option has nothing to inspect"))?;
        let content = |text, image| ArtifactContent {
            kind: artifact.kind,
            name: artifact.name.clone(),
            mime_type: artifact.mime_type.clone(),
            text,
            image,
        };
        match artifact.kind {
            ArtifactType::Web => Ok(content(Some(artifact.target.clone()), None)),
            ArtifactType::Remote => Err(failed(format!(
                "{} is a file on the agent's machine: this device cannot show it. Open it from another client.",
                artifact.target
            ))),
            ArtifactType::Image | ArtifactType::Document => {
                if artifact.bytes > ARTIFACT_MAX {
                    return Err(failed(format!(
                        "{} is {} bytes: too large to view here (limit {ARTIFACT_MAX})",
                        artifact.name, artifact.bytes
                    )));
                }
                if !blob_name(&artifact.blob) {
                    return Err(failed("The agent named no stored copy of this artifact"));
                }
                let bytes = self.stored_bytes(artifact.blob.clone())?;
                if bytes.len() as u64 > ARTIFACT_MAX {
                    return Err(failed("The artifact is too large to view here"));
                }
                if artifact.kind == ArtifactType::Image {
                    if mu_base::image::sniff(&bytes).is_none() {
                        return Err(failed("The artifact is not a png, jpeg, gif or webp image"));
                    }
                    return Ok(content(None, Some(bytes)));
                }
                if bytes.contains(&0) {
                    return Err(failed("The document is not text"));
                }
                Ok(content(Some(String::from_utf8_lossy(&bytes).into_owned()), None))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use mu_base::events::{
        AgentEvent, Artifact, ArtifactKind, AskOption, AskQuestion, Command, StatusSnapshot, Timing,
    };
    use mu_base::wire::{AgentLine, ClientLine, MIN_WIRE, Role, WIRE, WireCommand, WireEvent, event_line};
    use mu_base::wire::{from_line, to_line};
    use mu_testutil::wait_until;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};
    use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
    use russh::{Channel, ChannelId};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    use super::*;
    use crate::demo::until;
    use std::time::Duration;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn s(name: &str, available: bool) -> Suggestion {
        Suggestion {
            name: name.into(),
            desc: String::new(),
            needs_arg: false,
            args: vec![],
            available,
            note: String::new(),
        }
    }

    #[test]
    fn suggestions_rank_by_match_and_list_what_cannot_run_as_unavailable() {
        let all = builtin_suggestions();
        let by = |name: &str| all.iter().find(|s| s.name == name).unwrap();
        for ok in AGENT_COMMANDS.iter().copied().chain(NATIVE_COMMANDS.iter().map(|(name, _)| *name)) {
            assert!(by(ok).available && by(ok).note.is_empty(), "{ok}");
        }
        for no in ["review", "theme", "detach"] {
            assert!(!by(no).available && !by(no).note.is_empty(), "{no}");
        }
        assert_eq!(by("thinking").args, ["off", "low", "medium", "high", "xhigh", "max"]);
        let names = |q: &str| rank_suggestions(all.clone(), q.into()).into_iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names("ret")[0], "retry");
        assert_eq!(names("th")[0], "thinking");
        assert_eq!(names("").len(), all.len());
        assert!(names("zzzz").is_empty());
        let tie = rank_suggestions(vec![s("mock", false), s("model", true)], "mo".into());
        assert_eq!(tie.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["model", "mock"], "available first");
    }

    #[test]
    fn session_commands_preserve_paths_and_focus_as_data_and_validate_arguments() {
        use mu_base::events::Command;
        let dir = "~/work/a b; $(printf data)";
        assert!(
            matches!(session_command("cd", dir.into()).unwrap(), Command::SetCwd(p) if p == std::path::Path::new(dir))
        );
        assert!(session_command("cd", "a\nb".into()).is_err());
        assert!(
            matches!(session_command("compact", "keep tests\nand results".into()).unwrap(), Command::Compact(Some(f)) if f == "keep tests\nand results")
        );
        assert!(matches!(session_command("compact", String::new()).unwrap(), Command::Compact(None)));
        assert!(matches!(session_command("refresh", "status".into()).unwrap(), Command::RefreshStatus));
        assert!(session_command("refresh", "context".into()).is_err());
        assert!(matches!(session_command("reload", String::new()).unwrap(), Command::ReloadConfig));
        assert!(matches!(session_command("handoff", "--local".into()).unwrap(), Command::Handoff));
        assert!(session_command("handoff", String::new()).is_err());
        assert!(matches!(session_command("context", "limit max".into()).unwrap(), Command::SetContextLimit(true)));
        assert!(matches!(session_command("context", "limit  reset".into()).unwrap(), Command::SetContextLimit(false)));
        for bad in ["limit", "limit 500k", "limit max now", "trust /x"] {
            assert!(session_command("context", bad.into()).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_a_command_word_starts_a_slash_command_and_a_path_is_a_message() {
        assert_eq!(slash_name("/retry".into()).as_deref(), Some("retry"));
        assert_eq!(slash_name("  /thinking high".into()).as_deref(), Some("thinking"));
        for message in ["hello", "/tmp/x look at this", "/", "  /  ", "text /retry"] {
            assert_eq!(slash_name(message.into()), None, "{message}");
        }
        assert_eq!(words("/thinking  high "), ("thinking".into(), "high".into()));
        assert_eq!(words("/retry"), ("retry".into(), String::new()));
    }

    fn pending(request: wire_view::Request) -> MobileClient {
        let client = MobileClient::new().unwrap();
        let (_output, view) =
            tokio::sync::watch::channel(crate::Snapshot { request: Some(request), ..Default::default() });
        let (input, _actions) = mpsc::channel(1);
        let task = client.runtime.spawn(std::future::pending());
        client.state.lock().unwrap().session = Some(crate::Session { task, input, view });
        client
    }

    use crate::wire as wire_view;

    fn refd(kind: ArtifactType, target: &str, bytes: u64, blob: &str) -> wire_view::ArtifactRef {
        wire_view::ArtifactRef {
            kind,
            name: target.rsplit('/').next().unwrap().into(),
            target: target.into(),
            bytes,
            mime_type: String::new(),
            blob: blob.into(),
        }
    }

    #[test]
    fn artifacts_open_only_for_the_pending_request_and_say_what_this_device_cannot_show() {
        let artifacts = vec![
            Some(refd(ArtifactType::Web, "https://example.com/a", 0, "")),
            Some(refd(ArtifactType::Remote, "/srv/app/out.html", 0, "")),
            Some(refd(ArtifactType::Image, "/srv/app/big.png", ARTIFACT_MAX + 1, "abc123")),
            Some(refd(ArtifactType::Document, "/srv/app/n.md", 10, "../escape")),
            None,
        ];
        let options = (0..artifacts.len()).map(|i| format!("o{i}")).collect();
        let request = wire_view::Request {
            id: 9,
            title: "t".into(),
            questions: vec![wire_view::Question {
                header: String::new(),
                context: String::new(),
                text: "q".into(),
                options,
                multi: false,
                skippable: false,
                artifacts,
            }],
        };
        let client = pending(request);
        let link = client.open_artifact(9, 0, 0).unwrap();
        assert_eq!((link.kind, link.text.as_deref()), (ArtifactType::Web, Some("https://example.com/a")));
        let why = |q, o, id| client.open_artifact(id, q, o).unwrap_err().to_string();
        assert!(why(0, 1, 9).contains("agent's machine"), "{}", why(0, 1, 9));
        assert!(why(0, 2, 9).contains("too large"));
        assert!(why(0, 3, 9).contains("no stored copy"));
        assert!(why(0, 4, 9).contains("nothing to inspect"));
        assert!(why(1, 0, 9).contains("nothing to inspect"));
        assert!(why(0, 0, 8).contains("no longer pending"));
    }

    // A loopback SSH host that scripts one agent's attach stream and answers host calls, logging both.
    #[derive(Default)]
    struct Log {
        sent: Vec<String>,
        calls: Vec<(String, Value)>,
    }

    #[derive(Clone)]
    struct Host(Arc<Mutex<Log>>);

    impl server::Server for Host {
        type Handler = Conn;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
            Conn { log: self.0.clone(), stdin: HashMap::new() }
        }
    }

    struct Conn {
        log: Arc<Mutex<Log>>,
        stdin: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
    }

    impl server::Handler for Conn {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            Ok(if user == "tester" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            let handle = session.handle();
            if command.contains("agent list") {
                session.channel_success(channel)?;
                session.data(channel, br#"{"sources":false,"agents":[]}"#.to_vec())?;
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(channel, 0).await;
                    let _ = handle.eof(channel).await;
                    let _ = handle.close(channel).await;
                });
                return Ok(());
            }
            if !(command.contains("host --stdio") || command.contains("attach --stdio")) {
                session.channel_failure(channel)?;
                return Ok(());
            }
            session.channel_success(channel)?;
            let (tx, rx) = mpsc::channel(16);
            self.stdin.insert(channel, tx);
            let log = self.log.clone();
            tokio::spawn(async move {
                let _ = serve(rx, &handle, channel, log).await;
                let _ = handle.eof(channel).await;
                let _ = handle.close(channel).await;
            });
            Ok(())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
            if let Some(tx) = self.stdin.get(&channel) {
                let _ = tx.send(data.to_vec()).await;
            }
            Ok(())
        }

        async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
            self.stdin.remove(&channel);
            Ok(())
        }
    }

    fn user(text: &str) -> AgentEvent {
        AgentEvent::user_prompt(text.to_owned())
    }

    fn answer(call: &str, args: &Value) -> Value {
        match call {
            "history_page" if args["tool"] == "t1" => json!(ToolOutput::ok("Archived command output")),
            "history_page" if args["upto"] == "e9" => {
                let mut events = vec![user("an older question"), AgentEvent::Text("an older answer".into())];
                if args["timings"] == true {
                    events.push(AgentEvent::Timing(Timing::Turn { started_ms: 1234, duration_ms: Some(50) }));
                }
                json!({"events": events, "earlier": "e4"})
            }
            "history_page" => {
                let mut events = vec![
                    user("an older question"),
                    AgentEvent::Text("the oldest answer".into()),
                    AgentEvent::ToolStart {
                        id: "t1".into(),
                        name: "bash".into(),
                        args: json!({"command": "git status"}),
                        builtin: true,
                    },
                    AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: ToolOutput::ok("full") },
                ];
                mu_base::wire::compact_tools(&mut events, |_, _| "entry-7".into());
                json!({"events": events, "earlier": null})
            }
            "completions" => json!({"entries": [
                {"name": "retry", "desc": "Resend", "needs_arg": false, "args": [], "arg_descs": []},
                {"name": "theme", "desc": "Pick a theme", "needs_arg": false, "args": [], "arg_descs": []},
                {"name": "deploy", "desc": "Ship it", "needs_arg": false, "args": [], "arg_descs": []},
            ], "error": null}),
            "model_rows" | "set_model_excluded" => {
                let mut assigned = mu_base::roles::unsaved("smol");
                assigned.value = Some("local/tiny".into());
                json!({"roles": [assigned, mu_base::roles::unsaved("spare")], "error": null,
                    "excluded": ["local/tiny"], "rows": [
                    {"id": "anthropic/claude-sonnet-5-5", "kind": {"Direct": {"provider": "anthropic", "key": null}}},
                    {"id": "local/tiny", "kind": "Listed"},
                ]})
            }
            "expand" if args[0] == "deploy" => json!({"Prompt": format!("deploy {}", args[1].as_str().unwrap())}),
            "expand" => json!("UnknownCommand"),
            "image_bytes" if args["blob"] == "img1" => json!({"data_b64": STANDARD.encode(PNG)}),
            "image_bytes" if args["blob"] == "doc1" => json!({"data_b64": STANDARD.encode("# Notes\nfull text")}),
            "image_bytes" => json!({"data_b64": STANDARD.encode([0u8, 1, 2])}),
            _ => Value::Null,
        }
    }

    fn ask() -> WireEvent {
        let option = |label: &str, artifact| AskOption {
            label: label.into(),
            description: None,
            preview: None,
            kind: None,
            artifact,
        };
        let stored = |kind, blob: &str, bytes, mime: &str| Artifact {
            kind,
            target: format!("/srv/app/{blob}"),
            blob: blob.into(),
            bytes,
            mime_type: mime.into(),
        };
        let link = Artifact {
            kind: ArtifactKind::Link,
            target: "https://example.com/spec".into(),
            blob: String::new(),
            bytes: 0,
            mime_type: String::new(),
        };
        let question = AskQuestion {
            question: "Which?".into(),
            context: None,
            header: None,
            options: vec![
                option("image", Some(stored(ArtifactKind::Image, "img1", PNG.len() as u64, "image/png"))),
                option("document", Some(stored(ArtifactKind::Document, "doc1", 17, "text/markdown"))),
                option("page", Some(link)),
                option("bad image", Some(stored(ArtifactKind::Image, "bad1", 3, "image/png"))),
                option("plain", None),
            ],
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        };
        WireEvent::Ask { id: 5, questions: vec![question] }
    }

    async fn serve(
        mut rx: mpsc::Receiver<Vec<u8>>,
        handle: &server::Handle,
        channel: ChannelId,
        log: Arc<Mutex<Log>>,
    ) -> anyhow::Result<()> {
        let send = |line: String| async move { handle.data(channel, format!("{line}\n").into_bytes()).await };
        let mut buf = Vec::new();
        let mut first = true;
        let mut discovered = false;
        while let Some(chunk) = rx.recv().await {
            buf.extend(chunk);
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line = String::from_utf8(buf.drain(..=i).collect())?;
                match from_line::<ClientLine>(line.trim_end())? {
                    ClientLine::Hello { role, host_only, .. } if first => {
                        first = false;
                        let hello = AgentLine::Hello {
                            wire: WIRE,
                            min_wire: Some(MIN_WIRE),
                            version: "t".into(),
                            host: json!({}),
                            codec: None,
                        };
                        let _ = send(to_line(&hello)).await;
                        if role == Role::Control && !host_only {
                            let status = StatusSnapshot {
                                model_id: "anthropic/claude-sonnet-5-5".into(),
                                model_name: "Sonnet".into(),
                                reasoning: true,
                                thinking: "medium".into(),
                                session_path: Some("/home/tester/.mu/sessions/s.jsonl".into()),
                                ..Default::default()
                            };
                            for e in [
                                AgentEvent::Earlier { upto: "e9".into() },
                                AgentEvent::Status(status),
                                user("recent question"),
                                AgentEvent::Text("recent answer".into()),
                                AgentEvent::Role { control: true, controller: None },
                            ] {
                                let _ = send(event_line(WireEvent::Event(e))).await;
                            }
                            let _ = send(event_line(WireEvent::CaughtUp)).await;
                        }
                    }
                    ClientLine::Host { id, call, args } => {
                        log.lock().unwrap().calls.push((call.clone(), args.clone()));
                        let mut result = answer(&call, &args);
                        match call.as_str() {
                            "refresh_sources" => result = json!(["gateway", "claude-code"]),
                            "refresh_source" if args == "gateway" => result = json!("gateway unavailable"),
                            "refresh_source" if args == "claude-code" => discovered = true,
                            "model_rows" if discovered => result["rows"].as_array_mut().unwrap().push(json!({
                                "id": "claude-code/opus", "kind": {"Runtime": {"runtime": "Claude Code", "detail": "Opus"}}
                            })),
                            _ => {}
                        }
                        let _ = send(to_line(&AgentLine::HostReply { id, result: Ok(result) })).await;
                    }
                    ClientLine::Detach => return Ok(()),
                    other => {
                        if matches!(&other, ClientLine::Command(WireCommand::Command(Command::Rename(_)))) {
                            let _ = send(event_line(ask())).await;
                        }
                        log.lock().unwrap().sent.push(to_line(&other));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_stored_conversation_is_read_and_paged_without_any_agent() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut host = Host(Arc::default());
        let log = host.0.clone();
        let service = rt.spawn(async move {
            let _ = host.run_on_socket(config, &listener).await;
        });
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));

        let client = MobileClient::new().unwrap();
        client.connect("127.0.0.1".into(), port, "tester".into(), pin, String::new()).unwrap();
        client.attach_cold("/s/t_abc.jsonl".into(), "Stored".into(), "/w".into()).unwrap();
        wait("the stored page", &mut || client.snapshot().ready);
        let read = client.snapshot();
        assert!(read.cold && !read.control && !read.running);
        assert_eq!((read.session_id.as_str(), read.title.as_str(), read.cwd.as_str()), ("abc", "Stored", "/w"));
        assert!(read.rows.iter().any(|r| r.text == "the oldest answer"));
        assert_eq!(read.status, "reading");
        assert!(client.prompt("hi".into()).is_err(), "a message needs an agent first");
        // Tool output pages in from the same stored conversation.
        let tool = read.rows.iter().find_map(|r| r.tool.clone()).unwrap();
        client.load_tool_result(tool.id, tool.deferred.unwrap()).unwrap();
        assert!(client.snapshot().rows.iter().any(|r| r.tool.as_ref().is_some_and(|t| t.deferred.is_none())));
        let log = log.lock().unwrap();
        assert!(log.sent.is_empty(), "no agent stream was opened: {:?}", log.sent);
        assert!(log.calls.iter().all(|(name, _)| name == "history_page"), "{:?}", log.calls);
        drop(log);
        client.detach();
        service.abort();
    }

    #[test]
    fn older_history_commands_models_and_artifacts_work_over_ssh_against_what_the_agent_says() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut host = Host(Arc::default());
        let log = host.0.clone();
        let service = rt.spawn(async move {
            let _ = host.run_on_socket(config, &listener).await;
        });
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let sent = || -> Vec<ClientLine> { log.lock().unwrap().sent.iter().map(|l| from_line(l).unwrap()).collect() };
        let calls = |name: &str| -> Vec<Value> {
            log.lock().unwrap().calls.iter().filter(|c| c.0 == name).map(|c| c.1.clone()).collect()
        };

        let client = MobileClient::new().unwrap();
        client.connect("127.0.0.1".into(), port, "tester".into(), pin, String::new()).unwrap();
        client.attach("a1".into(), false).unwrap();
        wait("a ready session", &mut || client.snapshot().ready);
        let first = client.snapshot();
        assert_eq!((first.model.as_str(), first.thinking.as_str(), first.reasoning), ("Sonnet", "medium", true));
        assert_eq!(first.earlier.as_deref(), Some("e9"));
        assert_eq!(first.session_path, "/home/tester/.mu/sessions/s.jsonl");
        assert!(!first.can_retry);

        // The page is read from the host that stores it, for the token the transcript waits on, then shown above.
        client.load_earlier().unwrap();
        assert_eq!(client.snapshot().earlier.as_deref(), Some("e4"));
        let rows = |c: &MobileClient| c.snapshot().rows.into_iter().map(|r| r.text).collect::<Vec<_>>();
        assert_eq!(rows(&client), ["an older question", "an older answer", "Turn", "recent question", "recent answer"]);
        let timed = client.snapshot();
        let turn = &timed.rows[2];
        assert_eq!((turn.role.as_str(), turn.started_ms, turn.duration_ms), ("timing", Some(1234), Some(50)));
        assert_eq!(timed.turn_started_ms, None);
        let asked = calls("history_page");
        assert_eq!(asked[0]["upto"], "e9");
        assert_eq!(asked[0]["session"], "/home/tester/.mu/sessions/s.jsonl");
        assert_eq!(asked[0]["timings"], true);
        assert_eq!(asked[0]["compact"], true);
        client.load_earlier().unwrap();
        assert!(client.snapshot().earlier.is_none());
        assert_eq!(rows(&client)[..2], ["an older question", "the oldest answer"].map(String::from)[..]);
        assert!(client.snapshot().rows[..2].iter().all(|r| r.duration_ms.is_none()));
        assert!(client.load_earlier().unwrap_err().to_string().contains("no earlier"));

        let tool = |c: &MobileClient| c.snapshot().rows.into_iter().find_map(|r| r.tool).unwrap();
        assert_eq!((tool(&client).deferred.as_deref(), tool(&client).output.as_str()), (Some("entry-7"), ""));
        assert!(client.load_tool_result("gone".into(), "entry-7".into()).is_err());
        client.load_tool_result("t1".into(), "entry-7".into()).unwrap();
        assert_eq!((tool(&client).deferred, tool(&client).output.as_str()), (None, "Archived command output"));
        client.load_tool_result("t1".into(), "entry-7".into()).unwrap();
        let fetched: Vec<_> = calls("history_page").into_iter().filter(|a| a["tool"] == "t1").collect();
        assert_eq!(fetched.len(), 1, "a loaded output is not read again");
        assert_eq!(
            (&fetched[0]["upto"], &fetched[0]["session"], &fetched[0]["budget"]),
            (&json!("entry-7"), &json!("/home/tester/.mu/sessions/s.jsonl"), &json!(24576))
        );

        // Model and thinking go to the agent as its own commands.
        client.set_thinking("HIGH".into()).unwrap();
        client.set_model("local/tiny".into()).unwrap();
        wait("both commands", &mut || sent().len() == 2);
        let commands: Vec<_> = sent()
            .into_iter()
            .map(|l| match l {
                ClientLine::Command(WireCommand::Command(c)) => c,
                other => panic!("{}", to_line(&other)),
            })
            .collect();
        assert!(matches!(&commands[0], Command::SetThinking(mu_base::models::Thinking::High)));
        assert!(matches!(&commands[1], Command::SetModel(m) if m == "local/tiny"));
        assert!(client.set_thinking("loud".into()).is_err() && client.set_model("  ".into()).is_err());
        assert_eq!(client.thinking_levels().len(), 6);
        let channel = client.open_host_channel(format!("tester@127.0.0.1:{port}/")).unwrap();
        assert_eq!(channel.model_choices(false).unwrap().len(), 3);
        let models = channel.model_choices(true).unwrap();
        // The assigned role comes first and stays listed though its model is hidden; an unset role is not offered.
        assert_eq!(
            models.iter().map(|m| (m.id.as_str(), m.detail.as_str(), m.hidden)).collect::<Vec<_>>(),
            [
                ("@smol", "local/tiny · custom role", None),
                ("anthropic/claude-sonnet-5-5", "anthropic", Some(false)),
                ("local/tiny", "listed", Some(true)),
                ("claude-code/opus", "Claude Code", Some(false)),
            ]
        );
        channel.set_model_excluded("local/tiny".into(), false).unwrap();
        assert_eq!(calls("set_model_excluded"), [json!({"id": "local/tiny", "excluded": false})]);

        // Suggestions come from the host; what this client cannot run is listed as such and refused with a reason.
        let all = client.slash_suggestions(String::new());
        let flags: Vec<_> = all.iter().map(|s| (s.name.as_str(), s.available)).collect();
        assert_eq!(&flags[..3], [("retry", true), ("theme", false), ("deploy", true)]);
        assert_eq!(flags.iter().filter(|(name, _)| *name == "retry").count(), 1);
        assert!(flags.contains(&("settings", true)), "native controls also work with an older completion list");
        assert!(flags.contains(&("review", false)));
        let refused = client.run_slash("/theme".into(), String::new()).unwrap_err().to_string();
        assert!(refused.contains("/theme") && refused.contains("Not available"), "{refused}");
        assert!(
            client.run_slash("/nope".into(), String::new()).unwrap_err().to_string().contains("Unknown command /nope")
        );
        assert!(client.run_slash("/model".into(), String::new()).is_err());
        let usage = client.run_slash("/permissions loud".into(), String::new()).unwrap_err().to_string();
        assert!(usage.contains("usage: /permissions ask|edits|yolo"), "{usage}");
        assert!(client.set_permissions(String::new()).is_err());
        client.run_slash("/thinking low".into(), String::new()).unwrap();
        client.run_slash("/deploy staging".into(), String::new()).unwrap();
        wait("the expanded prompt", &mut || sent().len() == 4);
        let tail = sent();
        assert!(matches!(
            &tail[2],
            ClientLine::Command(WireCommand::Command(Command::SetThinking(mu_base::models::Thinking::Low)))
        ));
        assert!(matches!(&tail[3], ClientLine::Message { command: Command::Prompt(p), .. }
            if p.text == "deploy staging" && p.command.as_deref() == Some("/deploy staging")));

        // Retry is refused while the last turn did not fail.
        assert!(client.retry().unwrap_err().to_string().contains("Nothing to retry"));

        // A question's artifacts are fetched from the host on request, checked against what they claim to be.
        client.rename("Ask me".into()).unwrap();
        wait("the question", &mut || client.snapshot().request.is_some());
        let shown = client.snapshot().request.unwrap();
        let kinds: Vec<_> = shown.questions[0].artifacts.iter().map(|a| a.as_ref().map(|a| a.kind)).collect();
        assert_eq!(
            kinds,
            [
                Some(ArtifactType::Image),
                Some(ArtifactType::Document),
                Some(ArtifactType::Web),
                Some(ArtifactType::Image),
                None
            ]
        );
        let image = client.open_artifact(5, 0, 0).unwrap();
        assert_eq!(image.image.as_deref(), Some(PNG));
        let doc = client.open_artifact(5, 0, 1).unwrap();
        assert_eq!(doc.text.as_deref(), Some("# Notes\nfull text"));
        assert_eq!(client.open_artifact(5, 0, 2).unwrap().text.as_deref(), Some("https://example.com/spec"));
        assert!(client.open_artifact(5, 0, 3).unwrap_err().to_string().contains("not a png"));
        let fetched: Vec<_> = calls("image_bytes").iter().map(|a| a["blob"].as_str().unwrap().to_owned()).collect();
        assert_eq!(fetched, ["img1", "doc1", "bad1"], "the link is never fetched from the host");

        assert_eq!(client.transcript_image("img1".into()).unwrap(), PNG);
        assert!(client.transcript_image("bad1".into()).unwrap_err().to_string().contains("not a png"));
        assert!(client.transcript_image("../escape".into()).unwrap_err().to_string().contains("no stored copy"));
        assert_eq!(calls("image_bytes").len(), 5, "a bad name is never sent to the host");
        service.abort();
    }

    #[test]
    fn a_queued_multiline_message_is_taken_back_intact_and_clear_empties_the_queue() {
        let client = MobileClient::sample_workspace().unwrap();
        client.attach("notes-sync".into(), false).unwrap();
        until(&client, |s| s.ready && s.control && s.request.is_some());
        let lines = "first line\nsecond line";
        // Steering goes ahead of the follow-up however they were sent.
        client.submit_message(lines.into(), Vec::new(), false).unwrap();
        client.submit_message("one".into(), Vec::new(), true).unwrap();
        client.submit_message("two".into(), Vec::new(), true).unwrap();
        let queued = ["Steer: one", "Steer: two", "After turn: first line second line"];
        until(&client, |s| s.queue == queued);

        client.take_newest_queued().unwrap();
        let taken = until(&client, |s| !s.restored_drafts.is_empty() && s.queue.len() == 2);
        assert_eq!(taken.restored_drafts[0].text, "two");
        assert_eq!(taken.queue, ["Steer: one", "After turn: first line second line"]);
        client.acknowledge_restored_drafts(taken.restored_drafts[0].id);
        until(&client, |s| s.restored_drafts.is_empty() && s.can_take_queued);

        client.submit_message("newest\nfollow-up".into(), Vec::new(), false).unwrap();
        until(&client, |s| s.queue.len() == 3);
        client.take_newest_queued().unwrap();
        let taken = until(&client, |s| !s.restored_drafts.is_empty() && s.queue.len() == 2);
        assert_eq!(taken.restored_drafts[0].text, "newest\nfollow-up");

        client.clear_queue().unwrap();
        let cleared = until(&client, |s| s.queue.is_empty());
        assert_eq!(cleared.restored_drafts, taken.restored_drafts, "clearing discards, it does not restore");
    }

    #[test]
    fn busy_slash_commands_follow_the_shared_policy_after_mobile_refusals() {
        use tokio::sync::watch;

        let client = MobileClient::new().unwrap();
        let (_state, view) =
            watch::channel(Snapshot { ready: true, control: true, running: true, ..Default::default() });
        let (input, mut actions) = mpsc::channel(1);
        let task = client.runtime.spawn(std::future::pending());
        client.state.lock().unwrap().session = Some(crate::Session { task, input, view });
        let run = |line: &str| client.run_slash(line.into(), String::new());
        let refusal = |line: &str| run(line).unwrap_err().to_string();
        for (name, arg) in [("cd", "/tmp"), ("handoff", "--local"), ("retry", ""), ("fork", "")] {
            assert_eq!(refusal(&format!("/{name} {arg}")), busy_refusal(name, arg, true).unwrap());
        }
        assert_eq!(refusal("/cd"), "usage: /cd <directory>");
        assert_eq!(refusal("/new"), "/new opens a native control");
        assert_eq!(refusal("/review"), format!("/review: {}", unavailable("review")));
        assert!(actions.try_recv().is_err(), "refused commands must not reach the agent");

        run("/model @review").unwrap();
        assert!(matches!(actions.try_recv().unwrap(), Action::SetModel(role) if role == "@review"));
    }

    #[test]
    fn typed_session_actions_reach_the_agent_and_show_their_outcome() {
        let client = MobileClient::sample_workspace().unwrap();
        client.attach("release-docs".into(), false).unwrap();
        until(&client, |s| s.ready && s.control);
        let run = |line: &str| client.run_slash(line.into(), String::new()).unwrap();
        let noticed = |text: &str| {
            until(&client, |s| s.rows.iter().any(|r| r.text == text));
        };
        run("/cd /home/demo/code/toolbox/docs");
        until(&client, |s| s.cwd == "/home/demo/code/toolbox/docs");
        run("/refresh status");
        noticed("Status refreshed");
        run("/reload");
        noticed("Configuration reloaded");
        run("/compact keep test results");
        noticed("Context compacted: keep test results");
        run("/context limit max");
        noticed("Context limit for demo/mini: max · 1000000 tokens · compact at 850000");
        until(&client, |s| s.context_window == 1_000_000);
        run("/context limit reset");
        noticed("Context limit for demo/mini: reset · 200000 tokens · compact at 170000");
        until(&client, |s| s.context_window == 200_000);
        let sheet = client.run_slash("/context".into(), String::new()).unwrap_err().to_string();
        assert!(sheet.contains("native control"), "{sheet}");
    }
}
