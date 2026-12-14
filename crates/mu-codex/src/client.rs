//! Subprocess supervisor and bidirectional JSON-RPC 2.0 client for `codex app-server --listen stdio://`.

use crate::protocol::{
    AccountReadResult, ApprovalDecision, ApprovalRequest, Inbound, InitializeResult, JsonRpcError, ModelInfo,
    Notification, ThreadResumeParams, ThreadStartParams, TurnStartParams, UserInput, parse_inbound, parse_model_list,
    parse_notification, parse_server_request, parse_thread_id, parse_turn_id, user_input_response,
};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::PathBuf;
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
const CHANNEL_BOUND: usize = 512;

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

/// Options for spawning one `codex app-server` subprocess.
#[derive(Debug, Clone)]
pub struct SpawnOpts {
    pub command: PathBuf,
    pub cwd: PathBuf,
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
            extra_args: Vec::new(),
            extra_env: Vec::new(),
            init_timeout: Duration::from_secs(20),
            request_timeout: Duration::from_secs(60),
            max_line_bytes: DEFAULT_MAX_LINE_BYTES,
        }
    }
}

/// Events emitted by the background reader task.
#[derive(Debug, Clone)]
pub enum Event {
    Notification(Notification),
    Approval(ApprovalRequest),
    Closed(Option<String>),
}

/// Error returned by a JSON-RPC request call.
#[derive(Debug)]
pub enum RpcCallError {
    Rpc(JsonRpcError),
    Timeout(String),
    Transport(String),
}

