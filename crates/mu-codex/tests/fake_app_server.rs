//! Integration tests for `mu-codex` against a fake `codex app-server --listen stdio://` script.
#![allow(clippy::unwrap_used)]

use mu_codex::protocol::{
    ApprovalDecision, ApprovalRequest, Notification, ThreadStartParams, TurnStartParams, UserInput,
};
use mu_codex::{Client, Event, Readiness, SpawnOpts, probe_readiness, usage};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn write_fake_codex(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("codex");
    fs::write(&path, format!("#!/usr/bin/env python3\n{body}")).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
    path
}

const FAKE_SERVER: &str = r#"
import sys, json

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rid = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({"id": rid, "result": {
            "userAgent": "mu/0.177.4 (Linux; x86_64) test",
            "codexHome": "/tmp/.codex",
            "platformFamily": "unix",
            "platformOs": "linux",
        }})
    elif method == "initialized":
        pass
    elif method == "account/read":
        send({"id": rid, "result": {
            "account": {"type": "chatgpt", "email": "test@example.com", "planType": "pro"},
            "requiresOpenaiAuth": True,
        }})
    elif method == "account/rateLimits/read":
        send({"id": rid, "result": {
            "accountId": "acct-fake",
            "rateLimits": {
                "limitId": "codex",
                "planType": "pro",
                "primary": {"usedPercent": 35.0, "windowDurationMins": 300, "resetsAt": 1800000000},
                "secondary": {"usedPercent": 12.0, "windowDurationMins": 10080, "resetsAt": 1800500000},
            }
        }})
    elif method == "model/list":
        send({"id": rid, "result": {"data": [
            {
                "id": "gpt-6.3-astra",
                "model": "gpt-6.3-astra",
                "displayName": "GPT-6.3-Astra",
                "description": "Frontier model",
                "hidden": False,
                "supportedReasoningEfforts": [
                    {"reasoningEffort": "low", "description": "low"},
                    {"reasoningEffort": "medium", "description": "med"},
                    {"reasoningEffort": "high", "description": "high"},
                ],
                "defaultReasoningEffort": "medium",
                "inputModalities": ["text", "image"],
            }
        ]}})
    elif method == "thread/start":
        send({"id": rid, "result": {"thread": {"id": "thr_fake_1"}}})
    elif method == "turn/start":
        send({"id": rid, "result": {"turn": {"id": "turn_fake_1"}}})
        send({"method": "turn/started", "params": {"threadId": "thr_fake_1", "turn": {"id": "turn_fake_1"}}})
        send({"method": "item/reasoning/summaryTextDelta", "params": {
            "threadId": "thr_fake_1", "turnId": "turn_fake_1", "itemId": "rs_1", "delta": "thinking..."
        }})
        # Request approval from client
        send({"id": 9001, "method": "item/commandExecution/requestApproval", "params": {
            "threadId": "thr_fake_1", "turnId": "turn_fake_1", "itemId": "cmd_1",
            "command": "echo hi", "cwd": "/tmp", "reason": "run test"
        }})
    elif rid == 9001 and "result" in msg:
        decision = msg["result"].get("decision")
        # Request user input
        send({"id": 9002, "method": "item/tool/requestUserInput", "params": {
            "threadId": "thr_fake_1", "turnId": "turn_fake_1", "itemId": "ask_1",
            "isBlocking": True,
            "questions": [{"id": "q1", "header": "Pick", "question": "Color?", "options": [{"label": "Blue", "description": "b"}]}]
        }})
    elif rid == 9002 and "result" in msg:
        ans = msg["result"]["answers"]["q1"]["answers"][0]
        send({"method": "item/agentMessage/delta", "params": {
            "threadId": "thr_fake_1", "turnId": "turn_fake_1", "itemId": "msg_1", "delta": f"Picked {ans}"
        }})
        send({"method": "thread/tokenUsage/updated", "params": {
            "threadId": "thr_fake_1", "turnId": "turn_fake_1",
            "tokenUsage": {
                "total": {"inputTokens": 200, "cachedInputTokens": 150, "outputTokens": 40, "reasoningOutputTokens": 10, "totalTokens": 240},
                "last": {"inputTokens": 200, "cachedInputTokens": 150, "outputTokens": 40, "reasoningOutputTokens": 10, "totalTokens": 240},
                "modelContextWindow": 272000,
            }
        }})
        send({"method": "turn/completed", "params": {
            "threadId": "thr_fake_1", "turn": {"id": "turn_fake_1", "status": "completed"}
        }})
    elif method == "turn/steer":
        send({"id": rid, "result": {"turnId": params.get("expectedTurnId", "turn_fake_1")}})
    elif method == "turn/interrupt":
        send({"id": rid, "result": {}})
