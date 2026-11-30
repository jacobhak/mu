//! Live integration probes against a real authenticated `claude` CLI (Milestone 1).
//!
//! Marked `#[ignore]` so `scripts/ci-checks.sh` stays offline and deterministic.
//! Run manually on a host with an authenticated `claude` binary, e.g.:
//!   CLAUDE_CONFIG_DIR=... ./target/live_probe --ignored --nocapture

use mu_claude::{
    Client, HostReply, HostRequestKind, Inbound, PromptPriority, Readiness, SpawnOpts, StreamFrame, UserMessage,
    probe_readiness, resolve_command,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn claude_bin() -> PathBuf {
    resolve_command(None, Path::new(".")).expect("claude binary must be on PATH for live probes")
}

fn config_dir_from_env() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from)
}

fn disposable_repo(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mu-claude-live-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(dir.join("hello.txt"), "sentinel-file-contents\n").expect("write");
    dir
}

fn default_hooks() -> Value {
    let hook = |id: &str| json!([{"matcher": null, "hookCallbackIds": [id]}]);
    json!({
        "PreToolUse": hook("pre"),
        "PostToolUse": hook("post"),
        "SubagentStart": hook("sub_start"),
        "SubagentStop": hook("sub_stop"),
    })
}

fn mcp_ok(id: Value, result: Value) -> Value {
    json!({"mcp_response": {"jsonrpc": "2.0", "id": id, "result": result}})
}

/// Probe 1: `initialize` model list, `system/init` tool/MCP isolation with an extra `.mcp.json`,
/// and verifying a denied native `Agent` call does not start or touch a sentinel.
#[tokio::test]
#[ignore = "live probe against real authenticated claude CLI"]
async fn probe_1_init_surface_and_denied_agent() {
    let dir = disposable_repo("probe1");
    // Drop a bogus project .mcp.json to verify `--strict-mcp-config --setting-sources=` ignores it.
    std::fs::write(dir.join(".mcp.json"), r#"{"mcpServers":{"rogue":{"command":"false","args":[]}}}"#)
        .expect("write .mcp.json");

    let readiness = probe_readiness(None, &dir, config_dir_from_env().as_deref(), true).await;
    eprintln!("[probe1] readiness = {readiness:?}");
    assert!(matches!(readiness, Readiness::Ready { .. }), "expected Ready, got {readiness:?}");

    let mut opts = SpawnOpts::new(claude_bin(), dir.clone(), "haiku");
    opts.config_dir = config_dir_from_env();
    opts.builtin_tools = "Agent".to_string();
    opts.allowed_tools = vec!["mcp__mu__ping".to_string()];
    opts.hooks = Some(default_hooks());
    opts.agents = Some(json!({
        "scout": {
            "description": "Read-only scout",
            "prompt": "You are a scout.",
            "tools": ["mcp__mu__ping"]
        }
    }));

    let mut client = Client::spawn(opts).await.expect("spawn");
    eprintln!("[probe1] init models = {:?}", client.models());
    assert!(!client.models().is_empty(), "initialize should return model list");

    let handle = client.handle();
    handle
        .send_user(&UserMessage::text(
            "Launch a scout subagent using the Agent tool to call ping. If denied, just reply DENIED.",
        ))
        .await
        .expect("send");

    let mut init_mcps = Vec::new();
    let mut saw_can_use_agent = false;
    let mut saw_subagent_start = false;

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let Some(ev) = tokio::time::timeout(Duration::from_secs(30), client.recv()).await.expect("timeout") else {
            break;
        };
        match ev {
            Inbound::Event(StreamFrame::SystemInit(init)) => {
                init_mcps = init.mcp_servers.iter().map(|m| (m.name.clone(), m.status.clone())).collect();
                eprintln!("[probe1] system/init tools={:?} mcps={init_mcps:?}", init.tools);
            }
            Inbound::HostRequest(req) => match req.kind {
                HostRequestKind::McpMessage { message, .. } => {
                    let method = message["method"].as_str().unwrap_or("");
                    let id = message.get("id").cloned();
                    let resp = match method {
                        "initialize" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "mu", "version": "test"}}),
                            )
                        }),
                        "tools/list" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"tools": [{"name": "ping", "description": "Return pong", "inputSchema": {"type": "object", "properties": {}}}]}),
                            )
                        }),
                        "tools/call" => id.map(|id| {
                            mcp_ok(id, json!({"content": [{"type": "text", "text": "pong"}], "isError": false}))
                        }),
                        _ => None,
                    };
                    let payload = resp.unwrap_or_else(|| json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}));
                    handle.reply(&req.request_id, HostReply::Success(payload)).await.expect("reply mcp");
                }
                HostRequestKind::CanUseTool { tool_name, .. } => {
                    eprintln!("[probe1] can_use_tool: {tool_name}");
                    if tool_name == "Agent" || tool_name == "Task" {
                        saw_can_use_agent = true;
                        handle
                            .reply(
                                &req.request_id,
                                HostReply::Success(
                                    json!({"behavior": "deny", "message": "Agent denied by host policy"}),
                                ),
                            )
                            .await
                            .expect("deny agent");
                    } else {
                        handle
                            .reply(
                                &req.request_id,
                                HostReply::Success(json!({"behavior": "deny", "message": "Unexpected tool"})),
                            )
                            .await
                            .expect("deny");
                    }
                }
                HostRequestKind::HookCallback { callback_id, .. } => {
                    if callback_id == "sub_start" {
                        saw_subagent_start = true;
                    }
                    handle.reply(&req.request_id, HostReply::Success(json!({}))).await.expect("reply hook");
                }
                HostRequestKind::Unknown { subtype, .. } => {
                    handle.reply(&req.request_id, HostReply::Error(format!("unknown {subtype}"))).await.ok();
                }
            },
            Inbound::Event(StreamFrame::Result(res)) => {
                let text = res.result_text.unwrap_or_default();
                eprintln!("[probe1] result: is_error={} text={text:?}", res.is_error);
                break;
            }
            _ => {}
        }
    }

    assert!(init_mcps.iter().any(|(n, s)| n == "mu" && s == "connected"), "mu mcp should connect");
    assert!(!init_mcps.iter().any(|(n, _)| n == "rogue"), "rogue .mcp.json must be ignored");
    assert!(saw_can_use_agent, "expected can_use_tool gate for Agent");
    assert!(!saw_subagent_start, "denied Agent must not emit SubagentStart");

    let _ = client.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Probe 2: immediate steering (`priority: next`, `client_composed: true`), `--replay-user-messages`,
