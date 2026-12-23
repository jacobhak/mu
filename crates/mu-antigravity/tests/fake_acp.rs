//! Deterministic offline tests for `mu-antigravity` using a fake `antigravity` executable script.

use mu_antigravity::{
    Client, ContentBlock, Inbound, McpServerConfig, PermissionDecision, Readiness, SessionUpdate, SpawnOpts,
    complete_once, probe_readiness,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_util::sync::CancellationToken;

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mu-antigravity-test-{name}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn write_fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    mu_testutil::write_executable(&path, body);
    path
}

#[tokio::test]
async fn probe_handles_missing_unauth_and_ready() {
    let dir = temp_dir("probe");

    // Missing binary.
    let missing = probe_readiness(Some("./does-not-exist"), &dir, None, None, false).await;
    assert!(matches!(missing, Readiness::NotInstalled { .. }));

    // Unauthenticated (-32000 on session/new).
    let unauth = write_fake_script(
        &dir,
        "agy-unauth",
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.5.20"},"agentCapabilities":{"_meta":{"antigravity":{"tier":true,"systemPrompt":{"append":true}}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Authentication required"}}\n' "$id"
      ;;
  esac
done
"#,
    );
    let res = probe_readiness(Some(unauth.to_str().expect("utf8")), &dir, None, None, true).await;
    assert!(matches!(res, Readiness::NotAuthenticated { .. }), "got {res:?}");

    // Ready + model discovery.
    let ready = write_fake_script(
        &dir,
        "agy-ready",
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.5.20"},"agentCapabilities":{"_meta":{"antigravity":{"tier":true,"systemPrompt":{"append":true}}},"sessionCapabilities":{"resume":{},"close":{},"list":{}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"sess-1","models":{"currentModelId":"gemini-4-neon-low","availableModels":[{"modelId":"gemini-4-neon-low","name":"Gemini 4 Neon (Low)"},{"modelId":"gemini-3.8-flash","name":"Gemini 3.8 Flash"}]},"_meta":{"antigravity":{"tier":{"name":"Google AI Pro","id":"g1-pro-tier"}}}}}\n' "$id"
      ;;
    *'"method":"session/close"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#,
    );
    let res = probe_readiness(Some(ready.to_str().expect("utf8")), &dir, None, None, true).await;
    match res {
        Readiness::Ready { version, tier, models, .. } => {
            assert_eq!(version, "1.5.20");
            assert_eq!(tier.as_ref().map(|t| t.name.as_str()), Some("Google AI Pro"));
            assert_eq!(models.len(), 2);
            assert_eq!(models[0].id, "gemini-4-neon-low");
        }
        other => panic!("expected Ready, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn streaming_permission_cancel_and_complete_once() {
    let dir = temp_dir("stream");
    let script = write_fake_script(
        &dir,
        "agy-full",
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.5.20"},"agentCapabilities":{"_meta":{"antigravity":{"tier":true,"systemPrompt":{"append":true}}},"sessionCapabilities":{"resume":{},"close":{}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"sess-42","models":{"currentModelId":"gemini-4-neon-low","availableModels":[{"modelId":"gemini-4-neon-low","name":"Gemini 4 Neon"}]},"configOptions":[{"id":"thought_level","name":"Thought Level","currentValue":"low","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}]}}\n' "$id"
      ;;
    *'"method":"session/set_config_option"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"configOptions":[{"id":"thought_level","name":"Thought Level","currentValue":"high","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}]}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-42","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking..."}}}}\n'
      printf '{"jsonrpc":"2.0","id":9001,"method":"session/request_permission","params":{"sessionId":"sess-42","toolCall":{"toolCallId":"tc-1","title":"mcp_mu_read","kind":"other"},"options":[{"optionId":"opt-allow","name":"Allow","kind":"allow_once"},{"optionId":"opt-reject","name":"Reject","kind":"reject_once"}]}}\n'
      IFS= read -r perm_reply
      case "$perm_reply" in
        *'"opt-allow"'*)
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-42","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ALLOWED_OK"}}}}\n'
          ;;
        *)
          printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-42","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"DENIED_OK"}}}}\n'
          ;;
      esac
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn","usage":{"inputTokens":10,"outputTokens":5,"cachedReadTokens":2,"cachedWriteTokens":0,"thoughtTokens":3,"totalTokens":20}}}\n' "$id"
      ;;
    *'"method":"session/close"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#,
    );

    let mut client = Client::spawn(SpawnOpts::new(script.clone(), dir.clone())).await.expect("spawn");
    assert!(client.init().supports_system_prompt_append);
    let handle = client.handle();

    let sess = handle.session_new(&dir, &[], Some("extra rules")).await.expect("session/new");
    assert_eq!(sess.session_id, "sess-42");

    let opts = handle.session_set_config_option("sess-42", "thought_level", "high").await.expect("set config");
    assert_eq!(opts[0].current_value, "high");

    let mut prompt_rx =
        handle.session_prompt_start("sess-42", &[ContentBlock::text("hello")]).await.expect("prompt start");

    let mut thought = String::new();
    let mut text = String::new();
    let result = loop {
        tokio::select! {
            biased;
            ev = client.recv() => match ev.expect("inbound") {
                Inbound::Update { update: SessionUpdate::AgentThoughtChunk { text: t }, .. } => thought.push_str(&t),
                Inbound::Update { update: SessionUpdate::AgentMessageChunk { text: t }, .. } => text.push_str(&t),
                Inbound::PermissionRequest(req) => {
                    let allow = req.find_option(&["allow_once"]).expect("allow_once").to_string();
                    handle.reply_permission(req.rpc_id, PermissionDecision::Selected(allow)).await.expect("reply");
                }
                _ => {}
            },
            res = &mut prompt_rx => {
                while let Some(ev) = client.try_recv() {
                    match ev {
                        Inbound::Update { update: SessionUpdate::AgentThoughtChunk { text: t }, .. } => thought.push_str(&t),
                        Inbound::Update { update: SessionUpdate::AgentMessageChunk { text: t }, .. } => text.push_str(&t),
                        _ => {}
                    }
                }
                break res.expect("rx").expect("rpc ok");
            }
        }
    };
    assert_eq!(thought, "thinking...");
    assert_eq!(text, "ALLOWED_OK");
    assert_eq!(result["stopReason"], "end_turn");
    client.close().await.expect("close");

    // complete_once automatically rejects permission requests.
    let (once_text, once_res) =
        complete_once(SpawnOpts::new(script, dir.clone()), None, None, "hi", CancellationToken::new())
            .await
            .expect("complete_once");
    assert_eq!(once_text, "DENIED_OK");
    assert_eq!(once_res.usage.as_ref().map(|u| u.thought_tokens), Some(3));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn new_and_resumed_sessions_declare_mcp_tools_eagerly() {
    let dir = temp_dir("eager");
    let log = dir.join("requests.log");
    let script = write_fake_script(
        &dir,
        "agy-eager",
        &format!(
            r#"#!/bin/sh
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{}"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"sessionId":"sess-1"}}}}\n' "$id"
done
"#,
            log.display()
        ),
    );
    let client = Client::spawn(SpawnOpts::new(script, dir.clone())).await.expect("spawn");
    let handle = client.handle();
    let servers = [McpServerConfig::Http { name: "mu".into(), url: "http://127.0.0.1:1/mcp".into(), headers: vec![] }];
    handle.session_new(&dir, &servers, Some("extra rules")).await.expect("session/new");
    handle.session_resume("sess-1", &dir, &servers).await.expect("session/resume");
    client.close().await.expect("close");

    let sent = std::fs::read_to_string(&log).expect("log");
    let params = |method: &str| -> serde_json::Value {
        sent.lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("json"))
            .find(|v| v["method"] == method)
            .expect("request")["params"]
            .clone()
    };
    let new = params("session/new");
    assert_eq!(new["_meta"]["antigravity"]["eagerMcpServers"], serde_json::json!(["mu"]));
    assert_eq!(new["_meta"]["antigravity"]["systemPrompt"]["append"], "extra rules");
    assert_eq!(params("session/resume")["_meta"]["antigravity"]["eagerMcpServers"], serde_json::json!(["mu"]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_absolute_app_data_dir() {
    let dir = temp_dir("abs-dir");
    let mut opts = SpawnOpts::new(PathBuf::from("/bin/true"), dir.clone());
    opts.app_data_dir = Some("/tmp/bad-abs".to_string());
    let err = Client::spawn(opts).await.err().expect("should fail");
    assert!(err.to_string().contains("relative directory name"), "err={err}");
    let _ = std::fs::remove_dir_all(&dir);
}
