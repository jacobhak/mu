//! Deterministic offline tests for `mu-claude` using a fake `claude` executable script.

use mu_claude::{
    Client, HostReply, HostRequestKind, Inbound, PromptPriority, Readiness, SpawnOpts, StreamFrame, UserMessage,
    complete_once, probe_readiness, usage,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mu-claude-test-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    mu_testutil::write_executable(&path, body);
    path
}

#[tokio::test]
async fn probe_handles_missing_old_unauth_and_ready() {
    let dir = temp_dir("probe");

    // Missing binary.
    let missing = probe_readiness(Some("./does-not-exist"), &dir, None, false).await;
    assert!(matches!(missing, Readiness::NotInstalled { .. }));

    // Old version.
    let old = write_fake_script(&dir, "claude-old", "#!/bin/sh\necho '2.1.100 (Claude Code)'\n");
    let res = probe_readiness(Some(old.to_str().expect("utf8")), &dir, None, false).await;
    assert!(matches!(res, Readiness::UnsupportedVersion { .. }), "expected UnsupportedVersion, got {res:?}");

    // Unauthenticated.
    let unauth = write_fake_script(
        &dir,
        "claude-unauth",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo '2.1.332 (Claude Code)'; exit 0; fi
if [ "$1" = "auth" ]; then echo '{"loggedIn":false,"authMethod":"none"}'; exit 0; fi
"#,
    );
    let res = probe_readiness(Some(unauth.to_str().expect("utf8")), &dir, None, false).await;
    assert!(matches!(res, Readiness::NotAuthenticated { .. }));

    // Ready + initialize model probe.
    let ready = write_fake_script(
        &dir,
        "claude-ready",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo '2.1.332 (Claude Code)'; exit 0; fi
if [ "$1" = "auth" ]; then printf '{"loggedIn":true,"authMethod":"claude.ai","configDirectory":"/tmp/cfg"}\nB '; exit 0; fi
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  if [ -n "$id" ]; then
    printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[{"value":"sonnet","displayName":"Claude Sonnet"},{"value":"haiku","displayName":"Claude Haiku"}]}}}\n' "$id"
  fi
done
"#,
    );
    let res = probe_readiness(Some(ready.to_str().expect("utf8")), &dir, None, true).await;
    match res {
        Readiness::Ready { auth_method, models, .. } => {
            assert_eq!(auth_method, "claude.ai");
            assert_eq!(models.len(), 2);
            assert_eq!(models[0].value, "sonnet");
            assert_eq!(models[1].value, "haiku");
        }
        other => panic!("expected Ready, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn usage_uses_only_control_requests_and_closes_on_success_and_failure() {
    let dir = temp_dir("usage");
    let fake = write_fake_script(
        &dir,
        "claude-usage",
        r#"#!/bin/sh
case "$CLAUDE_CONFIG_DIR" in
  "$(dirname "$0")/success"|"$(dirname "$0")/failure") ;;
  *) exit 1 ;;
esac
for flag in --setting-sources= --strict-mcp-config --safe-mode --no-session-persistence; do
  case " $* " in *" $flag "*) ;; *) exit 2 ;; esac
done
case " $* " in *" --mcp-config "*|*" --replay-user-messages "*) exit 3 ;; esac
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$CLAUDE_CONFIG_DIR/requests"
  id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"subtype":"initialize"'*)
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"account":{"email":"test@example.com"}}}}\n' "$id"
      ;;
    *'"subtype":"get_usage"'*)
      if [ "${CLAUDE_CONFIG_DIR##*/}" = failure ]; then
        printf '{"type":"control_response","response":{"subtype":"error","request_id":"%s","error":"quota read failed"}}\n' "$id"
      else
        printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"subscription_type":"pro","rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":23}}}}}\n' "$id"
      fi
      ;;
    *) exit 4 ;;
  esac
done
: > "$CLAUDE_CONFIG_DIR/closed"
"#,
    );
    for variant in ["success", "failure"] {
        let config = dir.join(variant);
        std::fs::create_dir(&config).expect("mkdir");
        let result = usage::fetch(&fake, Some(&config)).await;
        if variant == "success" {
            let report = result.expect("usage probe").expect("subscription report");
            assert_eq!(report.plan.as_deref(), Some("pro"));
            assert_eq!(report.email.as_deref(), Some("test@example.com"));
            assert_eq!(
                report.buckets,
                vec![usage::Bucket { window: "5h".into(), model: None, used_percent: 23.0, resets_at: None }]
            );
        } else {
            let err = result.expect_err("control error should propagate");
            assert!(format!("{err:#}").contains("quota read failed"));
        }
        assert!(config.join("closed").is_file(), "child did not finish after stdin closed");
        let transcript = std::fs::read_to_string(config.join("requests")).expect("control transcript");
        let frames: Vec<Value> =
            transcript.lines().map(|line| serde_json::from_str(line).expect("JSON frame")).collect();
        assert_eq!(frames.len(), 2);
        assert!(frames.iter().all(|f| f["type"] == "control_request"));
        assert_eq!(frames[0]["request"], json!({"subtype": "initialize"}));
        assert_eq!(frames[1]["request"], json!({"subtype": "get_usage", "skip_behaviors": true}));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn client_handles_host_requests_streaming_cancel_and_eof() {
    let dir = temp_dir("client");
    let fake = write_fake_script(
        &dir,
        "claude-fake",
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[{"value":"haiku","displayName":"Haiku"}]}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      printf '{"type":"system","subtype":"init","session_id":"sess-1","model":"claude-haiku","tools":["mcp__mu__read"],"mcp_servers":[{"name":"mu","status":"connected","source":"sdk"}]}\n'
      printf '{"type":"control_request","request_id":"cli_1","request":{"subtype":"mcp_message","server_name":"mu","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"path":"a.txt"}}}}}\n'
      printf '{"type":"control_request","request_id":"cli_2","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"tool_use_id":"tu_9"}}\n'
      printf '{"type":"control_cancel_request","request_id":"cli_2"}\n'
      ;;
    *'"type":"control_response"'*)
      printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}}\n'
      printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"total_cost_usd":0.001,"session_id":"sess-1","result":"hello"}\n'
      ;;
    *'"subtype":"interrupt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"still_queued":[]}}}\n' "$id"
      exit 0
      ;;
  esac
