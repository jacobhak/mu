//! The in-process MCP server: JSON-RPC messages arriving as `mcp_message` control requests are
//! answered from `mu_tools::Tools`. There is no permission gate; every scripted prompt is read-only.
use mu_base::events::{AgentEvent, EventTx};
use mu_tools::tools::{ToolCtx, Tools};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

const SERVED: [&str; 4] = ["read", "grep", "glob", "bash"];

#[derive(Clone, Copy, Default, Debug)]
pub struct Progress {
    pub bash_started: usize,
    pub bash_finished: usize,
}

pub struct CallRecord {
    pub rpc_id: Value,
    pub control_request_id: String,
    pub name: String,
    pub args: Value,
    pub meta: Value,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub is_error: bool,
    pub text_len: usize,
    pub cancelled_by: Option<&'static str>,
}

impl CallRecord {
    pub fn to_json(&self) -> Value {
        json!({
            "rpc_id": self.rpc_id,
            "control_request_id": self.control_request_id,
            "name": self.name,
            "args": self.args,
            "meta": self.meta,
            "start_ms": self.start_ms,
            "end_ms": self.end_ms,
            "is_error": self.is_error,
            "text_len": self.text_len,
            "cancelled_by": self.cancelled_by,
        })
    }

    pub fn duration_ms(&self) -> Option<u64> {
        self.end_ms.map(|e| e.saturating_sub(self.start_ms))
    }
}

pub struct MuServer {
    tools: Tools,
    events: EventTx,
    pub start: Instant,
    pub calls: RefCell<Vec<CallRecord>>,
    inflight: RefCell<HashMap<String, CancellationToken>>,
    /// Text appended to the next `bash` result (E3's tool-result steering).
    pub append_next: RefCell<Option<String>>,
    pub progress: tokio::sync::watch::Sender<Progress>,
}

