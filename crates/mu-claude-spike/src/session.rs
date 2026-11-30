//! One `claude -p` process and its SDK control protocol (NDJSON on stdin/stdout).
use crate::report::Log;
use crate::server::MuServer;
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub const DEFAULT_ALLOWED: [&str; 4] = ["mcp__mu__read", "mcp__mu__grep", "mcp__mu__glob", "mcp__mu__bash"];

pub struct SessionOpts {
    pub label: String,
    pub model: String,
    pub claude: PathBuf,
    pub cwd: PathBuf,
    pub prompt_file: PathBuf,
    /// The value of `--tools`: `""` for none, `"Agent"` for E5.
    pub builtin_tools: &'static str,
    pub allowed: Vec<String>,
    pub agents: Option<Value>,
    /// Sets `CLAUDE_CODE_DISABLE_ATTACHMENTS=1`.
    pub disable_attachments: bool,
    pub extra_env: Vec<(String, String)>,
    pub extra_args: Vec<String>,
}

impl SessionOpts {
    pub fn new(label: &str, model: &str, claude: &Path, cwd: &Path, prompt_file: PathBuf) -> Self {
        Self {
            label: label.to_string(),
            model: model.to_string(),
            claude: claude.to_path_buf(),
            cwd: cwd.to_path_buf(),
            prompt_file,
            builtin_tools: "",
            allowed: DEFAULT_ALLOWED.iter().map(|s| s.to_string()).collect(),
            agents: None,
            disable_attachments: true,
            extra_env: Vec::new(),
            extra_args: Vec::new(),
        }
    }
}

type Pending = Rc<RefCell<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;

/// Everything written to claude's stdin goes through here so it is logged once.
#[derive(Clone)]
struct Out {
    tx: mpsc::UnboundedSender<String>,
    log: Rc<Log>,
}

impl Out {
    fn send(&self, v: &Value) {
        self.log.write("in", v);
        let _ = self.tx.send(v.to_string());
    }
}

/// Answers the requests claude sends to the host.
struct Handler {
    out: Out,
    server: Rc<MuServer>,
    asks: Rc<RefCell<Vec<Value>>>,
    hooks: Rc<RefCell<Vec<Value>>>,
    post_context: Rc<RefCell<Option<String>>>,
    cancelled: RefCell<HashSet<String>>,
    start: Instant,
}

impl Handler {
    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    async fn control_request(self: Rc<Self>, req: Value) {
        let id = req["request_id"].as_str().unwrap_or("").to_string();
        let body = req["request"].clone();
        let result: Result<Value, String> = match body["subtype"].as_str().unwrap_or("") {
            "mcp_message" if body["server_name"].as_str() == Some("mu") => {
                let resp = self.server.handle(body["message"].clone(), &id).await;
                Ok(json!({"mcp_response": resp.unwrap_or_else(|| json!({"jsonrpc": "2.0", "result": {}}))}))
            }
            "mcp_message" => Err(format!("unknown mcp server {}", body["server_name"])),
            "can_use_tool" => {
                self.asks.borrow_mut().push(json!({
                    "t_ms": self.ms(),
                    "tool_name": body["tool_name"],
                    "agent_id": body["agent_id"],
                    "tool_use_id": body["tool_use_id"],
                }));
                Ok(json!({"behavior": "allow", "updatedInput": body["input"]}))
            }
            "hook_callback" => {
                let callback = body["callback_id"].as_str().unwrap_or("").to_string();
                self.hooks.borrow_mut().push(json!({
                    "t_ms": self.ms(),
                    "callback_id": callback,
                    "tool_use_id": body["tool_use_id"],
                    "input": body["input"],
                }));
                let extra = if callback == "post" && body["input"]["tool_name"].as_str() == Some("mcp__mu__bash") {
                    self.post_context.borrow_mut().take()
                } else {
                    None
                };
                Ok(match extra {
                    Some(text) => {
                        json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "additionalContext": text}})
                    }
                    None => json!({}),
                })
            }
            other => {
                let e = format!("unsupported subtype {other}");
                self.out.log.write("note", &json!({"error": e, "request_id": id}));
                Err(e)
            }
        };
        if self.cancelled.borrow_mut().remove(&id) {
            self.out.log.write("note", &json!({"cancelled_request_not_answered": id}));
            return;
        }
        self.out.send(&match result {
            Ok(v) => {
                json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": v}})
            }
            Err(e) => {
                json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": e}})
            }
        });
    }
}