impl std::fmt::Display for RpcCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rpc(e) => write!(f, "{e}"),
            Self::Timeout(m) | Self::Transport(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for RpcCallError {}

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

/// Cloneable handle for sending JSON-RPC requests/notifications/replies to a running `codex app-server`.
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

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, RpcCallError> {
        self.request_with_timeout(method, params, self.request_timeout).await
    }

    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, RpcCallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending.lock().map_err(|_| RpcCallError::Transport("pending lock poisoned".into()))?;
            map.insert(id, tx);
        }
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let line = serde_json::to_string(&msg).map_err(|e| RpcCallError::Transport(e.to_string()))?;
        if self.stdin_tx.send(line).await.is_err() {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&id);
            }
            let tail = self.stderr_tail();
            let extra = if tail.is_empty() { String::new() } else { format!("; stderr: {tail}") };
            return Err(RpcCallError::Transport(format!(
                "codex app-server stdin closed while sending {method}{extra}"
            )));
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err))) => Err(RpcCallError::Rpc(err)),
            Ok(Err(_)) => {
                let tail = self.stderr_tail();
                let extra = if tail.is_empty() { String::new() } else { format!("; stderr: {tail}") };
                Err(RpcCallError::Transport(format!("codex app-server closed before replying to {method}{extra}")))
            }
            Err(_) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&id);
                }
                Err(RpcCallError::Timeout(format!(
                    "codex app-server request `{method}` timed out after {}s",
                    timeout.as_secs()
                )))
            }
        }
    }

    pub async fn notify(&self, method: &str, params: Option<Value>) -> Result<()> {
        let msg = match params {
            Some(p) => json!({ "jsonrpc": "2.0", "method": method, "params": p }),
            None => json!({ "jsonrpc": "2.0", "method": method }),
        };
        let line = serde_json::to_string(&msg)?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("codex app-server stdin closed"))
    }

    pub async fn reply_result(&self, id: Value, result: Value) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        let line = serde_json::to_string(&msg)?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("codex app-server stdin closed"))
    }

    pub async fn reply_error(&self, id: Value, code: i64, message: &str) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } });
        let line = serde_json::to_string(&msg)?;
        self.stdin_tx.send(line).await.map_err(|_| anyhow!("codex app-server stdin closed"))
    }

    pub async fn reply_approval(&self, id: Value, decision: ApprovalDecision) -> Result<()> {
        self.reply_result(id, json!({ "decision": decision.as_str() })).await
    }

    pub async fn reply_permissions(&self, id: Value, permissions: Value, scope: Option<&str>) -> Result<()> {
        let mut res = json!({ "permissions": permissions });
        if let Some(s) = scope {
            res["scope"] = json!(s);
        }
        self.reply_result(id, res).await
    }

    pub async fn reply_user_input(&self, id: Value, answers: BTreeMap<String, Vec<String>>) -> Result<()> {
        self.reply_result(id, user_input_response(answers)).await
    }

    pub async fn account_read(&self) -> Result<AccountReadResult, RpcCallError> {
        let v = self.request("account/read", json!({})).await?;
        serde_json::from_value(v).map_err(|e| RpcCallError::Transport(format!("parse account/read: {e}")))
    }

    pub async fn account_rate_limits_read(&self) -> Result<Value, RpcCallError> {
        self.request("account/rateLimits/read", json!({})).await
    }

    pub async fn model_list(&self, include_hidden: bool) -> Result<Vec<ModelInfo>, RpcCallError> {
        let v = self.request("model/list", json!({ "includeHidden": include_hidden })).await?;
        Ok(parse_model_list(&v))
    }

    pub async fn thread_start(&self, params: &ThreadStartParams) -> Result<String, RpcCallError> {
        let v = self.request("thread/start", params.to_wire()).await?;
        parse_thread_id(&v).ok_or_else(|| RpcCallError::Transport(format!("thread/start missing thread.id: {v}")))
    }

    pub async fn thread_resume(&self, params: &ThreadResumeParams) -> Result<String, RpcCallError> {
        let v = self.request("thread/resume", params.to_wire()).await?;
        parse_thread_id(&v).ok_or_else(|| RpcCallError::Transport(format!("thread/resume missing thread.id: {v}")))
    }

    pub async fn thread_fork(&self, thread_id: &str, last_turn_id: Option<&str>) -> Result<String, RpcCallError> {
        let mut params = json!({ "threadId": thread_id });
        if let Some(tid) = last_turn_id {
            params["lastTurnId"] = json!(tid);
        }
        let v = self.request("thread/fork", params).await?;
        parse_thread_id(&v).ok_or_else(|| RpcCallError::Transport(format!("thread/fork missing thread.id: {v}")))
    }

    pub async fn thread_compact_start(&self, thread_id: &str) -> Result<(), RpcCallError> {
        let _ = self.request("thread/compact/start", json!({ "threadId": thread_id })).await?;
        Ok(())
    }

    pub async fn turn_start(&self, params: &TurnStartParams) -> Result<String, RpcCallError> {
        let v = self.request("turn/start", params.to_wire()).await?;
        parse_turn_id(&v).ok_or_else(|| RpcCallError::Transport(format!("turn/start missing turn.id: {v}")))
    }

    pub async fn turn_steer(
        &self,
        thread_id: &str,
        expected_turn_id: &str,
        input: &[UserInput],
    ) -> Result<String, RpcCallError> {
        let params = json!({
            "threadId": thread_id,
            "expectedTurnId": expected_turn_id,
            "input": input.iter().map(UserInput::to_wire).collect::<Vec<_>>(),
        });
        let v = self.request("turn/steer", params).await?;
        parse_turn_id(&v).ok_or_else(|| RpcCallError::Transport(format!("turn/steer missing turnId: {v}")))
    }

    pub async fn turn_interrupt(&self, thread_id: &str, turn_id: &str) -> Result<(), RpcCallError> {
        let _ = self.request("turn/interrupt", json!({ "threadId": thread_id, "turnId": turn_id })).await?;
        Ok(())
    }
}