fn key(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

fn ok(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn rpc_err(id: Value, code: i64, message: String) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

impl MuServer {
    /// Needs a tokio runtime (it spawns the notice and event drains).
    pub fn new(cwd: &Path) -> Rc<Self> {
        let (notice_tx, mut notice_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move { while notice_rx.recv().await.is_some() {} });
        let host = mu_tools::plugin::host::PluginHost::new_with_mcp(
            vec![],
            vec![],
            mu_tools::plugin::manifest::Lifetime::Session,
            mu_tools::mcp::cache::dir(),
            vec![],
            notice_tx,
            mu_tools::plugin::host::InitParams { cwd: cwd.display().to_string(), ..Default::default() },
            mu_tools::tools::is_builtin,
        );
        let tools = Tools::new(cwd.to_path_buf(), host);
        let (events, mut event_rx) = tokio::sync::mpsc::unbounded_channel::<AgentEvent>();
        tokio::spawn(async move { while event_rx.recv().await.is_some() {} });
        Rc::new(Self {
            tools,
            events,
            start: Instant::now(),
            calls: RefCell::new(Vec::new()),
            inflight: RefCell::new(HashMap::new()),
            append_next: RefCell::new(None),
            progress: tokio::sync::watch::channel(Progress::default()).0,
        })
    }

    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }

    /// `control_cancel_request` for `control_id`: cancels the call it carried.
    pub fn cancel_control(&self, control_id: &str) {
        if let Some(t) = self.inflight.borrow().get(&format!("ctl:{control_id}")) {
            t.cancel();
        }
        for c in self.calls.borrow_mut().iter_mut() {
            if c.control_request_id == control_id && c.end_ms.is_none() {
                c.cancelled_by = Some("control_cancel_request");
            }
        }
    }

    /// One JSON-RPC message; `None` for a notification, which has no reply.
    pub async fn handle(&self, msg: Value, control_id: &str) -> Option<Value> {
        let method = msg["method"].as_str().unwrap_or("").to_string();
        let id = msg.get("id").cloned();
        let params = msg["params"].clone();
        match method.as_str() {
            "initialize" => {
                let version = if params["protocolVersion"].is_null() {
                    json!("2025-06-18")
                } else {
                    params["protocolVersion"].clone()
                };
                id.map(|id| {
                    ok(
                        id,
                        json!({
                            "protocolVersion": version,
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "mu", "version": "spike"},
                        }),
                    )
                })
            }
            "tools/list" => {
                let defs = Tools::definitions();
                let tools: Vec<Value> = SERVED
                    .iter()
                    .filter_map(|n| defs.iter().find(|d| d.name == *n))
                    .map(|d| json!({"name": d.name, "description": d.description, "inputSchema": d.schema}))
                    .collect();
                id.map(|id| ok(id, json!({"tools": tools})))
            }
            "tools/call" => match id {
                Some(id) => Some(self.call(id, params, control_id).await),
                None => None,
            },
            "notifications/cancelled" => {
                let rpc = key(&params["requestId"]);
                if let Some(t) = self.inflight.borrow().get(&format!("rpc:{rpc}")) {
                    t.cancel();
                }
                for c in self.calls.borrow_mut().iter_mut() {
                    if key(&c.rpc_id) == rpc && c.end_ms.is_none() {
                        c.cancelled_by = Some("notifications/cancelled");
                    }
                }
                None
            }
            m if m.starts_with("notifications/") => None,
            m => id.map(|id| rpc_err(id, -32601, format!("method not found: {m}"))),
        }
    }

    async fn call(&self, id: Value, params: Value, control_id: &str) -> Value {
        let name = params["name"].as_str().unwrap_or("").to_string();
        let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
        let token = CancellationToken::new();
        let (rpc_key, ctl_key) = (format!("rpc:{}", key(&id)), format!("ctl:{control_id}"));
        {
            let mut inflight = self.inflight.borrow_mut();
            inflight.insert(rpc_key.clone(), token.clone());
            inflight.insert(ctl_key.clone(), token.clone());
        }
        let idx = {
            let mut calls = self.calls.borrow_mut();
            calls.push(CallRecord {
                rpc_id: id.clone(),
                control_request_id: control_id.to_string(),
                name: name.clone(),
                args: args.clone(),
                meta: params.get("_meta").cloned().unwrap_or(Value::Null),
                start_ms: self.ms(),
                end_ms: None,
                is_error: false,
                text_len: 0,
                cancelled_by: None,
            });
            calls.len() - 1
        };
        let is_bash = name == "bash";
        if is_bash {
            self.progress.send_modify(|p| p.bash_started += 1);
        }
        let ctx = ToolCtx {
            events: self.events.clone(),
            cancel: token,
            wait_interrupt: None,
            call_id: format!("mcp-{}", key(&id)),
            mode: None,
        };
        let out = self.tools.call(&name, &args, &ctx).await;
        let mut text = out.text.clone();
        if !out.images.is_empty() {
            text.push_str(&format!("\n[{} image(s) omitted by the spike]", out.images.len()));
        }
        if is_bash && let Some(extra) = self.append_next.borrow_mut().take() {
            text.push_str(&extra);
        }
        {
            let mut calls = self.calls.borrow_mut();
            let c = &mut calls[idx];
            c.end_ms = Some(self.ms());
            c.is_error = out.is_error;
            c.text_len = text.len();
        }
        if is_bash {
            self.progress.send_modify(|p| p.bash_finished += 1);
        }
        {
            let mut inflight = self.inflight.borrow_mut();
            inflight.remove(&rpc_key);
            inflight.remove(&ctl_key);
        }
        ok(id, json!({"content": [{"type": "text", "text": text}], "isError": out.is_error}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_server<F: AsyncFnOnce(Rc<MuServer>)>(f: F) {
        let dir = std::env::temp_dir().join(format!("mu-claude-spike-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("a.txt"), "hello spike\n").expect("write");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        tokio::task::LocalSet::new().block_on(&rt, async {
            let server = MuServer::new(&dir);
            f(server).await;
        });
    }

    #[test]
    fn lists_the_four_tools() {
        with_server(async |s| {
            let r = s.handle(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), "req_1").await.expect("reply");
            let tools = r["result"]["tools"].as_array().expect("tools");
            let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().expect("name")).collect();
            assert_eq!(names, ["read", "grep", "glob", "bash"]);
            assert!(tools.iter().all(|t| t["inputSchema"].is_object()));
        });
    }

    #[test]
    fn calls_read() {
        with_server(async |s| {
            let r = s
                .handle(
                    json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                           "params": {"name": "read", "arguments": {"path": "a.txt"}}}),
                    "req_2",
                )
                .await
                .expect("reply");
            assert_eq!(r["result"]["isError"], false, "{r}");
            assert!(r["result"]["content"][0]["text"].as_str().expect("text").contains("hello spike"));
            assert_eq!(s.calls.borrow().len(), 1);
        });
    }

    #[test]
    fn unknown_method_is_an_error() {
        with_server(async |s| {
            let r = s.handle(json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"}), "req_3").await;
            assert_eq!(r.expect("reply")["error"]["code"], -32601);
        });
    }

    #[test]
    fn notifications_have_no_reply() {
        with_server(async |s| {
            let r = s.handle(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), "req_4").await;
            assert!(r.is_none());
        });
    }
}