pub struct Session {
    pub label: String,
    out: Out,
    stop: CancellationToken,
    events: mpsc::UnboundedReceiver<(u64, Value)>,
    pending: Pending,
    next_id: Cell<u64>,
    pub seen: Vec<(u64, Value)>,
    /// The `system`/`init` event; `Null` until it arrives.
    pub init: Value,
    pub init_response: Value,
    pub result_ms: Vec<u64>,
    pub permission_asks: Rc<RefCell<Vec<Value>>>,
    pub hooks: Rc<RefCell<Vec<Value>>>,
    pub post_context: Rc<RefCell<Option<String>>>,
    pub server: Rc<MuServer>,
    child: Child,
    start: Instant,
    out_dir: PathBuf,
}

impl Session {
    pub async fn start(opts: SessionOpts, server: Rc<MuServer>, out_dir: &Path) -> Result<Self> {
        let start = server.start;
        let log = Rc::new(Log::create(&out_dir.join(format!("{}.ndjson", opts.label)), start)?);
        let mut cmd = Command::new(&opts.claude);
        cmd.current_dir(&opts.cwd)
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json"])
            .args(["--verbose", "--include-partial-messages", "--model", &opts.model])
            .arg("--system-prompt-file")
            .arg(&opts.prompt_file)
            .args(["--tools", opts.builtin_tools, "--setting-sources=", "--strict-mcp-config"])
            .args(["--mcp-config", r#"{"mcpServers":{"mu":{"type":"sdk","name":"mu"}}}"#])
            .args(["--allowedTools", &opts.allowed.join(",")])
            .args(["--permission-prompt-tool", "stdio"])
            .args(&opts.extra_args)
            .env("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")
            .env("ENABLE_TOOL_SEARCH", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if opts.disable_attachments {
            cmd.env("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1");
        }
        cmd.envs(opts.extra_env.iter().map(|(k, v)| (k, v)));
        log.write("note", &json!({"spawn": format!("{cmd:?}")}));
        let mut child = cmd.spawn().map_err(|e| anyhow!("cannot start {}: {e}", opts.claude.display()))?;
        let (stdin, stdout, stderr) = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(i), Some(o), Some(e)) => (i, o, e),
            _ => bail!("claude pipes missing"),
        };

        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let out = Out { tx, log: log.clone() };
        let stop = CancellationToken::new();
        let stop_writer = stop.clone();
        tokio::task::spawn_local(async move {
            let mut stdin = stdin;
            loop {
                tokio::select! {
                    line = rx.recv() => {
                        let Some(line) = line else { break };
                        let w = async {
                            stdin.write_all(line.as_bytes()).await?;
                            stdin.write_all(b"\n").await?;
                            stdin.flush().await
                        };
                        if w.await.is_err() {
                            break;
                        }
                    }
                    _ = stop_writer.cancelled() => break,
                }
            }
        });

        let stderr_path = out_dir.join(format!("{}.stderr.log", opts.label));
        tokio::task::spawn_local(async move {
            let mut lines = BufReader::new(stderr).lines();
            let Ok(mut f) = std::fs::File::create(stderr_path) else { return };
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = std::io::Write::write_all(&mut f, format!("{l}\n").as_bytes());
            }
        });

        let pending: Pending = Rc::default();
        let (ev_tx, events) = mpsc::unbounded_channel::<(u64, Value)>();
        let handler = Rc::new(Handler {
            out: out.clone(),
            server: server.clone(),
            asks: Rc::default(),
            hooks: Rc::default(),
            post_context: Rc::default(),
            cancelled: RefCell::default(),
            start,
        });
        let (asks, hooks, post_context) = (handler.asks.clone(), handler.hooks.clone(), handler.post_context.clone());
        tokio::task::spawn_local(read_loop(stdout, handler, pending.clone(), ev_tx, log));

        let mut s = Self {
            label: opts.label.clone(),
            out,
            stop,
            events,
            pending,
            next_id: Cell::new(1),
            seen: Vec::new(),
            init: Value::Null,
            init_response: Value::Null,
            result_ms: Vec::new(),
            permission_asks: asks,
            hooks,
            post_context,
            server,
            child,
            start,
            out_dir: out_dir.to_path_buf(),
        };
        let hook = |id: &str| json!([{"matcher": null, "hookCallbackIds": [id]}]);
        let mut init = json!({
            "subtype": "initialize",
            "hooks": {
                "PreToolUse": hook("pre"),
                "PostToolUse": hook("post"),
                "SubagentStart": hook("sub_start"),
                "SubagentStop": hook("sub_stop"),
            },
        });
        if let Some(agents) = opts.agents {
            init["agents"] = agents;
        }
        s.init_response = s.control(init).await?;
        s.wait_init(Duration::from_secs(3)).await;
        Ok(s)
    }

