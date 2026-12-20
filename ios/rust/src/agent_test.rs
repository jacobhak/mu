use std::process::Stdio;
use std::time::Duration;

use mu_testutil::{Reply, fake_server, tmp};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use crate::{Snapshot, wire};

pub(crate) const ANSWER: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"m1"}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"from the agent"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":10,"output_tokens":2}}

event: message_stop
data: {"type":"message_stop"}

"#;

#[tokio::test]
#[ignore = "requires MU_TEST_BINARY pointing to a built mu"]
async fn real_agent() {
    timeout(Duration::from_secs(60), async {
        let home = tmp();
        let reply = || Reply::new(200, ANSWER).header("content-type", "text/event-stream");
        let (base, _) = fake_server(vec![reply(), reply()]).await;
        let store = json!({"version":1,"providers":{"anthropic":{"key":"test-only","baseUrl":base}}});
        std::fs::write(home.join("auth.json"), store.to_string()).unwrap();
        let binary = std::env::var_os("MU_TEST_BINARY").unwrap();
        let contracts = Command::new(&binary).arg("contracts").output().await.unwrap();
        let contracts: Value = serde_json::from_slice(&contracts.stdout).unwrap();
        let shared = contracts["wire"].as_u64().unwrap() >= 38;
        let mut agent = Command::new(binary)
            .args(["agent", "--model", "anthropic/claude-sonnet-5-5"])
            .env_clear()
            .env("HOME", home.path())
            .env("MU_HOME", home.path())
            .env("MU_TEST_HOME", home.path())
            .env("PATH", home.path())
            .current_dir(home.path())
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(agent.stdout.take().unwrap()).lines();
        let start: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let socket = start["socket"].as_str().unwrap();
        let connect = || async move {
            let (send, input) = mpsc::channel(4);
            let (output, mut view) = watch::channel(Snapshot::default());
            let socket = socket.to_owned();
            let open = move |hello: Vec<u8>| {
                let socket = socket.clone();
                async move {
                    let mut stream = UnixStream::connect(socket).await?;
                    stream.write_all(&hello).await?;
                    Ok(stream)
                }
            };
            let task = tokio::spawn(wire::run(open, false, input, output));
            view.wait_for(|s| s.ready).await.unwrap();
            (send, view, task)
        };
        let (send, mut first, task) = connect().await;
        send.send(wire::Action::Prompt("hello".into())).await.unwrap();
        first.wait_for(|s| s.rows.iter().any(|r| r.role == "assistant" && r.text == "from the agent")).await.unwrap();
        let (second, mut replay, other) = connect().await;
        replay.wait_for(|s| s.rows.iter().any(|r| r.text == "from the agent")).await.unwrap();
        assert!(first.borrow().control);
        assert_eq!(replay.borrow().control, shared);
        if !shared {
            assert!(replay.borrow().status.contains("restart the agent"));
        }
        let sender = if shared { &second } else { &send };
        sender.send(wire::Action::Prompt("still live".into())).await.unwrap();
        for view in [&mut first, &mut replay] {
            view.wait_for(|s| s.rows.iter().any(|r| r.role == "user" && r.text == "still live")).await.unwrap();
        }
        assert!(first.borrow().control);
        drop((send, second));
        task.await.unwrap().unwrap();
        other.await.unwrap().unwrap();
        agent.kill().await.unwrap();
    })
    .await
    .expect("agent journey timed out");
}