done
"#,
    );

    let mut opts = SpawnOpts::new(fake, dir.clone(), "haiku");
    opts.init_timeout = Duration::from_secs(5);
    opts.control_timeout = Duration::from_secs(5);
    let mut client = Client::spawn(opts).await.expect("spawn");
    assert_eq!(client.models().len(), 1);
    let handle = client.handle();

    handle.send_user(&UserMessage::text("hi").with_uuid("u1").with_priority(PromptPriority::Next)).await.expect("send");

    let mut saw_init = false;
    let mut saw_mcp = false;
    let mut saw_cancel = false;
    let mut saw_delta = false;
    let mut saw_result = false;

    while let Some(ev) = client.recv().await {
        match ev {
            Inbound::Event(StreamFrame::SystemInit(init)) => {
                assert_eq!(init.session_id, "sess-1");
                assert_eq!(init.tools, vec!["mcp__mu__read"]);
                saw_init = true;
            }
            Inbound::HostRequest(req) => match req.kind {
                HostRequestKind::McpMessage { server_name, message } => {
                    assert_eq!(server_name, "mu");
                    assert_eq!(message["method"], "tools/call");
                    saw_mcp = true;
                    handle
                        .reply(
                            &req.request_id,
                            HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "id": 1, "result": {}}})),
                        )
                        .await
                        .expect("reply");
                }
                HostRequestKind::CanUseTool { tool_name, .. } => {
                    assert_eq!(tool_name, "Bash");
                }
                other => panic!("unexpected host request: {other:?}"),
            },
            Inbound::HostCancel { request_id, .. } => {
                assert_eq!(request_id, "cli_2");
                saw_cancel = true;
            }
            Inbound::Event(StreamFrame::StreamEvent { event, .. }) => {
                if event["delta"]["text"] == "hello" {
                    saw_delta = true;
                }
            }
            Inbound::Event(StreamFrame::Result(res)) => {
                assert!(!res.is_error);
                assert_eq!(res.result_text.as_deref(), Some("hello"));
                saw_result = true;
                break;
            }
            _ => {}
        }
    }

    assert!(saw_init && saw_mcp && saw_cancel && saw_delta && saw_result);

    let int_res = handle.interrupt().await.expect("interrupt");
    assert_eq!(int_res["still_queued"], Value::Array(vec![]));

    // Wait for Exited event.
    let mut saw_exit = false;
    while let Some(ev) = client.recv().await {
        if matches!(ev, Inbound::Exited { .. }) {
            saw_exit = true;
            break;
        }
    }
    assert!(saw_exit);
    let _ = client.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn complete_once_collects_text() {
    let dir = temp_dir("oneshot");
    let fake = write_fake_script(
        &dir,
        "claude-oneshot",
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[]}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Short Title"}}}\n'
      printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"Short Title"}\n'
      exit 0
      ;;
  esac
done
"#,
    );

    let text = complete_once(&fake, &dir, None, "haiku", Some("Be brief"), "Name this", Duration::from_secs(5))
        .await
        .expect("complete_once");
    assert_eq!(text, "Short Title");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn oversize_line_is_skipped_without_failing_stream() {
    let dir = temp_dir("oversize");
    let fake = write_fake_script(
        &dir,
        "claude-oversize",
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[]}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      printf '{"type":"other","blob":"%0400d"}\n' 0
      printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"ok"}\n'
      exit 0
      ;;
  esac
done
"#,
    );
    let mut opts = SpawnOpts::new(fake, dir.clone(), "haiku");
    opts.max_line_bytes = 256;
    let mut client = Client::spawn(opts).await.expect("spawn");
    client.handle().send_user(&UserMessage::text("go")).await.expect("send");
    let mut got_result = false;
    while let Some(ev) = client.recv().await {
        if let Inbound::Event(StreamFrame::Result(r)) = ev {
            assert_eq!(r.result_text.as_deref(), Some("ok"));
            got_result = true;
            break;
        }
    }
    assert!(got_result);
    let _ = std::fs::remove_dir_all(&dir);
}
