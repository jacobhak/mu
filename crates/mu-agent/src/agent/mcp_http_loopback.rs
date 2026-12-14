//! In-process loopback Streamable HTTP MCP server (`127.0.0.1:0/mcp`) for `antigravity acp`.
//!
//! Serves `initialize`, `ping`, `notifications/*`, and `tools/list` directly from a shared tool
//! snapshot (so `session/new` eager MCP discovery never deadlocks), and forwards `tools/call` and
//! `notifications/cancelled` to `Agent::run_antigravity_loop` over an `mpsc` channel.

use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;

/// A `tools/call` or `notifications/cancelled` event forwarded from the loopback HTTP server to `Agent`.
pub(super) enum McpHttpEvent {
    /// `cancel` fires when the HTTP request ends before a reply (client timeout or drop, server shutdown).
    Call {
        rpc_id: Value,
        name: String,
        args: Value,
        reply_tx: oneshot::Sender<Value>,
        cancel: CancellationToken,
    },
    Cancel {
        request_id: Value,
    },
}

/// Handle to the running loopback HTTP MCP server. Shuts down automatically on drop.
pub(super) struct LoopbackMcpServer {
    addr: SocketAddr,
    token: String,
    tools: Arc<Mutex<Vec<Value>>>,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl LoopbackMcpServer {
    /// Bind on `127.0.0.1:0` and start accepting MCP JSON-RPC requests over HTTP/1.1.
    pub(super) async fn start(initial_tools: Vec<Value>) -> std::io::Result<(Self, mpsc::Receiver<McpHttpEvent>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let token = uuid::Uuid::new_v4().to_string();
        let tools = Arc::new(Mutex::new(initial_tools));
        let shutdown = CancellationToken::new();
        let (tx, rx) = mpsc::channel::<McpHttpEvent>(64);

        let token_clone = token.clone();
        let tools_clone = Arc::clone(&tools);
        let shutdown_clone = shutdown.clone();

        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_clone.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else { break };
                        let tok = token_clone.clone();
                        let tls = Arc::clone(&tools_clone);
                        let ev_tx = tx.clone();
                        let sd = shutdown_clone.clone();
                        tokio::spawn(async move {
                            let _ = handle_conn(stream, &tok, &tls, &ev_tx, &sd).await;
                        });
                    }
                }
            }
        });

        Ok((Self { addr, token, tools, shutdown, task }, rx))
    }

    pub(super) fn url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    pub(super) fn bearer_header(&self) -> mu_antigravity::HttpHeader {
        mu_antigravity::HttpHeader { name: "Authorization".to_string(), value: self.auth_header_value() }
    }

    pub(super) fn auth_header_value(&self) -> String {
        format!("Bearer {}", self.token)
    }

    pub(super) fn set_tools(&self, defs: Vec<Value>) {
        if let Ok(mut g) = self.tools.lock() {
            *g = defs;
        }
    }
}

impl Drop for LoopbackMcpServer {
    fn drop(&mut self) {
        self.shutdown.cancel();
        self.task.abort();
    }
}

struct HttpRequest {
    method: String,
    path: String,
    auth: Option<String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<HttpRequest>> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "HTTP headers too large"));
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let head =
        std::str::from_utf8(&buf[..header_end]).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let path = parts.next().unwrap_or_default().to_string();

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    let mut auth: Option<String> = None;

    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "content-length" => {
                    content_length = val.parse::<usize>().ok();
                }
                "transfer-encoding" if val.to_ascii_lowercase().contains("chunked") => {
                    chunked = true;
                }
                "authorization" => {
                    auth = Some(val.to_string());
                }
                _ => {}
            }
        }
    }

    let mut rest = buf[header_end + 4..].to_vec();
    let body = if chunked {
        read_chunked_body(stream, &mut rest).await?
    } else if let Some(len) = content_length {
        if len > MAX_BODY_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "HTTP body too large"));
        }
        while rest.len() < len {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            rest.extend_from_slice(&tmp[..n]);
        }
        rest.truncate(len);
        rest
    } else {
        Vec::new()
    };

    Ok(Some(HttpRequest { method, path, auth, body }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn read_chunked_body(stream: &mut TcpStream, buf: &mut Vec<u8>) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut cursor = 0usize;
    loop {
        // Read chunk size line.
        let line_end = loop {
            if let Some(pos) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + pos;
            }
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(out);
            }
            buf.extend_from_slice(&tmp[..n]);
        };
        let size_str = std::str::from_utf8(&buf[cursor..line_end])
            .unwrap_or_default()
            .split(';')
            .next()
            .unwrap_or_default()
            .trim();
        let chunk_size = usize::from_str_radix(size_str, 16).unwrap_or(0);
        cursor = line_end + 2;
        if chunk_size == 0 {
            break;
        }
        if out.len() + chunk_size > MAX_BODY_BYTES {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "chunked HTTP body too large"));
        }
        while buf.len() < cursor + chunk_size + 2 {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let end = (cursor + chunk_size).min(buf.len());
        out.extend_from_slice(&buf[cursor..end]);
        cursor = (end + 2).min(buf.len());
    }
    Ok(out)
}

async fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    body: &[u8],
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn handle_conn(
    mut stream: TcpStream,
    expected_token: &str,
    tools: &Arc<Mutex<Vec<Value>>>,
    ev_tx: &mpsc::Sender<McpHttpEvent>,
    shutdown: &CancellationToken,
) -> std::io::Result<()> {
    let Some(req) = read_http_request(&mut stream).await? else {
        return Ok(());
    };

    let expected_auth = format!("Bearer {expected_token}");
    if req.auth.as_deref() != Some(expected_auth.as_str()) {
        return write_response(&mut stream, "401 Unauthorized", Some("text/plain"), b"unauthorized").await;
    }

    if req.path != "/mcp" {
        return write_response(&mut stream, "404 Not Found", Some("text/plain"), b"not found").await;
    }

    match req.method.as_str() {
        "DELETE" => {
            return write_response(&mut stream, "200 OK", None, b"").await;
        }
        "POST" => {}
        _ => {
            return write_response(&mut stream, "405 Method Not Allowed", None, b"").await;
        }
    }

    let Ok(msg) = serde_json::from_slice::<Value>(&req.body) else {
        let err = json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": "parse error"}});
        let bytes = serde_json::to_vec(&err).unwrap_or_default();
        return write_response(&mut stream, "400 Bad Request", Some("application/json"), &bytes).await;
    };

    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default();
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let version = if params["protocolVersion"].is_null() {
                json!("2025-06-18")
            } else {
                params["protocolVersion"].clone()
            };
            let resp = json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": {
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "mu", "version": env!("CARGO_PKG_VERSION") },
                }
            });
            let bytes = serde_json::to_vec(&resp).unwrap_or_default();
            write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await
        }
        "ping" => {
            let resp = json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": {} });
            let bytes = serde_json::to_vec(&resp).unwrap_or_default();
            write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await
        }
        "tools/list" => {
            let list = tools.lock().map(|g| g.clone()).unwrap_or_default();
            let resp = json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": { "tools": list }
            });
            let bytes = serde_json::to_vec(&resp).unwrap_or_default();
            write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await
        }
        "tools/call" => {
            let Some(rpc_id) = id else {
                return write_response(&mut stream, "202 Accepted", None, b"").await;
            };
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let (reply_tx, reply_rx) = oneshot::channel();
            let call_cancel = shutdown.child_token();

            if ev_tx
                .send(McpHttpEvent::Call { rpc_id: rpc_id.clone(), name, args, reply_tx, cancel: call_cancel.clone() })
                .await
                .is_err()
            {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "error": { "code": -32000, "message": "mu tool runner closed" }
                });
                let bytes = serde_json::to_vec(&resp).unwrap_or_default();
                return write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await;
            }

            // Wait for the reply. A disconnect or shutdown only signals `cancel`: the agent decides whether
            // the tool is still wanted.
            let mut probe = [0u8; 1];
            let resp = tokio::select! {
                res = reply_rx => match res {
                    Ok(v) => v,
                    Err(_) => json!({
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                        "error": { "code": -32000, "message": "tool call dropped" }
                    }),
                },
                read_res = stream.read(&mut probe) => {
                    if matches!(read_res, Ok(0) | Err(_)) {
                        call_cancel.cancel();
                        return Ok(());
                    }
                    json!({
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                        "error": { "code": -32000, "message": "unexpected trailing HTTP data" }
                    })
                }
                _ = shutdown.cancelled() => {
                    call_cancel.cancel();
                    return Ok(());
                }
            };
            let bytes = serde_json::to_vec(&resp).unwrap_or_default();
            write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await
        }
        "notifications/cancelled" => {
            if let Some(req_id) = params.get("requestId").cloned() {
                let _ = ev_tx.send(McpHttpEvent::Cancel { request_id: req_id }).await;
            }
            write_response(&mut stream, "202 Accepted", None, b"").await
        }
        m if m.starts_with("notifications/") => write_response(&mut stream, "202 Accepted", None, b"").await,
        other => {
            if let Some(rpc_id) = id {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "error": { "code": -32601, "message": format!("unsupported MCP method `{other}`") }
                });
                let bytes = serde_json::to_vec(&resp).unwrap_or_default();
                write_response(&mut stream, "200 OK", Some("application/json"), &bytes).await
            } else {
                write_response(&mut stream, "202 Accepted", None, b"").await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn post_raw(addr: SocketAddr, auth: Option<&str>, body: &str) -> String {
        let mut s = TcpStream::connect(addr).await.expect("connect");
        let auth_hdr = auth.map(|a| format!("Authorization: {a}\r\n")).unwrap_or_default();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth_hdr}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.expect("write");
        let mut out = String::new();
        s.read_to_string(&mut out).await.expect("read");
        out
    }

    #[tokio::test]
    async fn enforces_bearer_and_serves_initialize_list_and_call() {
        let defs = vec![json!({"name": "echo", "description": "echoes", "inputSchema": {"type": "object"}})];
        let (srv, mut rx) = LoopbackMcpServer::start(defs).await.expect("start");
        let auth = srv.bearer_header().value;

        // Unauthorized rejected.
        let unauth = post_raw(srv.addr, None, r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).await;
        assert!(unauth.starts_with("HTTP/1.1 401"), "got {unauth}");

        // Initialize + tools/list work immediately without polling rx.
        let init = post_raw(
            srv.addr,
            Some(&auth),
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        )
        .await;
        assert!(init.contains("\"serverInfo\""), "got {init}");

        let list = post_raw(srv.addr, Some(&auth), r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).await;
        assert!(list.contains("\"echo\""), "got {list}");

        // tools/call forwards to rx and returns reply.
        let addr = srv.addr;
        let auth_c = auth.clone();
        let client_fut = tokio::spawn(async move {
            post_raw(
                addr,
                Some(&auth_c),
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":1}}}"#,
            )
            .await
        });

        match rx.recv().await.expect("ev") {
            McpHttpEvent::Call { rpc_id, name, reply_tx, .. } => {
                assert_eq!(name, "echo");
                let _ = reply_tx.send(json!({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "result": {"content": [{"type": "text", "text": "ECHO_OK"}], "isError": false}
                }));
            }
            _ => panic!("expected Call"),
        }

        let call_resp = client_fut.await.expect("join");
        assert!(call_resp.contains("ECHO_OK"), "got {call_resp}");
    }
}
