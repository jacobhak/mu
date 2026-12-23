//! Subprocess supervisor and bidirectional JSON-RPC 2.0 ACP client for `antigravity acp`.

use crate::protocol::{
    ConfigOption, ContentBlock, Inbound, InitializeResult, JsonRpcError, McpServerConfig, PermissionDecision,
    PromptResult, SessionNewResult, SessionUpdate, parse_config_options, parse_initialize_result,
    parse_permission_request, parse_prompt_result, parse_session_new_result, parse_session_update,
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

/// Options for spawning one `antigravity acp` subprocess.
#[derive(Debug, Clone)]
pub struct SpawnOpts {
    pub command: PathBuf,
    pub cwd: PathBuf,
    /// Optional `--gemini-dir` value (defaults to Antigravity's `.gemini` under `$HOME`).
    pub gemini_dir: Option<PathBuf>,
    /// Optional `--app-data-dir` value (must be a relative directory name, e.g. `"antigravity-acp"`).
    pub app_data_dir: Option<String>,
    /// Whether to pass `--include-default-customizations=false` (default `false` -> disables default customizations).
    pub include_default_customizations: bool,
    /// Pass `--disable-telemetry` (default `true`).
    pub disable_telemetry: bool,
    pub extra_args: Vec<String>,
    pub extra_env: Vec<(String, String)>,
    pub init_timeout: Duration,
    pub request_timeout: Duration,
    pub max_line_bytes: usize,
}

impl SpawnOpts {
    pub fn new(command: PathBuf, cwd: PathBuf) -> Self {
        Self {
            command,
            cwd,
            gemini_dir: None,
            app_data_dir: None,
            include_default_customizations: false,
            disable_telemetry: true,
            extra_args: Vec::new(),
            extra_env: Vec::new(),
            init_timeout: Duration::from_secs(30),
            request_timeout: Duration::from_secs(60),
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, JsonRpcError>>>>>;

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

/// Cloneable handle for sending JSON-RPC requests/notifications/replies to a running ACP child.
#[derive(Clone)]
pub struct ClientHandle {
    epoch: u64,
    stdin_tx: mpsc::Sender<String>,
    pending: PendingMap,
    next_id: Arc<AtomicU64>,
    stderr: Arc<Mutex<StderrRing>>,
    request_timeout: Duration,
}

impl ClientHandle {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn stderr_tail(&self) -> String {
        self.stderr.lock().map(|r| r.tail()).unwrap_or_default()
    }

    /// Start an arbitrary JSON-RPC request and return a receiver for its response.
    pub async fn start_request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<oneshot::Receiver<Result<Value, JsonRpcError>>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().map_err(|_| anyhow!("pending RPC map poisoned"))?;
            map.insert(id, tx);
        }
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        if self.stdin_tx.send(line).await.is_err() {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            bail!("antigravity acp stdin closed");
        }
        Ok(rx)
    }

    /// Send a JSON-RPC request and await its response up to `timeout`.
    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> std::result::Result<Value, RpcCallError> {
        let rx = self.start_request(method, params).await.map_err(RpcCallError::Transport)?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(rpc_err))) => Err(RpcCallError::Rpc(rpc_err)),
            Ok(Err(_)) => Err(RpcCallError::Transport(anyhow!(
                "antigravity acp exited while awaiting `{method}`; stderr:\n{}",
                self.stderr_tail()
            ))),
            Err(_) => Err(RpcCallError::Transport(anyhow!("timed out waiting for ACP `{method}` after {timeout:?}"))),
        }
    }

    /// Send a JSON-RPC request with the configured `request_timeout`.
    pub async fn request(&self, method: &str, params: Value) -> std::result::Result<Value, RpcCallError> {
        self.request_with_timeout(method, params, self.request_timeout).await
    }

    /// Send a JSON-RPC notification (no `id`, no response expected).
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("antigravity acp stdin closed"))
    }

    /// Reply to a server-initiated JSON-RPC request with a `result` object.
    pub async fn reply_result(&self, rpc_id: Value, result: Value) -> Result<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": result,
        }))?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("antigravity acp stdin closed"))
    }

    /// Reply to a server-initiated JSON-RPC request with an `error` object.
    pub async fn reply_error(&self, rpc_id: Value, code: i64, message: &str) -> Result<()> {
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": { "code": code, "message": message },
        }))?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("antigravity acp stdin closed"))
    }

    /// Reply to a `session/request_permission` request.
    pub async fn reply_permission(&self, rpc_id: Value, decision: PermissionDecision) -> Result<()> {
        self.reply_result(rpc_id, decision.to_wire()).await
    }

    /// Create a new ACP session. Uses `_meta.antigravity.systemPrompt.append` (1.0x quota).
    /// `mcp_servers` are eager: `agy` 1.5.26+ otherwise shows the model only their tool names.
    pub async fn session_new(
        &self,
        cwd: &Path,
        mcp_servers: &[McpServerConfig],
        system_prompt_append: Option<&str>,
    ) -> std::result::Result<SessionNewResult, RpcCallError> {
        let mut params = session_params(cwd, mcp_servers);
        if let Some(append) = system_prompt_append.map(str::trim).filter(|s| !s.is_empty()) {
            params["_meta"]["antigravity"]["systemPrompt"] = json!({ "append": append });
        }
        let v = self.request("session/new", params).await?;
        Ok(parse_session_new_result(&v))
    }

    /// Resume an existing ACP session by ID. `mcp_servers` are eager, as in [`Self::session_new`].
    pub async fn session_resume(
        &self,
        session_id: &str,
        cwd: &Path,
        mcp_servers: &[McpServerConfig],
    ) -> std::result::Result<SessionNewResult, RpcCallError> {
        let mut params = session_params(cwd, mcp_servers);
        params["sessionId"] = json!(session_id);
        let v = self.request("session/resume", params).await?;
        Ok(parse_session_new_result(&v))
    }

    /// Close an ACP session cleanly.
    pub async fn session_close(&self, session_id: &str) -> Result<()> {
        let _ = self.request("session/close", json!({ "sessionId": session_id })).await?;
        Ok(())
    }

    /// Update a session config option (`model`, `thought_level`, `mode`).
    pub async fn session_set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &str,
    ) -> Result<Vec<ConfigOption>> {
        let v = self
            .request(
                "session/set_config_option",
                json!({
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": value,
                }),
            )
            .await?;
        Ok(v.get("configOptions").map(parse_config_options).unwrap_or_default())
    }

    /// Switch the session's active model via `session/set_model`.
    pub async fn session_set_model(&self, session_id: &str, model_id: &str) -> Result<()> {
        let _ = self
            .request(
                "session/set_model",
                json!({
                    "sessionId": session_id,
                    "modelId": model_id,
                }),
            )
            .await?;
        Ok(())
    }

    /// Start a `session/prompt` turn without blocking the inbound event loop.
    pub async fn session_prompt_start(
        &self,
        session_id: &str,
        prompt: &[ContentBlock],
    ) -> Result<oneshot::Receiver<Result<Value, JsonRpcError>>> {
        let blocks: Vec<Value> = prompt.iter().map(ContentBlock::to_wire).collect();
        self.start_request(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "prompt": blocks,
            }),
        )
        .await
    }

    /// Cancel an in-flight `session/prompt` turn.
    pub async fn session_cancel(&self, session_id: &str) -> Result<()> {
        self.notify("session/cancel", json!({ "sessionId": session_id })).await
    }
}

