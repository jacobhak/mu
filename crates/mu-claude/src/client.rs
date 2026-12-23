//! Child process supervisor and bidirectional NDJSON client for Claude Code.

use crate::protocol::{
    HostReply, Inbound, ModelInfo, StreamFrame, UserMessage, classify_auth_error, parse_host_request,
    parse_init_models, parse_stream_frame,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const DEFAULT_MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const STDERR_RING_LIMIT: usize = 16 * 1024;
const CHANNEL_BOUND: usize = 256;

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Options for spawning one Claude Code subprocess.
#[derive(Debug, Clone)]
pub struct SpawnOpts {
    pub command: PathBuf,
    pub cwd: PathBuf,
    pub model: String,
    pub system_prompt_file: Option<PathBuf>,
    pub config_dir: Option<PathBuf>,
    /// Value for `--tools` (e.g. `""` for no builtins, `"Agent"` for native subagents).
    pub builtin_tools: String,
    /// Optional `--allowedTools` list.
    pub allowed_tools: Vec<String>,
    /// Whether to declare the in-process `mu` SDK MCP server.
    pub enable_mu_mcp: bool,
    /// Custom agents passed in `initialize.agents`.
    pub agents: Option<Value>,
    /// Hooks map passed in `initialize.hooks`.
    pub hooks: Option<Value>,
    /// Resume an existing CLI session by ID.
    pub resume_session_id: Option<String>,
    /// Fork the resumed session (`--fork-session`).
    pub fork_session: bool,
    /// Pass `--replay-user-messages`.
    pub replay_user_messages: bool,
    /// Set `DISABLE_AUTO_COMPACT=1`.
    pub disable_auto_compact: bool,
    /// Pass `--forward-subagent-text`.
    pub forward_subagent_text: bool,
    /// Set `CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS=1`.
    pub disable_builtin_agents: bool,
    pub extra_args: Vec<String>,
    pub extra_env: Vec<(String, String)>,
    pub init_timeout: Duration,
    pub control_timeout: Duration,
    pub max_line_bytes: usize,
}

impl SpawnOpts {
    pub fn new(command: PathBuf, cwd: PathBuf, model: impl Into<String>) -> Self {
        Self {
            command,
            cwd,
            model: model.into(),
            system_prompt_file: None,
            config_dir: None,
            builtin_tools: String::new(),
            allowed_tools: Vec::new(),
            enable_mu_mcp: true,
            agents: None,
            hooks: None,
            resume_session_id: None,
            fork_session: false,
            replay_user_messages: true,
            disable_auto_compact: true,
            forward_subagent_text: false,
            disable_builtin_agents: true,
            extra_args: Vec::new(),
            extra_env: Vec::new(),
            init_timeout: Duration::from_secs(30),
            control_timeout: Duration::from_secs(60),
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

#[derive(Default)]
struct StderrRing {
    lines: VecDeque<String>,
    bytes: usize,
}

impl StderrRing {
    fn push(&mut self, line: String) {
        self.bytes += line.len() + 1;
        self.lines.push_back(line);
        while self.bytes > STDERR_RING_LIMIT {
            if let Some(old) = self.lines.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.len() + 1);
            } else {
                break;
            }
        }
    }

    fn tail(&self) -> String {
        self.lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

/// Cloneable handle for writing to and issuing control requests on a running Claude Code child.
#[derive(Clone)]
pub struct ClientHandle {
    epoch: u64,
    control_tx: mpsc::Sender<String>,
    data_tx: mpsc::Sender<String>,
    pending: PendingMap,
    next_req_id: Arc<AtomicU64>,
    stderr: Arc<Mutex<StderrRing>>,
    control_timeout: Duration,
}

impl ClientHandle {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr.lock().map(|r| r.tail()).unwrap_or_default()
    }

    /// Write a user message to Claude Code's stdin data lane.
    pub async fn send_user(&self, msg: &UserMessage) -> Result<()> {
        let line = serde_json::to_string(&msg.to_wire())?;
        self.data_tx.send(line).await.map_err(|_| anyhow!("claude stdin closed"))
    }

    /// Reply to a CLI-initiated `HostRequest` on the high-priority control lane.
    pub async fn reply(&self, request_id: &str, reply: HostReply) -> Result<()> {
        let payload = match reply {
            HostReply::Success(v) => json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": request_id,
                    "response": v,
                }
            }),
            HostReply::Error(e) => json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": request_id,
                    "error": e,
                }
            }),
        };
        let line = serde_json::to_string(&payload)?;
        self.control_tx.send(line).await.map_err(|_| anyhow!("claude control lane closed"))
    }

    /// Issue a host-initiated `control_request` and await its `control_response`.
    pub async fn control(&self, request: Value) -> Result<Value> {
        self.control_with_timeout(request, self.control_timeout).await
    }

    pub async fn control_with_timeout(&self, request: Value, timeout: Duration) -> Result<Value> {
        let seq = self.next_req_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("mu_{}_{}", self.epoch, seq);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.pending.lock().map_err(|_| anyhow!("pending map poisoned"))?;
            guard.insert(id.clone(), tx);
        }
        let payload = json!({
            "type": "control_request",
            "request_id": id,
            "request": request,
        });
        let line = serde_json::to_string(&payload)?;
        if self.control_tx.send(line).await.is_err() {
            if let Ok(mut guard) = self.pending.lock() {
                guard.remove(&id);
            }
            bail!("claude control lane closed");
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => bail!("control request {id} failed: {e}"),
            Ok(Err(_)) => {
                let stderr = self.stderr_tail();
                if stderr.is_empty() {
                    bail!("claude exited during control request {id}");
                } else {
                    bail!("claude exited during control request {id}: {stderr}");
                }
            }
            Err(_) => {
                if let Ok(mut guard) = self.pending.lock() {
                    guard.remove(&id);
                }
                bail!("control request {id} timed out after {timeout:?}");
            }
        }
    }

    pub async fn interrupt(&self) -> Result<Value> {
        self.control(json!({"subtype": "interrupt"})).await
    }

    pub async fn stop_task(&self, task_id: &str) -> Result<Value> {
        self.control(json!({"subtype": "stop_task", "task_id": task_id})).await
    }

    pub async fn set_model(&self, model: &str) -> Result<Value> {
        self.control(json!({"subtype": "set_model", "model": model})).await
    }

    pub async fn set_permission_mode(&self, mode: &str) -> Result<Value> {
        self.control(json!({"subtype": "set_permission_mode", "mode": mode})).await
    }

    pub async fn get_context_usage(&self) -> Result<Value> {
        self.control(json!({"subtype": "get_context_usage"})).await
    }

    /// The running model's context window. Needs no prompt.
    pub async fn context_window(&self) -> Option<u32> {
        let usage = self.get_context_usage().await.ok()?;
        usage.get("rawMaxTokens").and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0)
    }
}