"#;

#[tokio::test]
async fn full_turn_with_approvals_user_input_and_usage() {
    let dir = std::env::temp_dir().join(format!("mu-codex-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let bin = write_fake_codex(&dir, FAKE_SERVER);

    // 1. Probe readiness
    let ready = probe_readiness(Some(bin.to_str().unwrap()), &dir, true).await;
    match ready {
        Readiness::Ready { version, models, account, .. } => {
            assert_eq!(version, "0.177.4");
            assert_eq!(models.len(), 1);
            assert_eq!(models[0].id, "gpt-6.3-astra");
            assert!(models[0].supports_images());
            assert_eq!(account.unwrap().email.as_deref(), Some("test@example.com"));
        }
        other => panic!("expected Ready, got {other:?}"),
    }

    // 2. Usage / rate limits
    let limits = usage::fetch(&bin).await.unwrap().expect("expected limits");
    assert_eq!(limits.buckets.len(), 2);
    assert_eq!(limits.buckets[0].window, "5h");
    assert_eq!(limits.buckets[1].window, "weekly");

    // 3. Full turn with approval + requestUserInput + token usage
    let mut client = Client::spawn(SpawnOpts::new(bin, dir.clone())).await.unwrap();
    let mut events = client.take_events().unwrap();
    let handle = client.handle();

    let thread_id = handle
        .thread_start(&ThreadStartParams { model: Some("gpt-6.3-astra".into()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(thread_id, "thr_fake_1");

    let turn_id = handle
        .turn_start(&TurnStartParams {
            thread_id: thread_id.clone(),
            input: vec![UserInput::Text("hello".into())],
            model: Some("gpt-6.3-astra".into()),
            effort: Some("medium".into()),
            cwd: None,
            approval_policy: Some("on-request".into()),
        })
        .await
        .unwrap();
    assert_eq!(turn_id, "turn_fake_1");

    let mut text = String::new();
    let mut reasoning = String::new();
    let mut saw_usage = false;
    let mut completed = false;

    while let Some(ev) = events.recv().await {
        match ev {
            Event::Approval(ApprovalRequest::CommandExecution { id, command, .. }) => {
                assert_eq!(command, "echo hi");
                handle.reply_approval(id, ApprovalDecision::Accept).await.unwrap();
            }
            Event::Approval(ApprovalRequest::RequestUserInput { id, questions, .. }) => {
                assert_eq!(questions.len(), 1);
                let mut ans = BTreeMap::new();
                ans.insert("q1".into(), vec!["Blue".into()]);
                handle.reply_user_input(id, ans).await.unwrap();
            }
            Event::Notification(Notification::ReasoningDelta { delta, .. }) => reasoning.push_str(&delta),
            Event::Notification(Notification::AgentMessageDelta { delta, .. }) => text.push_str(&delta),
            Event::Notification(Notification::TokenUsageUpdated { usage, .. }) => {
                assert_eq!(usage.total.cached_input_tokens, 150);
                saw_usage = true;
            }
            Event::Notification(Notification::TurnCompleted(done)) => {
                assert_eq!(done.status, "completed");
                completed = true;
                break;
            }
            Event::Closed(_) => break,
            _ => {}
        }
    }

    assert!(completed);
    assert!(saw_usage);
    assert_eq!(reasoning, "thinking...");
    assert_eq!(text, "Picked Blue");

    client.close().await.unwrap();
    let _ = fs::remove_dir_all(&dir);
}