/// Distinguishes JSON-RPC errors returned by the ACP server from transport/timeout failures.
#[derive(Debug)]
pub enum RpcCallError {
    Rpc(JsonRpcError),
    Transport(anyhow::Error),
}

impl std::fmt::Display for RpcCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rpc(e) => write!(f, "{e}"),
            Self::Transport(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RpcCallError {}

/// Live supervised `antigravity acp` child process.
pub struct Client {
    handle: ClientHandle,
    inbound_rx: mpsc::Receiver<Inbound>,
    init: InitializeResult,
    child: Option<Child>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Client {
    /// Spawn `antigravity acp` and perform the `initialize` handshake.
    pub async fn spawn(opts: SpawnOpts) -> Result<Self> {
        if let Some(ref app_dir) = opts.app_data_dir
            && Path::new(app_dir).is_absolute()
        {
            bail!("antigravity app_data_dir must be a relative directory name, got `{app_dir}`");
        }

        let mut cmd = Command::new(&opts.command);
        cmd.arg("acp");
        if let Some(ref gemini_dir) = opts.gemini_dir {
            cmd.arg("--gemini-dir").arg(gemini_dir);
        }
        if let Some(ref app_data_dir) = opts.app_data_dir {
            cmd.arg("--app-data-dir").arg(app_data_dir);
        }
        if !opts.include_default_customizations {
            cmd.arg("--include-default-customizations=false");
        }
        if opts.disable_telemetry {
            cmd.arg("--disable-telemetry");
        }
        for arg in &opts.extra_args {
            cmd.arg(arg);
        }
        for (k, v) in &opts.extra_env {
            cmd.env(k, v);
        }
        cmd.current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = spawn_retry_etxtbsy(&mut cmd)
            .await
            .with_context(|| format!("failed to spawn antigravity acp at {}", opts.command.display()))?;

        let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("missing child stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("missing child stdout"))?;
        let stderr = child.stderr.take().ok_or_else(|| anyhow!("missing child stderr"))?;

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(CHANNEL_BOUND);
        let (inbound_tx, inbound_rx) = mpsc::channel::<Inbound>(CHANNEL_BOUND);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let stderr_ring = Arc::new(Mutex::new(StderrRing::default()));

        let writer_task = tokio::spawn(async move {
            while let Some(mut line) = stdin_rx.recv().await {
                line.push('\n');
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        let stderr_ring_clone = Arc::clone(&stderr_ring);
        let stderr_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut buf = String::new();
            loop {
                buf.clear();
                match reader.read_line(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = buf.trim_end_matches(['\r', '\n']).to_string();
                        if let Ok(mut ring) = stderr_ring_clone.lock() {
                            ring.push(line);
                        }
                    }
                }
            }
        });

        let pending_clone = Arc::clone(&pending);
        let stderr_for_reader = Arc::clone(&stderr_ring);
        let max_line_bytes = opts.max_line_bytes;
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match read_bounded_line(&mut reader, &mut buf, max_line_bytes).await {
                    Ok(0) => break,
                    Ok(_) => {
                        let trimmed = std::str::from_utf8(&buf).unwrap_or_default().trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                            continue;
                        };
                        dispatch_stdout_frame(val, &pending_clone, &inbound_tx).await;
                    }
                    Err(_) => break,
                }
            }
            // Fail all pending client->server RPCs on EOF.
            if let Ok(mut map) = pending_clone.lock() {
                map.clear();
            }
            let stderr_tail = stderr_for_reader.lock().map(|r| r.tail()).unwrap_or_default();
            let _ = inbound_tx.send(Inbound::Eof { exit_code: None, stderr_tail }).await;
        });

        let handle = ClientHandle {
            epoch: NEXT_EPOCH.fetch_add(1, Ordering::Relaxed),
            stdin_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            stderr: stderr_ring,
            request_timeout: opts.request_timeout,
        };

        let init_params = json!({
            "protocolVersion": 1,
            "clientInfo": {
                "name": "mu",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "clientCapabilities": {},
        });
        let init_val = handle
            .request_with_timeout("initialize", init_params, opts.init_timeout)
            .await
            .map_err(|e| anyhow!("antigravity acp initialize failed: {e}"))?;
        let init = parse_initialize_result(&init_val);

        Ok(Self { handle, inbound_rx, init, child: Some(child), tasks: vec![writer_task, stderr_task, reader_task] })
    }

    pub fn handle(&self) -> ClientHandle {
        self.handle.clone()
    }

    pub fn init(&self) -> &InitializeResult {
        &self.init
    }

    pub async fn recv(&mut self) -> Option<Inbound> {
        self.inbound_rx.recv().await
    }

    pub fn try_recv(&mut self) -> Option<Inbound> {
        self.inbound_rx.try_recv().ok()
    }

    /// Gracefully shut down the ACP child process.
    pub async fn close(mut self) -> Result<()> {
        self.shutdown_inner().await;
        Ok(())
    }

    async fn shutdown_inner(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
        }
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}