/// Owns a running Claude Code subprocess and its inbound event/request receiver.
pub struct Client {
    handle: ClientHandle,
    inbound: mpsc::Receiver<Inbound>,
    init_response: Value,
    models: Vec<ModelInfo>,
    stop: CancellationToken,
    child: Option<Child>,
}

impl Client {
    /// Spawn `claude` with the given options and complete the `initialize` handshake.
    pub async fn spawn(opts: SpawnOpts) -> Result<Self> {
        let epoch = NEXT_EPOCH.fetch_add(1, Ordering::Relaxed);
        let mut cmd = Command::new(&opts.command);
        cmd.current_dir(&opts.cwd)
            .args([
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--model",
                &opts.model,
                "--tools",
                &opts.builtin_tools,
                "--setting-sources=",
                "--strict-mcp-config",
                "--permission-prompt-tool",
                "stdio",
            ])
            .env("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")
            .env("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1")
            .env("ENABLE_TOOL_SEARCH", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        if let Some(prompt_file) = &opts.system_prompt_file {
            cmd.arg("--system-prompt-file").arg(prompt_file);
        }
        if let Some(config_dir) = &opts.config_dir {
            cmd.env("CLAUDE_CONFIG_DIR", config_dir);
        }
        if opts.enable_mu_mcp {
            cmd.args(["--mcp-config", r#"{"mcpServers":{"mu":{"type":"sdk","name":"mu"}}}"#]);
        }
        if !opts.allowed_tools.is_empty() {
            cmd.args(["--allowedTools", &opts.allowed_tools.join(",")]);
        }
        if let Some(resume_id) = &opts.resume_session_id {
            cmd.args(["--resume", resume_id]);
        }
        if opts.fork_session {
            cmd.arg("--fork-session");
        }
        if opts.replay_user_messages {
            cmd.arg("--replay-user-messages");
        }
        if opts.disable_auto_compact {
            cmd.env("DISABLE_AUTO_COMPACT", "1");
        }
        if opts.forward_subagent_text {
            cmd.arg("--forward-subagent-text");
        }
        if opts.disable_builtin_agents {
            cmd.env("CLAUDE_AGENT_SDK_DISABLE_BUILTIN_AGENTS", "1");
        }
        cmd.args(&opts.extra_args);
        for (k, v) in &opts.extra_env {
            cmd.env(k, v);
        }

        let mut child = {
            let mut spawned = None;
            for attempt in 0..5 {
                match cmd.spawn() {
                    Ok(c) => {
                        spawned = Some(c);
                        break;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 4 => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(e) => {
                        return Err(e)
                            .with_context(|| format!("failed to spawn Claude Code at {}", opts.command.display()));
                    }
                }
            }
            match spawned {
                Some(c) => c,
                None => {
                    cmd.spawn().with_context(|| format!("failed to spawn Claude Code at {}", opts.command.display()))?
                }
            }
        };
        let (stdin, stdout, stderr) = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(i), Some(o), Some(e)) => (i, o, e),
            _ => bail!("claude child stdio pipes missing"),
        };

        let (control_tx, mut control_rx) = mpsc::channel::<String>(CHANNEL_BOUND);
        let (data_tx, mut data_rx) = mpsc::channel::<String>(CHANNEL_BOUND);
        let (inbound_tx, inbound_rx) = mpsc::channel::<Inbound>(CHANNEL_BOUND);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let stderr_ring = Arc::new(Mutex::new(StderrRing::default()));
        let stop = CancellationToken::new();

        // Stdin writer: biased toward control lane so interrupts and replies never block behind data.
        let stop_writer = stop.clone();
        tokio::spawn(async move {
            let mut stdin = stdin;
            loop {
                let next_line = tokio::select! {
                    biased;
                    _ = stop_writer.cancelled() => break,
                    Some(line) = control_rx.recv() => Some(line),
                    Some(line) = data_rx.recv() => Some(line),
                    else => None,
                };
                let Some(line) = next_line else { break };
                let write_res = async {
                    stdin.write_all(line.as_bytes()).await?;
                    stdin.write_all(b"\n").await?;
                    stdin.flush().await
                }
                .await;
                if write_res.is_err() {
                    break;
                }
            }
        });

        // Stderr bounded ring-buffer drain.
        let stderr_sink = stderr_ring.clone();
        let stop_stderr = stop.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            loop {
                tokio::select! {
                    _ = stop_stderr.cancelled() => break,
                    res = lines.next_line() => match res {
                        Ok(Some(line)) => {
                            if let Ok(mut guard) = stderr_sink.lock() {
                                guard.push(line);
                            }
                        }
                        _ => break,
                    }
                }
            }
        });

        // Stdout bounded NDJSON reader.
        let pending_reader = pending.clone();
        let stderr_reader = stderr_ring.clone();
        let stop_reader = stop.clone();
        let max_line = opts.max_line_bytes;
        tokio::spawn(async move {
            read_stdout_loop(stdout, epoch, max_line, pending_reader, inbound_tx, stderr_reader, stop_reader).await;
        });

        let handle = ClientHandle {
            epoch,
            control_tx,
            data_tx,
            pending,
            next_req_id: Arc::new(AtomicU64::new(1)),
            stderr: stderr_ring,
            control_timeout: opts.control_timeout,
        };

        let mut init_req = json!({"subtype": "initialize"});
        if let Some(map) = init_req.as_object_mut() {
            if let Some(hooks) = opts.hooks {
                map.insert("hooks".to_string(), hooks);
            }
            if let Some(agents) = opts.agents {
                map.insert("agents".to_string(), agents);
            }
        }

        let init_response = match handle.control_with_timeout(init_req, opts.init_timeout).await {
            Ok(v) => v,
            Err(e) => {
                stop.cancel();
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Err(e).context("claude initialize handshake failed");
            }
        };
        let models = parse_init_models(&init_response);

        Ok(Self { handle, inbound: inbound_rx, init_response, models, stop, child: Some(child) })
    }