/// Owned `codex app-server` subprocess + event receiver.
pub struct Client {
    handle: ClientHandle,
    init: InitializeResult,
    events: Option<mpsc::Receiver<Event>>,
    cancel: CancellationToken,
    child: Child,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Client {
    pub async fn spawn(opts: SpawnOpts) -> Result<Self> {
        let mut cmd = Command::new(&opts.command);
        cmd.args(["app-server", "--listen", "stdio://"])
            .args(&opts.extra_args)
            .current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for (k, v) in &opts.extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().with_context(|| format!("failed to spawn {}", opts.command.display()))?;
        let mut stdin = child.stdin.take().context("codex app-server stdin unavailable")?;
        let stdout = child.stdout.take().context("codex app-server stdout unavailable")?;
        let stderr = child.stderr.take().context("codex app-server stderr unavailable")?;

        let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(CHANNEL_BOUND);
        let (events_tx, events_rx) = mpsc::channel::<Event>(CHANNEL_BOUND);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let stderr_ring = Arc::new(Mutex::new(StderrRing::default()));
        let cancel = CancellationToken::new();

        // Writer task
        let writer_cancel = cancel.clone();
        let writer = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = writer_cancel.cancelled() => break,
                    msg = stdin_rx.recv() => {
                        let Some(mut line) = msg else { break };
                        line.push('\n');
                        if stdin.write_all(line.as_bytes()).await.is_err() {
                            break;
                        }
                        if stdin.flush().await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        // Stderr collector task
        let err_ring = stderr_ring.clone();
        let err_cancel = cancel.clone();
        let err_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = String::new();
            loop {
                line.clear();
                tokio::select! {
                    _ = err_cancel.cancelled() => break,
                    r = reader.read_line(&mut line) => match r {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                            if !trimmed.is_empty() && let Ok(mut g) = err_ring.lock() {
                                g.push(trimmed);
                            }
                        }
                    }
                }
            }
        });

        // Stdout reader task
        let rd_pending = pending.clone();
        let rd_events = events_tx.clone();
        let rd_stderr = stderr_ring.clone();
        let rd_cancel = cancel.clone();
        let max_line = opts.max_line_bytes;
        let reader_task = tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let read = tokio::select! {
                    _ = rd_cancel.cancelled() => break,
                    r = reader.read_until(b'\n', &mut buf) => r,
                };
                match read {
                    Ok(0) => break,
                    Ok(_) => {
                        if buf.len() > max_line {
                            continue;
                        }
                        let Ok(text) = std::str::from_utf8(&buf) else { continue };
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(inbound) = parse_inbound(trimmed) else { continue };
                        match inbound {
                            Inbound::Response { id, result } => {
                                let tx = rd_pending.lock().ok().and_then(|mut m| m.remove(&id));
                                if let Some(tx) = tx {
                                    let _ = tx.send(result);
                                }
                            }
                            Inbound::ServerRequest { id, method, params } => {
                                let req = parse_server_request(id, &method, params);
                                if rd_events.send(Event::Approval(req)).await.is_err() {
                                    break;
                                }
                            }
                            Inbound::Notification { method, params } => {
                                let notif = parse_notification(&method, params);
                                if rd_events.send(Event::Notification(notif)).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
            if let Ok(mut m) = rd_pending.lock() {
                m.clear();
            }
            let tail = rd_stderr.lock().map(|r| r.tail()).unwrap_or_default();
            let _ = rd_events.send(Event::Closed((!tail.is_empty()).then_some(tail))).await;
        });

        let handle = ClientHandle {
            epoch: NEXT_EPOCH.fetch_add(1, Ordering::Relaxed),
            stdin_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(1)),
            stderr: stderr_ring,
            request_timeout: opts.request_timeout,
        };

        let init_val = handle
            .request_with_timeout(
                "initialize",
                json!({
                    "clientInfo": {
                        "name": "mu",
                        "title": "mu",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "capabilities": {
                        "experimentalApi": true
                    }
                }),
                opts.init_timeout,
            )
            .await
            .map_err(|e| anyhow!("codex initialize failed: {e}"))?;
        let init: InitializeResult = serde_json::from_value(init_val).unwrap_or_default();
        if let Err(e) = handle.notify("initialized", None).await {
            cancel.cancel();
            let _ = child.kill().await;
            bail!("codex initialized notification failed: {e}");
        }

        Ok(Self { handle, init, events: Some(events_rx), cancel, child, tasks: vec![writer, err_task, reader_task] })
    }

    pub fn handle(&self) -> ClientHandle {
        self.handle.clone()
    }

    pub fn init(&self) -> &InitializeResult {
        &self.init
    }

    pub fn take_events(&mut self) -> Option<mpsc::Receiver<Event>> {
        self.events.take()
    }

    pub async fn close(mut self) -> Result<()> {
        self.cancel.cancel();
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        for t in self.tasks.drain(..) {
            t.abort();
        }
        Ok(())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.cancel.cancel();
        for t in self.tasks.drain(..) {
            t.abort();
        }
    }
}