    pub fn t_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// Records one event; true when it is a `result`.
    fn take(&mut self, t: u64, v: Value) -> bool {
        if v["type"] == "system" && v["subtype"] == "init" {
            self.init = v.clone();
        }
        let is_result = v["type"] == "result";
        if is_result {
            self.result_ms.push(t);
        }
        self.seen.push((t, v));
        is_result
    }

    /// Waits for the `system`/`init` event. Claude Code may only emit it with the first user turn, so
    /// a miss is not an error: `until_result` picks it up later.
    async fn wait_init(&mut self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while self.init.is_null() {
            let rem = deadline.saturating_duration_since(Instant::now());
            match tokio::time::timeout(rem, self.events.recv()).await {
                Ok(Some((t, v))) => {
                    self.take(t, v);
                }
                _ => break,
            }
        }
    }

    pub fn send_user(&self, text: &str) {
        self.out.send(&json!({
            "type": "user",
            "message": {"role": "user", "content": text},
            "parent_tool_use_id": null,
            "session_id": "default",
        }));
    }

    pub async fn control(&self, request: Value) -> Result<Value> {
        let id = format!("req_{}", self.next_id.get());
        self.next_id.set(self.next_id.get() + 1);
        let (tx, rx) = oneshot::channel();
        self.pending.borrow_mut().insert(id.clone(), tx);
        self.out.send(&json!({"type": "control_request", "request_id": id, "request": request}));
        match tokio::time::timeout(Duration::from_secs(60), rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => bail!("control request {id} failed: {e}"),
            Ok(Err(_)) => bail!("claude exited during control request {id}"),
            Err(_) => bail!("control request {id} timed out"),
        }
    }

    pub async fn until_result(&mut self, limit: Duration) -> Result<Value> {
        let deadline = Instant::now() + limit;
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            let (t, v) = match tokio::time::timeout(rem, self.events.recv()).await {
                Ok(Some(e)) => e,
                Ok(None) => bail!("claude exited before a result"),
                Err(_) => bail!("no result within {limit:?}"),
            };
            let copy = v.clone();
            if self.take(t, v) {
                return Ok(copy);
            }
        }
    }

    pub async fn close(mut self) -> Result<()> {
        self.stop.cancel();
        if tokio::time::timeout(Duration::from_secs(30), self.child.wait()).await.is_err() {
            let _ = self.child.kill().await;
        }
        let calls: Vec<Value> = self.server.calls.borrow().iter().map(|c| c.to_json()).collect();
        let dir = &self.out_dir;
        std::fs::write(dir.join(format!("{}.calls.json", self.label)), serde_json::to_string_pretty(&calls)?)?;
        let hooks = self.hooks.borrow().clone();
        std::fs::write(dir.join(format!("{}.hooks.json", self.label)), serde_json::to_string_pretty(&hooks)?)?;
        let asks = self.permission_asks.borrow().clone();
        std::fs::write(dir.join(format!("{}.asks.json", self.label)), serde_json::to_string_pretty(&asks)?)?;
        Ok(())
    }
}

async fn read_loop(
    stdout: tokio::process::ChildStdout,
    h: Rc<Handler>,
    pending: Pending,
    events: mpsc::UnboundedSender<(u64, Value)>,
    log: Rc<Log>,
) {
    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            log.write("note", &json!({"unparsed": line}));
            continue;
        };
        log.write("out", &v);
        match v["type"].as_str() {
            Some("control_response") => {
                let r = &v["response"];
                let id = r["request_id"].as_str().unwrap_or("").to_string();
                let res = if r["subtype"] == "error" {
                    Err(r["error"].as_str().unwrap_or("error").to_string())
                } else {
                    Ok(r["response"].clone())
                };
                let waiter = pending.borrow_mut().remove(&id);
                if let Some(tx) = waiter {
                    let _ = tx.send(res);
                }
            }
            Some("control_request") => {
                tokio::task::spawn_local(h.clone().control_request(v));
            }
            Some("control_cancel_request") => {
                let id = v["request_id"].as_str().unwrap_or("").to_string();
                h.server.cancel_control(&id);
                h.cancelled.borrow_mut().insert(id);
            }
            Some("keep_alive") => {}
            _ => {
                let _ = events.send((h.ms(), v));
            }
        }
    }
}