    pub fn handle(&self) -> ClientHandle {
        self.handle.clone()
    }

    pub fn epoch(&self) -> u64 {
        self.handle.epoch()
    }

    pub fn init_response(&self) -> &Value {
        &self.init_response
    }

    pub fn models(&self) -> &[ModelInfo] {
        &self.models
    }

    pub fn stderr_tail(&self) -> String {
        self.handle.stderr_tail()
    }

    pub async fn recv(&mut self) -> Option<Inbound> {
        self.inbound.recv().await
    }

    pub fn try_recv(&mut self) -> Result<Inbound, mpsc::error::TryRecvError> {
        self.inbound.try_recv()
    }

    /// Gracefully shut down the child (closing stdin, waiting briefly, then killing if needed).
    pub async fn close(mut self) -> Result<Option<i32>> {
        self.stop.cancel();
        if let Some(mut child) = self.child.take() {
            match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
                Ok(Ok(status)) => return Ok(status.code()),
                Ok(Err(e)) => return Err(e.into()),
                Err(_) => {
                    let _ = child.kill().await;
                    let status = child.wait().await.ok();
                    return Ok(status.and_then(|s| s.code()));
                }
            }
        }
        Ok(None)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop.cancel();
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

async fn read_stdout_loop(
    stdout: tokio::process::ChildStdout,
    epoch: u64,
    max_line_bytes: usize,
    pending: PendingMap,
    inbound: mpsc::Sender<Inbound>,
    stderr: Arc<Mutex<StderrRing>>,
    stop: CancellationToken,
) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::with_capacity(4096);
    loop {
        buf.clear();
        let read_res = tokio::select! {
            _ = stop.cancelled() => break,
            res = read_bounded_line(&mut reader, &mut buf, max_line_bytes) => res,
        };
        match read_res {
            Ok(LineRead::Eof) => break,
            Ok(LineRead::Oversize) => {
                // Skip oversized line rather than crashing or OOMing.
                continue;
            }
            Ok(LineRead::Line) => {
                let Ok(line) = std::str::from_utf8(&buf) else {
                    continue;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                match v.get("type").and_then(Value::as_str) {
                    Some("control_response") => {
                        let r = &v["response"];
                        let id = r.get("request_id").and_then(Value::as_str).unwrap_or("").to_string();
                        let res = if r.get("subtype").and_then(Value::as_str) == Some("error") {
                            Err(r.get("error").and_then(Value::as_str).unwrap_or("control error").to_string())
                        } else {
                            Ok(r.get("response").cloned().unwrap_or(Value::Null))
                        };
                        let waiter = pending.lock().ok().and_then(|mut m| m.remove(&id));
                        if let Some(tx) = waiter {
                            let _ = tx.send(res);
                        }
                    }
                    Some("control_request") => {
                        let req = parse_host_request(&v, epoch);
                        if inbound.send(Inbound::HostRequest(req)).await.is_err() {
                            break;
                        }
                    }
                    Some("control_cancel_request") => {
                        let request_id = v.get("request_id").and_then(Value::as_str).unwrap_or("").to_string();
                        if inbound.send(Inbound::HostCancel { request_id, epoch }).await.is_err() {
                            break;
                        }
                    }
                    _ => {
                        let frame = parse_stream_frame(v);
                        if inbound.send(Inbound::Event(frame)).await.is_err() {
                            break;
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }

    // Fail any in-flight control waiters on EOF.
    if let Ok(mut guard) = pending.lock() {
        guard.clear();
    }
    let stderr_tail = stderr.lock().map(|r| r.tail()).unwrap_or_default();
    let _ = inbound.send(Inbound::Exited { epoch, status: None, stderr_tail }).await;
}

enum LineRead {
    Line,
    Eof,
    Oversize,
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    out: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<LineRead> {
    let mut oversize = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if out.is_empty() && !oversize {
                LineRead::Eof
            } else if oversize {
                LineRead::Oversize
            } else {
                LineRead::Line
            });
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if !oversize && out.len() + pos <= max_bytes {
                out.extend_from_slice(&avail[..pos]);
            } else {
                oversize = true;
            }
            reader.consume(take);
            return Ok(if oversize { LineRead::Oversize } else { LineRead::Line });
        }
        let len = avail.len();
        if !oversize && out.len() + len <= max_bytes {
            out.extend_from_slice(avail);
        } else {
            oversize = true;
            out.clear();
        }
        reader.consume(len);
    }
}

/// Minimal tool-free one-shot completion through Claude Code (for titles, compaction summaries, etc.).
pub async fn complete_once(
    command: &Path,
    cwd: &Path,
    config_dir: Option<&Path>,
    model: &str,
    system_prompt: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let mut temp_prompt: Option<PathBuf> = None;
    let mut opts = SpawnOpts::new(command.to_path_buf(), cwd.to_path_buf(), model);
    opts.enable_mu_mcp = false;
    opts.replay_user_messages = false;
    opts.config_dir = config_dir.map(Path::to_path_buf);
    if let Some(sys) = system_prompt {
        let p = std::env::temp_dir().join(format!("mu-claude-sys-{}.txt", uuid::Uuid::new_v4()));
        std::fs::write(&p, sys)?;
        opts.system_prompt_file = Some(p.clone());
        temp_prompt = Some(p);
    }

    let result = tokio::time::timeout(timeout, async {
        let mut client = Client::spawn(opts).await?;
        let handle = client.handle();
        handle.send_user(&UserMessage::text(prompt)).await?;
        let mut collected = String::new();
        while let Some(item) = client.recv().await {
            match item {
                Inbound::Event(StreamFrame::StreamEvent { event, parent_tool_use_id: None }) => {
                    if event.get("type").and_then(Value::as_str) == Some("content_block_delta")
                        && event["delta"].get("type").and_then(Value::as_str) == Some("text_delta")
                        && let Some(t) = event["delta"].get("text").and_then(Value::as_str)
                    {
                        collected.push_str(t);
                    }
                }
                Inbound::Event(StreamFrame::Result(res)) => {
                    let text = res.result_text.unwrap_or(collected);
                    if res.is_error || classify_auth_error(&text) {
                        bail!("claude one-shot completion failed: {text}");
                    }
                    let _ = client.close().await;
                    return Ok(text);
                }
                Inbound::HostRequest(req) => {
                    // Tool-free one-shot: decline any unexpected host request.
                    let _ = handle.reply(&req.request_id, HostReply::Error("not supported in one-shot".into())).await;
                }
                Inbound::Exited { stderr_tail, .. } => {
                    bail!("claude exited before completing one-shot request: {stderr_tail}");
                }
                _ => {}
            }
        }
        bail!("claude stream ended without result")
    })
    .await;

    if let Some(p) = temp_prompt {
        let _ = std::fs::remove_file(p);
    }
    match result {
        Ok(inner) => inner,
        Err(_) => bail!("claude one-shot completion timed out after {timeout:?}"),
    }
}