/// interrupt of a held MCP call, and `shouldQuery: false` behavior.
#[tokio::test]
#[ignore = "live probe against real authenticated claude CLI"]
async fn probe_2_steering_replay_interrupt_and_should_query() {
    let dir = disposable_repo("probe2");
    let mut opts = SpawnOpts::new(claude_bin(), dir.clone(), "haiku");
    opts.config_dir = config_dir_from_env();
    opts.allowed_tools = vec!["mcp__mu__step".to_string()];
    opts.replay_user_messages = true;
    opts.hooks = Some(default_hooks());

    let mut client = Client::spawn(opts).await.expect("spawn");
    let handle = client.handle();

    // First test shouldQuery: false (staging context without triggering a model turn).
    let stage_uuid = uuid::Uuid::new_v4().to_string();
    handle
        .send_user(
            &UserMessage::text("Context fact: the secret code word is ALBATROSS-42.")
                .with_uuid(&stage_uuid)
                .with_should_query(false),
        )
        .await
        .expect("send staged");

    // Wait briefly to see if shouldQuery:false emits a replay/result or stays quiet.
    let staged_quiet = tokio::time::timeout(Duration::from_secs(3), client.recv()).await;
    eprintln!("[probe2] shouldQuery:false immediate recv = {staged_quiet:?}");

    // Now send a real turn asking for 3 sequential step calls; after step 1 starts, steer immediately.
    let turn1_uuid = uuid::Uuid::new_v4().to_string();
    handle
        .send_user(
            &UserMessage::text(
                "Call the `step` tool with label=\"one\", then label=\"two\", then label=\"three\", one at a time. Also mention the code word if you know it.",
            )
            .with_uuid(&turn1_uuid),
        )
        .await
        .expect("send turn1");

    let mut steps_called: Vec<String> = Vec::new();
    let mut steered = false;
    let mut replayed_uuids: Vec<String> = Vec::new();

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let Some(ev) = tokio::time::timeout(Duration::from_secs(30), client.recv()).await.expect("timeout") else {
            break;
        };
        match ev {
            Inbound::Event(StreamFrame::User { uuid, is_replay, .. }) => {
                eprintln!("[probe2] user echo uuid={uuid:?} is_replay={is_replay}");
                if let Some(u) = uuid {
                    replayed_uuids.push(u);
                }
            }
            Inbound::HostRequest(req) => match req.kind {
                HostRequestKind::McpMessage { message, .. } => {
                    let method = message["method"].as_str().unwrap_or("");
                    let id = message.get("id").cloned();
                    let resp = match method {
                        "initialize" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "mu", "version": "test"}}),
                            )
                        }),
                        "tools/list" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"tools": [{
                                    "name": "step",
                                    "description": "Record a step label",
                                    "inputSchema": {"type": "object", "properties": {"label": {"type": "string"}}, "required": ["label"]}
                                }]}),
                            )
                        }),
                        "tools/call" => {
                            let label = message["params"]["arguments"]["label"].as_str().unwrap_or("").to_string();
                            eprintln!("[probe2] step called: {label}");
                            steps_called.push(label.clone());
                            if !steered {
                                steered = true;
                                let steer_uuid = uuid::Uuid::new_v4().to_string();
                                handle
                                    .send_user(
                                        &UserMessage::text(
                                            "STOP immediately. Do not call step \"two\" or \"three\". Instead call step with label=\"steered\" and finish.",
                                        )
                                        .with_uuid(&steer_uuid)
                                        .with_priority(PromptPriority::Next),
                                    )
                                    .await
                                    .expect("send steer");
                                tokio::time::sleep(Duration::from_millis(300)).await;
                            }
                            id.map(|id| {
                                mcp_ok(id, json!({"content": [{"type": "text", "text": format!("ok:{label}")}], "isError": false}))
                            })
                        }
                        _ => None,
                    };
                    let payload = resp.unwrap_or_else(|| json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}));
                    handle.reply(&req.request_id, HostReply::Success(payload)).await.expect("reply");
                }
                HostRequestKind::HookCallback { .. } => {
                    handle.reply(&req.request_id, HostReply::Success(json!({}))).await.ok();
                }
                _ => {
                    handle.reply(&req.request_id, HostReply::Error("unexpected".into())).await.ok();
                }
            },
            Inbound::Event(StreamFrame::Result(res)) => {
                let text = res.result_text.unwrap_or_default();
                eprintln!("[probe2] turn1 result: steps={steps_called:?} text={text:?}");
                break;
            }
            _ => {}
        }
    }

    eprintln!("[probe2] replayed_uuids={replayed_uuids:?}");
    assert!(steps_called.iter().any(|s| s == "steered"), "expected steered step, got {steps_called:?}");

    let _ = client.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Probe 3: `--resume <id>`, `--fork-session`, `get_context_usage`, and `set_model`.