fn session_params(cwd: &Path, servers: &[McpServerConfig]) -> Value {
    let servers: Vec<_> = servers.iter().map(McpServerConfig::to_wire).collect();
    let mut params = json!({ "cwd": cwd.display().to_string(), "mcpServers": servers });
    if !servers.is_empty() {
        let names: Vec<_> = servers.iter().map(|s| &s["name"]).collect();
        params["_meta"]["antigravity"]["eagerMcpServers"] = json!(names);
    }
    params
}

async fn spawn_retry_etxtbsy(cmd: &mut Command) -> std::io::Result<Child> {
    for attempt in 0..5 {
        match cmd.spawn() {
            Ok(child) => return Ok(child),
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 4 => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(e) => return Err(e),
        }
    }
    cmd.spawn()
}

async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<usize> {
    let mut total = 0usize;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total + take <= max_bytes {
                buf.extend_from_slice(&avail[..take]);
            }
            reader.consume(take);
            return Ok(total + take);
        }
        let len = avail.len();
        if total + len <= max_bytes {
            buf.extend_from_slice(avail);
        }
        total += len;
        reader.consume(len);
    }
}

async fn dispatch_stdout_frame(val: Value, pending: &PendingMap, inbound_tx: &mpsc::Sender<Inbound>) {
    let method = val.get("method").and_then(Value::as_str);
    let has_id = val.get("id").is_some() && !val.get("id").is_some_and(Value::is_null);

    match (method, has_id) {
        // Response to a client->server RPC.
        (None, true) => {
            if let Some(id) = val.get("id").and_then(Value::as_u64) {
                let tx = pending.lock().ok().and_then(|mut m| m.remove(&id));
                if let Some(tx) = tx {
                    if let Some(err) = val.get("error") {
                        let rpc_err = JsonRpcError {
                            code: err.get("code").and_then(Value::as_i64).unwrap_or(-32603),
                            message: err.get("message").and_then(Value::as_str).unwrap_or("ACP error").to_string(),
                            data: err.get("data").cloned(),
                        };
                        let _ = tx.send(Err(rpc_err));
                    } else {
                        let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
            }
        }
        // Server->client notification.
        (Some("session/update"), false) => {
            if let Some(params) = val.get("params") {
                let session_id = params.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_string();
                let update = params
                    .get("update")
                    .map(parse_session_update)
                    .unwrap_or(SessionUpdate::Other { kind: String::new(), raw: Value::Null });
                let _ = inbound_tx.send(Inbound::Update { session_id, update }).await;
            }
        }
        // Server->client request: permission prompt.
        (Some("session/request_permission"), true) => {
            let rpc_id = val.get("id").cloned().unwrap_or(Value::Null);
            let params = val.get("params").unwrap_or(&Value::Null);
            let req = parse_permission_request(rpc_id, params);
            let _ = inbound_tx.send(Inbound::PermissionRequest(req)).await;
        }
        // Unknown server->client request: forward so caller can reply with Method Not Found.
        (Some(other_method), true) => {
            let rpc_id = val.get("id").cloned().unwrap_or(Value::Null);
            let params = val.get("params").cloned().unwrap_or(Value::Null);
            let _ = inbound_tx.send(Inbound::ServerRequest { rpc_id, method: other_method.to_string(), params }).await;
        }
        // Other notifications are ignored.
        _ => {}
    }
}

/// Run a single tool-free one-shot completion through a fresh `antigravity acp` subprocess.
///
/// Used by `mu-agent` for compaction summaries and thread title generation when running on
/// `antigravity/<model>`.
pub async fn complete_once(
    opts: SpawnOpts,
    model: Option<&str>,
    system_prompt_append: Option<&str>,
    prompt_text: &str,
    cancel: CancellationToken,
) -> Result<(String, PromptResult)> {
    let cwd = opts.cwd.clone();
    let mut client = Client::spawn(opts).await?;
    let handle = client.handle();

    let sess = handle
        .session_new(&cwd, &[], system_prompt_append)
        .await
        .map_err(|e| anyhow!("antigravity session/new failed: {e}"))?;
    let session_id = sess.session_id.clone();

    if let Some(model_id) = model.filter(|m| !m.is_empty())
        && sess.current_model_id.as_deref() != Some(model_id)
        && handle.session_set_config_option(&session_id, "model", model_id).await.is_err()
    {
        let _ = handle.session_set_model(&session_id, model_id).await;
    }

    let mut prompt_rx = handle.session_prompt_start(&session_id, &[ContentBlock::text(prompt_text)]).await?;
    let mut text = String::new();
    let mut cancel_sent = false;

    let prompt_result = loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled(), if !cancel_sent => {
                cancel_sent = true;
                let _ = handle.session_cancel(&session_id).await;
            }
            inbound = client.recv() => {
                match inbound {
                    Some(Inbound::Update { update: SessionUpdate::AgentMessageChunk { text: chunk }, .. }) => {
                        text.push_str(&chunk);
                    }
                    Some(Inbound::PermissionRequest(req)) => {
                        let decision = req
                            .find_option(&["reject_once", "reject_always"])
                            .map(|id| PermissionDecision::Selected(id.to_string()))
                            .unwrap_or(PermissionDecision::Cancelled);
                        let _ = handle.reply_permission(req.rpc_id, decision).await;
                    }
                    Some(Inbound::ServerRequest { rpc_id, method, .. }) => {
                        let _ = handle.reply_error(rpc_id, -32601, &format!("unsupported method: {method}")).await;
                    }
                    Some(Inbound::Eof { stderr_tail, .. }) => {
                        let _ = client.close().await;
                        bail!("antigravity acp closed unexpectedly; stderr:\n{stderr_tail}");
                    }
                    None => {
                        let stderr_tail = handle.stderr_tail();
                        let _ = client.close().await;
                        bail!("antigravity acp closed unexpectedly; stderr:\n{stderr_tail}");
                    }
                    Some(Inbound::Update { .. }) => {}
                }
            }
            res = &mut prompt_rx => {
                // Drain any session/update notifications queued before the prompt response.
                while let Some(ev) = client.try_recv() {
                    if let Inbound::Update { update: SessionUpdate::AgentMessageChunk { text: chunk }, .. } = ev {
                        text.push_str(&chunk);
                    }
                }
                match res {
                    Ok(Ok(v)) => break parse_prompt_result(&v),
                    Ok(Err(rpc_err)) => {
                        let _ = handle.session_close(&session_id).await;
                        let _ = client.close().await;
                        bail!("antigravity session/prompt failed: {rpc_err}");
                    }
                    Err(_) => {
                        let stderr = handle.stderr_tail();
                        let _ = client.close().await;
                        bail!("antigravity acp exited during prompt; stderr:\n{stderr}");
                    }
                }
            }
        }
    };

    let _ = handle.session_close(&session_id).await;
    let _ = client.close().await;
    Ok((text, prompt_result))
}