#[tokio::test]
#[ignore = "live probe against real authenticated claude CLI"]
async fn probe_3_continuity_and_controls() {
    let dir = disposable_repo("probe3");
    let mut opts = SpawnOpts::new(claude_bin(), dir.clone(), "haiku");
    opts.config_dir = config_dir_from_env();
    opts.enable_mu_mcp = false;

    let mut client = Client::spawn(opts).await.expect("spawn");
    let handle = client.handle();
    handle
        .send_user(&UserMessage::text("Remember this token: PINEAPPLE-77. Reply with exactly OK."))
        .await
        .expect("send");

    let mut session_id = String::new();
    while let Some(ev) = client.recv().await {
        match ev {
            Inbound::Event(StreamFrame::SystemInit(init)) => {
                session_id = init.session_id;
            }
            Inbound::Event(StreamFrame::Result(res)) => {
                if let Some(sid) = res.session_id {
                    session_id = sid;
                }
                eprintln!("[probe3] turn1 session_id={session_id} text={:?}", res.result_text);
                break;
            }
            _ => {}
        }
    }
    assert!(!session_id.is_empty(), "expected session_id");

    // Check context usage control query.
    let ctx_usage = handle.get_context_usage().await;
    eprintln!("[probe3] get_context_usage = {ctx_usage:?}");

    // Check live set_model control.
    let set_model = handle.set_model("haiku").await;
    eprintln!("[probe3] set_model = {set_model:?}");

    let _ = client.close().await;

    // Fork-resume into a fresh process and verify PINEAPPLE-77 is remembered.
    let mut fork_opts = SpawnOpts::new(claude_bin(), dir.clone(), "haiku");
    fork_opts.config_dir = config_dir_from_env();
    fork_opts.enable_mu_mcp = false;
    fork_opts.resume_session_id = Some(session_id.clone());
    fork_opts.fork_session = true;

    let mut forked = Client::spawn(fork_opts).await.expect("spawn fork");
    forked
        .handle()
        .send_user(&UserMessage::text("What token did I ask you to remember? Reply with only the token."))
        .await
        .expect("send fork");

    let mut fork_session_id = String::new();
    let mut fork_answer = String::new();
    while let Some(ev) = forked.recv().await {
        match ev {
            Inbound::Event(StreamFrame::SystemInit(init)) => {
                fork_session_id = init.session_id;
            }
            Inbound::Event(StreamFrame::Result(res)) => {
                fork_answer = res.result_text.unwrap_or_default();
                eprintln!("[probe3] fork session_id={fork_session_id} answer={fork_answer:?}");
                break;
            }
            _ => {}
        }
    }

    assert_ne!(fork_session_id, session_id, "fork should get a new session_id");
    assert!(fork_answer.contains("PINEAPPLE-77"), "fork should remember sentinel, got {fork_answer:?}");

    let _ = forked.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Probe 4: two concurrent native subagents calling identical MCP tools, attribution via
/// `_meta.claudecode/toolUseId` + `PreToolUse`, and `usage` vs `modelUsage`.
#[tokio::test]
#[ignore = "live probe against real authenticated claude CLI"]
async fn probe_4_native_subagents_attribution_and_usage() {
    let dir = disposable_repo("probe4");
    let mut opts = SpawnOpts::new(claude_bin(), dir.clone(), "haiku");
    opts.config_dir = config_dir_from_env();
    opts.builtin_tools = "Agent".to_string();
    opts.allowed_tools = vec!["Agent".to_string(), "mcp__mu__ping".to_string()];
    opts.forward_subagent_text = true;
    opts.hooks = Some(default_hooks());
    opts.agents = Some(json!({
        "worker": {
            "description": "Calls ping",
            "prompt": "Call mcp__mu__ping with msg=\"same\" once and reply with its output.",
            "tools": ["mcp__mu__ping"]
        }
    }));

    let mut client = Client::spawn(opts).await.expect("spawn");
    let handle = client.handle();
    handle
        .send_user(&UserMessage::text(
            "Launch two `worker` subagents in parallel using the Agent tool. Once both finish, reply DONE.",
        ))
        .await
        .expect("send");

    // Map tool_use_id -> agent_id from PreToolUse hooks.
    let mut pre_tool_agent: HashMap<String, Option<String>> = HashMap::new();
    let mut attributed_calls: Vec<(String, Option<String>)> = Vec::new();
    let mut task_events = 0usize;

    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        let Some(ev) = tokio::time::timeout(Duration::from_secs(45), client.recv()).await.expect("timeout") else {
            break;
        };
        match ev {
            Inbound::Event(
                StreamFrame::TaskStarted(_) | StreamFrame::TaskProgress(_) | StreamFrame::TaskNotification(_),
            ) => {
                task_events += 1;
            }
            Inbound::HostRequest(req) => match req.kind {
                HostRequestKind::HookCallback { callback_id, tool_use_id, input } => {
                    if callback_id == "pre"
                        && let Some(tuid) = tool_use_id
                    {
                        let aid = input.get("agent_id").and_then(Value::as_str).map(String::from);
                        pre_tool_agent.insert(tuid, aid);
                    }
                    handle.reply(&req.request_id, HostReply::Success(json!({}))).await.ok();
                }
                HostRequestKind::McpMessage { message, .. } => {
                    let method = message["method"].as_str().unwrap_or("");
                    let id = message.get("id").cloned();
                    let resp = match method {
                        "initialize" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "mu", "version": "test"}}),
                            )
                        }),
                        "tools/list" => id.map(|id| {
                            mcp_ok(
                                id,
                                json!({"tools": [{
                                    "name": "ping",
                                    "description": "Echo msg",
                                    "inputSchema": {"type": "object", "properties": {"msg": {"type": "string"}}}
                                }]}),
                            )
                        }),
                        "tools/call" => {
                            let tuid = message["params"]["_meta"]["claudecode/toolUseId"]
                                .as_str()
                                .unwrap_or("")
                                .to_string();
                            let aid = pre_tool_agent.get(&tuid).cloned().flatten();
                            eprintln!("[probe4] mcp ping toolUseId={tuid} -> agent_id={aid:?}");
                            attributed_calls.push((tuid, aid));
                            id.map(|id| {
                                mcp_ok(id, json!({"content": [{"type": "text", "text": "pong"}], "isError": false}))
                            })
                        }
                        _ => None,
                    };
                    let payload = resp.unwrap_or_else(|| json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}));
                    handle.reply(&req.request_id, HostReply::Success(payload)).await.ok();
                }
                _ => {
                    handle.reply(&req.request_id, HostReply::Error("unexpected".into())).await.ok();
                }
            },
            Inbound::Event(StreamFrame::Result(res)) => {
                eprintln!(
                    "[probe4] result: task_events={task_events} usage={} modelUsage={} cost={:?}",
                    res.usage, res.model_usage, res.total_cost_usd
                );
                break;
            }
            _ => {}
        }
    }

    assert!(attributed_calls.len() >= 2, "expected >=2 subagent ping calls, got {attributed_calls:?}");
    assert!(
        attributed_calls.iter().all(|(_, aid)| aid.is_some()),
        "every subagent call must resolve to a non-null agent_id: {attributed_calls:?}"
    );

    let _ = client.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}
