//! `mu --acp` end to end: the real binary speaking ACP over pipes, with a private `MU_HOME` and cwd
//! and an Anthropic API served by a local fake. The test plays the client.
use mu_testutil::{Reply, block_on, fake_server};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const MODEL: &str = "anthropic/claude-sonnet-5-5";

fn frames(blocks: &[Value], stop: &str) -> String {
    let mut out =
        String::from("event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\"}}\n\n");
    for (i, b) in blocks.iter().enumerate() {
        out.push_str(&format!(
            "event: content_block_start\ndata: {}\n\n",
            json!({"type": "content_block_start", "index": i, "content_block": b["start"]})
        ));
        out.push_str(&format!(
            "event: content_block_delta\ndata: {}\n\n",
            json!({"type": "content_block_delta", "index": i, "delta": b["delta"]})
        ));
        out.push_str(&format!(
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{i}}}\n\n"
        ));
    }
    out.push_str(&format!(
        "event: message_delta\ndata: {}\n\n",
        json!({"type": "message_delta", "delta": {"stop_reason": stop}, "usage": {"input_tokens": 10, "output_tokens": 2}})
    ));
    out.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    out
}

fn sse(body: String) -> Reply {
    Reply::new(200, &body).header("content-type", "text/event-stream")
}

fn text(t: &str) -> Reply {
    sse(frames(
        &[json!({"start": {"type": "text", "text": ""}, "delta": {"type": "text_delta", "text": t}})],
        "end_turn",
    ))
}

fn tool_use(id: &str, name: &str, input: Value) -> Reply {
    sse(frames(
        &[json!({
            "start": {"type": "tool_use", "id": id, "name": name, "input": {}},
            "delta": {"type": "input_json_delta", "partial_json": input.to_string()},
        })],
        "tool_use",
    ))
}

type Seen = Arc<Mutex<Vec<String>>>;

/// Serves `replies` in order from a background thread; the base URL and the requests it saw.
fn serve(replies: Vec<Reply>) -> (String, Seen) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        block_on(async move {
            let (base, seen) = fake_server(replies).await;
            tx.send((base, seen)).unwrap();
            std::future::pending::<()>().await;
        })
    });
    rx.recv().unwrap()
}

fn home_with_key(base: &str) -> mu_testutil::TempDir {
    let home = mu_testutil::tmp();
    let store = json!({"version": 1, "providers": {"anthropic": {"key": "sk-test-key", "baseUrl": base}}});
    std::fs::write(home.join("auth.json"), store.to_string()).unwrap();
    std::fs::create_dir_all(home.join("empty-bin")).unwrap();
    home
}

struct Acp {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<Value>,
    /// Every message the agent sent, in order.
    log: Vec<Value>,
    next: u64,
    /// Directories the child runs in, removed after it is killed.
    held: Vec<mu_testutil::TempDir>,
}

impl Drop for Acp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What the client answers to a request of the agent: `(method, params)` to the result.
type Answer<'a> = &'a mut dyn FnMut(&str, &Value) -> Value;

fn nothing(_: &str, _: &Value) -> Value {
    json!({})
}

impl Acp {
    fn start(home: &Path, cwd: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mu"))
            .args(["--acp", "--model", MODEL])
            .current_dir(cwd)
            .env("MU_TEST_HOME", home)
            .env("MU_HOME", home)
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .env_remove("MU_PROFILE")
            .env_remove("OMP_PROFILE")
            .env_remove("MU_GATEWAY_URL")
            .env_remove("ANTHROPIC_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        });
        Self { child, stdin, rx, log: Vec::new(), next: 1, held: Vec::new() }
    }

    fn holding(mut self, dir: mu_testutil::TempDir) -> Self {
        self.held.push(dir);
        self
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Takes one message from the agent; a request of the agent's is answered by `answer`.
    fn pump(&mut self, wait: Duration, answer: Answer) -> Option<Value> {
        let m = self.rx.recv_timeout(wait).ok()?;
        self.log.push(m.clone());
        if let (Some(method), Some(id)) = (m["method"].as_str(), m.get("id")) {
            let result = answer(method, &m["params"]);
            self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        }
        Some(m)
    }

    /// Sends a request and returns its response, answering the agent's requests meanwhile.
    fn call_with(&mut self, method: &str, params: Value, answer: Answer) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Some(m) = self.pump(Duration::from_secs(1), answer)
                && m["id"] == json!(id)
                && m["method"].is_null()
            {
                return m;
            }
        }
        panic!("no response to {method}; log: {:#?}", self.log);
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.call_with(method, params, &mut nothing)
    }

    /// Keeps reading until some message matches, or panics after `secs`.
    fn wait_for(&mut self, what: &str, secs: u64, pred: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !self.log.iter().any(&pred) {
            if Instant::now() > end {
                panic!("never saw {what}; log: {:#?}", self.log);
            }
            self.pump(Duration::from_millis(200), &mut nothing);
        }
    }

    fn updates(&self) -> Vec<&Value> {
        self.log.iter().filter(|m| m["method"] == "session/update").map(|m| &m["params"]["update"]).collect()
    }

    fn init(&mut self, caps: Value) {
        let r = self.call("initialize", json!({"protocolVersion": 1, "clientCapabilities": caps}));
        assert_eq!(r["result"]["protocolVersion"], 1, "{r}");
    }

    fn init_v2(&mut self, caps: Value) -> Value {
        let r = self.call(
            "initialize",
            json!({
                "protocolVersion": 2,
                "info": {"name": "test-client", "version": "0.1.0"},
                "capabilities": caps,
            }),
        );
        assert_eq!(r["result"]["protocolVersion"], 2, "{r}");
        r["result"].clone()
    }

    fn new_session(&mut self, cwd: &Path) -> (String, Value) {
        let r = self.call("session/new", json!({"cwd": cwd, "mcpServers": []}));
        let sid = r["result"]["sessionId"].as_str().unwrap_or_else(|| panic!("no session: {r}")).to_string();
        (sid, r["result"].clone())
    }

    fn send_req(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn wait_response(&mut self, id: u64, answer: Answer) -> Value {
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            if let Some(m) = self.log.iter().find(|m| m["id"] == json!(id) && m["method"].is_null()).cloned() {
                return m;
            }
            self.pump(Duration::from_millis(200), answer);
        }
        panic!("no response for id {id}; log: {:#?}", self.log);
    }

    /// Waits for the `n`-th (0-indexed) idle `state_update` on `sid`, answering client requests meanwhile.
    fn wait_v2_idle(&mut self, sid: &str, nth: usize, answer: Answer) -> Value {
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            let idles: Vec<Value> = self
                .log
                .iter()
                .filter(|m| {
                    m["method"] == "session/update"
                        && m["params"]["sessionId"] == sid
                        && m["params"]["update"]["sessionUpdate"] == "state_update"
                        && m["params"]["update"]["state"] == "idle"
                })
                .map(|m| m["params"]["update"].clone())
                .collect();
            if let Some(u) = idles.get(nth) {
                return u.clone();
            }
            self.pump(Duration::from_millis(200), answer);
        }
        panic!("never saw idle #{nth} for {sid}; log: {:#?}", self.log);
    }

    fn prompt_with(&mut self, sid: &str, text: &str, answer: Answer) -> Value {
        self.call_with("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": text}]}), answer)
    }

    fn prompt(&mut self, sid: &str, text: &str) -> Value {
        self.prompt_with(sid, text, &mut nothing)
    }
}

fn setup(replies: Vec<Reply>) -> (Acp, mu_testutil::TempDir, Seen) {
    let (base, seen) = serve(replies);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    (Acp::start(&home, &cwd).holding(home), cwd, seen)
}

fn kind_of(u: &Value) -> &str {
    u["sessionUpdate"].as_str().unwrap_or("")
}

fn call_text(u: &Value) -> String {
    u["content"]
        .as_array()
        .map(|c| c.iter().filter_map(|x| x["content"]["text"].as_str()).collect::<Vec<_>>().join(""))
        .unwrap_or_default()
}

#[test]
fn a_session_offers_modes_and_commands_and_a_prompt_streams_its_reply() {
    let (mut acp, cwd, _) = setup(vec![text("hello from the fake")]);
    acp.init(json!({}));
    let (sid, res) = acp.new_session(&cwd);
    let modes: Vec<&str> =
        res["modes"]["availableModes"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!((modes, res["modes"]["currentModeId"].as_str()), (vec!["default", "plan"], Some("default")));
    let mode_option = res["configOptions"].as_array().unwrap().iter().find(|o| o["category"] == "mode").unwrap();
    assert_eq!(mode_option["currentValue"], "default");
    let r = acp.prompt(&sid, "hi");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    let ups = acp.updates();
    let cmds = ups.iter().find(|u| kind_of(u) == "available_commands_update").expect("commands are advertised");
    let names: Vec<&str> =
        cmds["availableCommands"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    for want in ["compact", "review", "plan", "rename"] {
        assert!(names.contains(&want), "{names:?}");
    }
    assert!(ups.iter().any(|u| kind_of(u) == "agent_message_chunk" && u["content"]["text"] == "hello from the fake"));
}

#[test]
fn model_roles_are_offered_with_what_they_are_for() {
    let (base, _) = serve(vec![]);
    let home = home_with_key(&base);
    std::fs::write(
        home.join("models.toml"),
        "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5\"\nplan = \"anthropic/claude-sonnet-5-5:high\"\ncommit = \"anthropic/claude-haiku-5-5\"\n",
    )
    .unwrap();
    let cwd = mu_testutil::tmp();
    let mut acp = Acp::start(&home, &cwd);
    acp.init(json!({}));
    let (sid, res) = acp.new_session(&cwd);
    let model = res["configOptions"].as_array().unwrap().iter().find(|o| o["category"] == "model").unwrap();
    let options = model["options"].as_array().unwrap();
    let role = |v: &str| options.iter().find(|o| o["value"] == v);
    let plan = role("@plan").unwrap_or_else(|| panic!("{options:?}"));
    assert_eq!(plan["description"], "plan mode · anthropic/claude-sonnet-5-5:high");
    assert!(role("@default").is_some());
    assert!(role("@review").is_none(), "unset roles are left out");
    let commit = role("@commit").unwrap_or_else(|| panic!("{options:?}"));
    assert_eq!(commit["description"], "custom role · anthropic/claude-haiku-5-5");
    let r = acp.call("session/set_config_option", json!({"sessionId": sid, "configId": "model", "value": "@plan"}));
    assert!(r["error"].is_null(), "{r}");
}

#[test]
fn a_failed_turn_is_an_error_response_not_end_turn() {
    let body = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
    let (mut acp, cwd, _) = setup(vec![Reply::new(401, body)]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.prompt(&sid, "hi");
    assert_eq!(r["error"]["code"], -32603, "{r}");
    assert!(r["error"]["message"].as_str().unwrap().contains("invalid x-api-key"), "{r}");
    assert!(
        acp.updates()
            .iter()
            .any(|u| kind_of(u) == "agent_message_chunk" && u["content"]["text"].as_str().unwrap().contains("Error"))
    );
}

#[test]
fn tool_calls_carry_locations_diffs_and_streamed_output() {
    let (mut acp, cwd, _) = setup(vec![
        tool_use("t1", "write", json!({"path": "hello.txt", "content": "hi\n"})),
        // The command ends only once the test has seen its first line.
        tool_use(
            "t2",
            "bash",
            json!({"command": "echo one; while [ ! -e go ]; do sleep 0.05; done; echo two", "timeout": 30}),
        ),
        text("done"),
    ]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let id = acp.next;
    acp.next += 1;
    let params = json!({"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]});
    acp.send(json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": params}));
    acp.wait_for("output of the running command", 20, |m| {
        let u = &m["params"]["update"];
        u["toolCallId"] == "t2" && u["status"] == "in_progress" && call_text(u).contains("one")
    });
    std::fs::write(cwd.join("go"), "").unwrap();
    let response = |m: &Value| m["id"] == json!(id) && m["method"].is_null();
    acp.wait_for("the prompt's response", 30, response);
    let r = acp.log.iter().find(|m| response(m)).unwrap();
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert_eq!(std::fs::read_to_string(cwd.join("hello.txt")).unwrap(), "hi\n");
    let ups = acp.updates();
    let call = ups.iter().find(|u| kind_of(u) == "tool_call" && u["toolCallId"] == "t1").unwrap();
    assert_eq!((call["kind"].as_str(), call["name"].as_str()), (Some("edit"), Some("write")));
    assert_eq!(call["locations"][0]["path"], json!(cwd.join("hello.txt")));
    let done = ups
        .iter()
        .find(|u| kind_of(u) == "tool_call_update" && u["toolCallId"] == "t1" && u["status"] == "completed")
        .unwrap();
    let diff = &done["content"][0];
    assert_eq!(
        (diff["type"].as_str(), diff["newText"].as_str(), diff["oldText"].is_null()),
        (Some("diff"), Some("hi\n"), true),
        "{done}"
    );
    assert_eq!(diff["path"], json!(cwd.join("hello.txt")));
    // The command's output shows up while it runs, before it ends.
    let running: Vec<String> = ups
        .iter()
        .filter(|u| kind_of(u) == "tool_call_update" && u["toolCallId"] == "t2" && u["status"] == "in_progress")
        .map(|u| call_text(u))
        .collect();
    assert!(running.iter().any(|t| t.contains("one") && !t.contains("two")), "{running:?}");
    let end = ups
        .iter()
        .find(|u| kind_of(u) == "tool_call_update" && u["toolCallId"] == "t2" && u["status"] == "completed")
        .unwrap();
    assert!(call_text(end).contains("one\ntwo"), "{end}");
    assert_eq!(end["rawOutput"]["exitCode"], 0, "{end}");
}

#[test]
fn slash_commands_run_without_the_model_and_modes_switch() {
    let (mut acp, cwd, seen) = setup(vec![text("unused")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    for command in ["/context limit max", "/context limit reset", "/context limit invalid"] {
        let r = acp.prompt(&sid, command);
        assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    }
    let r = acp.prompt(&sid, "/rename Smoke test");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    acp.wait_for("the new title", 10, |m| {
        m["params"]["update"]["sessionUpdate"] == "session_info_update"
            && m["params"]["update"]["title"] == "Smoke test"
    });
    let r = acp.prompt(&sid, "/skill:nope");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert!(acp.updates().iter().any(|u| kind_of(u) == "agent_message_chunk"
        && u["content"]["text"].as_str().unwrap().contains("unknown skill nope")));
    // Plan mode is a mode, reachable both ways.
    let r = acp.call("session/set_mode", json!({"sessionId": sid, "modeId": "plan"}));
    assert_eq!(r["result"], json!({}), "{r}");
    acp.wait_for("the mode update", 10, |m| {
        m["params"]["update"]["sessionUpdate"] == "current_mode_update"
            && m["params"]["update"]["currentModeId"] == "plan"
    });
    let r = acp.call("session/set_config_option", json!({"sessionId": sid, "configId": "mode", "value": "default"}));
    let mode = r["result"]["configOptions"].as_array().unwrap().iter().find(|o| o["id"] == "mode").unwrap().clone();
    assert_eq!(mode["currentValue"], "default", "{r}");
    let r = acp.call("session/set_mode", json!({"sessionId": sid, "modeId": "bogus"}));
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(seen.lock().unwrap().is_empty(), "none of that reached the model");
}

#[test]
fn a_prompt_template_reaches_the_model_expanded_and_the_session_records_the_command() {
    let (base, seen) = serve(vec![text("hi Bob")]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    std::fs::create_dir_all(cwd.join(".agents/commands")).unwrap();
    std::fs::write(cwd.join(".agents/commands/greet.md"), "Say hi to $1 politely").unwrap();
    let mut acp = Acp::start(&home, &cwd);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.prompt(&sid, "/greet Bob");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    let sent = seen.lock().unwrap()[0].clone();
    assert!(sent.contains("Say hi to Bob politely") && !sent.contains("/greet"), "{sent}");
    let path = session_file(&home, &sid).expect("the session file");
    let end = Instant::now() + Duration::from_secs(10);
    let user = loop {
        let text = std::fs::read_to_string(&path).unwrap();
        let found =
            text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["message"]["role"] == "user");
        if let Some(u) = found {
            break u;
        }
        assert!(Instant::now() < end, "no user message in {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(user["message"]["command"], "/greet Bob", "{user}");
}

#[test]
fn a_plan_is_approved_through_a_permission_request() {
    let (mut acp, cwd, _) = setup(vec![
        tool_use("w1", "write", json!({"path": "local://demo-plan.md", "content": "# Demo plan\n"})),
        tool_use("p1", "propose_plan", json!({"slug": "demo", "title": "Demo"})),
        text("parked"),
    ]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.call("session/set_mode", json!({"sessionId": sid, "modeId": "plan"}));
    assert_eq!(r["result"], json!({}), "{r}");
    let mut asked: Vec<Value> = Vec::new();
    let r = acp.prompt_with(&sid, "plan it", &mut |method, params| {
        assert_eq!(method, "session/request_permission");
        asked.push(params.clone());
        json!({"outcome": {"outcome": "selected", "optionId": "park"}})
    });
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert_eq!(asked.len(), 1);
    let ids: Vec<&str> =
        asked[0]["options"].as_array().unwrap().iter().map(|o| o["optionId"].as_str().unwrap()).collect();
    assert_eq!(ids, ["keep", "execute", "compact", "park", "refine"]);
    assert_eq!(
        (asked[0]["toolCall"]["kind"].as_str(), asked[0]["toolCall"]["toolCallId"].as_str()),
        (Some("switch_mode"), Some("p1"))
    );
    assert!(asked[0]["toolCall"]["content"][0]["content"]["text"].as_str().unwrap().contains("# Demo plan"));
    // Parking ends plan mode.
    acp.wait_for("the default mode again", 10, |m| {
        m["params"]["update"]["sessionUpdate"] == "current_mode_update"
            && m["params"]["update"]["currentModeId"] == "default"
    });
}

#[test]
fn a_model_entered_plan_mode_is_approved_by_the_client_and_reported_as_a_mode() {
    let enter_call = tool_use("e1", "enter_mode", json!({"mode": "plan", "reason": "big change"}));
    let (mut acp, cwd, seen) = setup(vec![enter_call, text("ok")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let mut asked: Vec<Value> = Vec::new();
    let r = acp.prompt_with(&sid, "plan it", &mut |method, params| {
        assert_eq!(method, "session/request_permission");
        asked.push(params.clone());
        json!({"outcome": {"outcome": "selected", "optionId": "once"}})
    });
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["toolCall"]["title"], "enter_mode: switch to plan mode");
    let ids: Vec<&str> =
        asked[0]["options"].as_array().unwrap().iter().map(|o| o["optionId"].as_str().unwrap()).collect();
    assert_eq!(ids, ["once", "deny"], "no standing grant");
    acp.wait_for("plan mode", 10, |m| {
        m["params"]["update"]["sessionUpdate"] == "current_mode_update"
            && m["params"]["update"]["currentModeId"] == "plan"
    });
    let first = seen.lock().unwrap()[0].clone();
    // The request that carries the tool's result is the turn's second; a title request may sit between.
    let second = seen.lock().unwrap().iter().find(|b| b.contains("Plan mode is on. Follow")).cloned().unwrap();
    // Tool definitions, by their descriptions: the second request's history names `enter_mode` too.
    let (enter, propose) = ("Ask to switch this session to a mode", "Submit the finished plan");
    assert!(first.contains(enter) && !first.contains(propose));
    assert!(second.contains(propose) && !second.contains(enter));
}

#[test]
fn ask_is_offered_only_to_a_client_that_takes_forms() {
    let (mut acp, cwd, seen) = setup(vec![text("fine")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    acp.prompt(&sid, "hi");
    let first = seen.lock().unwrap()[0].clone();
    assert!(!first.contains("\"name\":\"ask\""), "no form support, no ask tool");
    assert!(first.contains("\"name\":\"read\""), "other tools stay");

    let q = json!({"questions": [{"id": "pick", "question": "Which?", "options": [{"label": "A"}, {"label": "B"}]}]});
    let (mut acp, cwd, seen) = setup(vec![tool_use("a1", "ask", q), text("thanks")]);
    acp.init(json!({"elicitation": {"form": {}}}));
    let (sid, _) = acp.new_session(&cwd);
    let mut forms: Vec<Value> = Vec::new();
    let r = acp.prompt_with(&sid, "ask me", &mut |method, params| {
        assert_eq!(method, "elicitation/create");
        forms.push(params.clone());
        json!({"action": "accept", "content": {"q0": "B"}})
    });
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert_eq!(forms.len(), 1);
    assert_eq!(forms[0]["mode"], "form");
    assert_eq!(forms[0]["requestedSchema"]["properties"]["q0"]["oneOf"][1]["const"], "B");
    let second = seen.lock().unwrap()[1].clone();
    assert!(second.contains("pick: B"), "the answer reaches the model: {second}");
    assert!(seen.lock().unwrap()[0].contains("\"name\":\"ask\""));
}

#[test]
fn a_background_job_is_a_tool_call_until_it_ends() {
    let (mut acp, cwd, _) = setup(vec![
        tool_use(
            "b1",
            "bash",
            json!({"command": "echo job-out; while [ ! -e go ]; do sleep 0.05; done", "async": true, "timeout": 60}),
        ),
        text("started"),
        text("noted"),
    ]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.prompt(&sid, "run it in the background");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    acp.wait_for("the running job", 20, |m| {
        let u = &m["params"]["update"];
        u["sessionUpdate"] == "tool_call" && u["toolCallId"].as_str().is_some_and(|id| id.starts_with("job:"))
    });
    std::fs::write(cwd.join("go"), "").unwrap();
    acp.wait_for("the job finishing", 20, |m| {
        let u = &m["params"]["update"];
        u["sessionUpdate"] == "tool_call_update"
            && u["toolCallId"].as_str().is_some_and(|i| i.starts_with("job:"))
            && u["status"] == "completed"
    });
    let ups = acp.updates();
    let start = ups
        .iter()
        .find(|u| kind_of(u) == "tool_call" && u["toolCallId"].as_str().is_some_and(|i| i.starts_with("job:")))
        .unwrap();
    assert_eq!((start["kind"].as_str(), start["status"].as_str()), (Some("execute"), Some("in_progress")));
}

#[test]
fn a_notice_reaches_a_client_without_notice_support_as_part_of_the_reply() {
    let retry = Reply::new(429, "slow down").header("retry-after-ms", "20");
    let (mut acp, cwd, _) = setup(vec![retry, text("after the wait")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.prompt(&sid, "hi");
    assert_eq!(r["result"]["stopReason"], "end_turn", "{r}");
    assert!(
        acp.updates()
            .iter()
            .any(|u| kind_of(u) == "agent_message_chunk"
                && u["content"]["text"].as_str().unwrap().contains("retrying in")),
        "{:#?}",
        acp.updates()
    );

    let retry = Reply::new(429, "slow down").header("retry-after-ms", "20");
    let (mut acp, cwd, _) = setup(vec![retry, text("after the wait")]);
    acp.init(json!({"session": {"notices": {}}}));
    let (sid, _) = acp.new_session(&cwd);
    acp.prompt(&sid, "hi");
    let ups = acp.updates();
    let n = ups.iter().find(|u| kind_of(u) == "notice").expect("a notice update");
    assert_eq!(n["severity"], "warning");
    assert!(!ups.iter().any(|u| kind_of(u) == "agent_message_chunk" && u["content"]["text"].as_str().unwrap().contains("retrying")));
}

#[test]
fn a_deleted_session_leaves_the_list() {
    let (mut acp, cwd, _) = setup(vec![text("unused")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let listed = |acp: &mut Acp| -> Vec<String> {
        let r = acp.call("session/list", json!({"cwd": cwd.path()}));
        r["result"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["sessionId"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(listed(&mut acp).contains(&sid));
    let r = acp.call("session/delete", json!({"sessionId": sid}));
    assert_eq!(r["result"], json!({}), "{r}");
    assert!(!listed(&mut acp).contains(&sid));
    let r = acp.call("session/delete", json!({"sessionId": sid}));
    assert_eq!(r["result"], json!({}), "a session that is gone is deleted already: {r}");
}

#[test]
fn a_session_in_use_is_not_deleted() {
    let (base, _) = serve(vec![text("unused")]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let mut acp = Acp::start(&home, &cwd);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let r = acp.call("session/close", json!({"sessionId": sid}));
    assert_eq!(r["result"], json!({}), "{r}");
    let path = session_file(&home, &sid).expect("the session file");
    // Wait for the closed agent to let go, then hold the lock as another process would.
    let held = std::fs::File::open(&path).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while held.try_lock().is_err() {
        assert!(Instant::now() < end, "the closed session never let go of its lock");
        std::thread::sleep(Duration::from_millis(20));
    }
    let r = acp.call("session/delete", json!({"sessionId": sid}));
    assert_eq!(
        (r["error"]["code"].as_i64(), r["error"]["message"].as_str()),
        (Some(-32600), Some("session is in use")),
        "{r}"
    );
    assert!(path.exists(), "the session file is kept");
}

/// The session file of `sid` under `dir`, found by its id.
fn session_file(dir: &Path, sid: &str) -> Option<PathBuf> {
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        if p.is_dir() {
            if let Some(f) = session_file(&p, sid) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&format!("_{sid}.jsonl"))) {
            return Some(p);
        }
    }
    None
}

#[test]
fn initialize_negotiates_the_protocol_version() {
    let (mut acp, _, _) = setup(vec![]);
    // Requests before initialize are rejected with -32600.
    let r = acp.call("session/list", json!({}));
    assert_eq!(r["error"]["code"], -32600, "pre-init must be -32600: {r}");
    let r = acp.call("initialize", json!({"clientCapabilities": {}}));
    assert_eq!(r["error"]["code"], -32602, "a version is required: {r}");
    let r = acp.call("initialize", json!({"protocolVersion": "1"}));
    assert_eq!(r["error"]["code"], -32602, "a version must be a number: {r}");
    let r = acp.call("initialize", json!({"protocolVersion": 1, "clientCapabilities": {}}));
    assert_eq!(r["result"]["protocolVersion"], 1, "{r}");
    assert!(r["result"]["agentCapabilities"]["loadSession"].as_bool() == Some(true), "{r}");

    // A fresh connection requesting v2 reaches the v2 handler.
    let (mut acp2, _, _) = setup(vec![]);
    let res = acp2.init_v2(json!({}));
    assert_eq!(res["info"]["name"], "mu", "{res}");
    assert!(res["capabilities"]["session"]["prompt"]["image"].is_object(), "{res}");
    assert!(res["capabilities"]["session"]["mcp"]["stdio"].is_object(), "{res}");
    assert!(res["capabilities"]["session"]["mcp"]["http"].is_object(), "{res}");
    assert!(res["capabilities"]["session"]["systemPrompt"].is_object(), "{res}");
    // v1-only methods are not found on a v2 connection.
    let r = acp2.call("session/load", json!({"sessionId": "nope", "cwd": "/tmp", "mcpServers": []}));
    assert_eq!(r["error"]["code"], -32601, "session/load removed in v2: {r}");
    let r = acp2.call("session/set_mode", json!({"sessionId": "nope", "modeId": "plan"}));
    assert_eq!(r["error"]["code"], -32601, "session/set_mode removed in v2: {r}");
    // Unknown session in v2 returns -32002 with data.sessionId.
    let r = acp2.call("session/close", json!({"sessionId": "missing-id"}));
    assert_eq!(r["error"]["code"], -32002, "{r}");
    assert_eq!(r["error"]["data"]["sessionId"], "missing-id", "{r}");

    // A newer requested version (with unparsable newer params) selects v2.
    let (mut acp3, _, _) = setup(vec![]);
    let r = acp3.call(
        "initialize",
        json!({
            "protocolVersion": 99,
            "capabilities": {"futureFeature": {"weird": [1, 2, 3]}},
        }),
    );
    assert_eq!(r["result"]["protocolVersion"], 2, "newer version selects v2: {r}");
}

#[test]
fn session_list_rejects_a_relative_cwd_and_a_bad_cursor() {
    let (mut acp, _, _) = setup(vec![]);
    acp.init(json!({}));
    let r = acp.call("session/list", json!({"cwd": "relative/dir"}));
    assert_eq!(
        (r["error"]["code"].as_i64(), r["error"]["message"].as_str()),
        (Some(-32602), Some("cwd must be an absolute path")),
        "{r}"
    );
    let r = acp.call("session/list", json!({"cursor": "soon"}));
    assert_eq!(
        (r["error"]["code"].as_i64(), r["error"]["message"].as_str()),
        (Some(-32602), Some("invalid cursor")),
        "{r}"
    );
}

#[test]
fn v2_prompt_lifecycle_and_holding_queue() {
    // First turn calls a tool (giving time for a second prompt to arrive while running), then finishes;
    // second prompt is held until the first reaches idle, then inserted in order.
    let (mut acp, cwd, _) = setup(vec![
        tool_use("c1", "bash", json!({"command": "sleep 0.3 && echo first"})),
        text("reply one"),
        text("reply two"),
    ]);
    acp.init_v2(json!({}));
    let (sid, res) = acp.new_session(&cwd);
    assert!(res.get("modes").is_none(), "v2 omits modes: {res}");
    assert!(res["configOptions"].as_array().is_some_and(|a| a.iter().any(|c| c["configId"] == "mode")), "{res}");
    assert!(res["availableCommands"].as_array().is_some_and(|a| !a.is_empty()), "{res}");

    let p1 = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "one"}]}));
    let m1 = p1["result"]["messageId"].as_str().expect("messageId on prompt 1").to_string();

    // A held local command must not strand the model prompt behind it.
    let limit = acp.send_req(
        "session/prompt",
        json!({"sessionId": sid, "prompt": [{"type": "text", "text": "/context limit max"}]}),
    );
    let p2_id = acp.send_req("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "two"}]}));

    let idle1 = acp.wait_v2_idle(&sid, 0, &mut nothing);
    assert_eq!(idle1["stopReason"], "end_turn", "{idle1}");
    assert_eq!(idle1["background"], json!([]), "{idle1}");

    assert!(acp.wait_response(limit, &mut nothing)["result"]["messageId"].is_string());
    let p2 = acp.wait_response(p2_id, &mut nothing);
    let m2 = p2["result"]["messageId"].as_str().expect("messageId on held prompt 2").to_string();
    assert_ne!(m1, m2);

    let idle2 = acp.wait_v2_idle(&sid, 2, &mut nothing);
    assert_eq!(idle2["stopReason"], "end_turn", "{idle2}");

    let updates = acp.updates();
    // The prompts carry the exact messageId returned by session/prompt.
    assert!(updates.iter().any(|u| kind_of(u) == "user_message" && u["messageId"] == m1));
    assert!(updates.iter().any(|u| kind_of(u) == "user_message" && u["messageId"] == m2));
    // Every agent_message_chunk carries a non-empty messageId.
    let chunks: Vec<&Value> = updates.iter().copied().filter(|u| kind_of(u) == "agent_message_chunk").collect();
    assert!(!chunks.is_empty());
    for c in &chunks {
        assert!(c["messageId"].as_str().is_some_and(|s| !s.is_empty()), "missing messageId: {c}");
    }
    let reply: String = chunks.iter().filter_map(|u| u["content"]["text"].as_str()).collect();
    assert!(reply.contains("reply one") && reply.contains("reply two"), "reply: {reply}");
}

#[test]
fn v1_rejects_second_prompt_while_running() {
    let (mut acp, cwd, _) =
        setup(vec![tool_use("c1", "bash", json!({"command": "sleep 0.3 && echo ok"})), text("done")]);
    acp.init(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let p1 = acp.send_req("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "one"}]}));
    let p2 = acp.send_req("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "two"}]}));
    let r2 = acp.wait_response(p2, &mut nothing);
    assert_eq!(r2["error"]["code"], -32600, "v1 rejects overlapping prompt: {r2}");
    let r1 = acp.wait_response(p1, &mut nothing);
    assert_eq!(r1["result"]["stopReason"], "end_turn", "{r1}");
}

#[test]
fn v2_cancel_cancels_held_prompts_and_pending_permission_requests() {
    let (mut acp, cwd, _) = setup(vec![
        tool_use("w1", "write", json!({"path": "local://demo-plan.md", "content": "# Demo plan\n"})),
        tool_use("p1", "propose_plan", json!({"slug": "demo", "title": "Demo"})),
        text("after"),
    ]);
    acp.init_v2(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let cfg = acp.call(
        "session/set_config_option",
        json!({"sessionId": sid, "configId": "mode", "type": "id", "value": "plan"}),
    );
    assert!(cfg["result"]["configOptions"].is_array(), "{cfg}");

    let p1 = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "plan it"}]}));
    assert!(p1["result"]["messageId"].is_string(), "{p1}");

    // Wait for the agent's session/request_permission WITHOUT answering it.
    let end = Instant::now() + Duration::from_secs(15);
    let perm_id = loop {
        assert!(Instant::now() < end, "never saw permission request; log: {:#?}", acp.log);
        let m = acp.rx.recv_timeout(Duration::from_millis(200));
        if let Ok(m) = m {
            acp.log.push(m.clone());
            if m["method"] == "session/request_permission" {
                assert!(m["params"]["title"].as_str().is_some_and(|t| !t.is_empty()), "{m}");
                assert!(m["params"]["subject"]["toolCall"].is_object(), "{m}");
                break m["id"].clone();
            }
        }
    };
    acp.wait_for("requires_action state_update", 5, |m| {
        m["method"] == "session/update"
            && m["params"]["update"]["sessionUpdate"] == "state_update"
            && m["params"]["update"]["state"] == "requires_action"
    });

    // Queue a second prompt while waiting on permission, then cancel the session.
    let held_id =
        acp.send_req("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "held"}]}));
    acp.notify("session/cancel", json!({"sessionId": sid}));

    let held_resp = acp.wait_response(held_id, &mut nothing);
    assert_eq!(held_resp["error"]["code"], -32800, "held prompt must be -32800 on cancel: {held_resp}");

    // The agent must have sent $/cancel_request for the pending permission request.
    acp.wait_for("$/cancel_request", 10, |m| m["method"] == "$/cancel_request" && m["params"]["requestId"] == perm_id);

    // Close the session and verify subsequent requests get -32002.
    let closed = acp.call("session/close", json!({"sessionId": sid}));
    assert!(closed.get("result").is_some(), "{closed}");
    let after_close = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "x"}]}));
    assert_eq!(after_close["error"]["code"], -32002, "{after_close}");
    assert_eq!(after_close["error"]["data"]["sessionId"], sid, "{after_close}");
}

#[test]
fn v2_failed_turn_reports_error_stop_reason() {
    let (mut acp, cwd, _) = setup(vec![Reply::new(401, r#"{"error":{"message":"bad key"}}"#)]);
    acp.init_v2(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let p = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "hi"}]}));
    assert!(p["result"]["messageId"].is_string(), "prompt accepted before turn fails: {p}");
    let idle = acp.wait_v2_idle(&sid, 0, &mut nothing);
    assert_eq!(idle["stopReason"], "error", "{idle}");
    assert_eq!(idle["error"]["code"], -32603, "{idle}");
}

#[test]
fn v2_tool_calls_diffs_display_terminals_and_plans() {
    let (mut acp, cwd, _) = setup(vec![
        tool_use("w1", "write", json!({"path": "hello.txt", "content": "line 1\nline 2\n"})),
        tool_use("b1", "bash", json!({"command": "echo term-out-123"})),
        tool_use("t1", "todo", json!({"op": "init", "items": ["Do it"]})),
        tool_use("t2", "todo", json!({"op": "rm"})),
        text("all done"),
    ]);
    acp.init_v2(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let _ = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]}));
    let idle = acp.wait_v2_idle(&sid, 0, &mut nothing);
    assert_eq!(idle["stopReason"], "end_turn", "{idle}");

    let updates = acp.updates();
    // v2 drops `tool_call` completely.
    assert!(!updates.iter().any(|u| kind_of(u) == "tool_call"), "v2 must not emit tool_call");

    // Write tool emits v2 diff with changes + git_patch.
    let write_end = updates
        .iter()
        .find(|u| kind_of(u) == "tool_call_update" && u["toolCallId"] == "w1" && u["status"] == "completed")
        .expect("write completed update");
    let diff =
        write_end["content"].as_array().and_then(|a| a.iter().find(|c| c["type"] == "diff")).expect("v2 diff content");
    assert_eq!(diff["changes"][0]["operation"], "add", "{diff}");
    assert_eq!(diff["patch"]["format"], "git_patch", "{diff}");
    assert!(diff["patch"]["text"].as_str().unwrap_or("").contains("+line 1"), "{diff}");

    // Bash tool emits display terminal updates + base64 output chunk + exit status.
    let term_id = "term:b1";
    assert!(
        updates
            .iter()
            .any(|u| kind_of(u) == "terminal_update" && u["terminalId"] == term_id && u["command"].is_string()),
        "terminal_update on start: {updates:#?}"
    );
    let bash_start = updates
        .iter()
        .find(|u| kind_of(u) == "tool_call_update" && u["toolCallId"] == "b1" && u["status"] == "in_progress")
        .expect("bash start update");
    assert_eq!(bash_start["content"][0]["type"], "terminal", "{bash_start}");
    assert_eq!(bash_start["content"][0]["terminalId"], term_id, "{bash_start}");
    assert!(
        updates
            .iter()
            .any(|u| kind_of(u) == "terminal_update" && u["terminalId"] == term_id && u["exitStatus"]["exitCode"] == 0),
        "terminal_update with exitCode 0: {updates:#?}"
    );

    // Todo tool emits plan_update then plan_removed with matching planId.
    let plan_up = updates.iter().find(|u| kind_of(u) == "plan_update").expect("plan_update");
    let plan_id = plan_up["plan"]["planId"].as_str().expect("planId");
    let plan_rm = updates.iter().find(|u| kind_of(u) == "plan_removed").expect("plan_removed");
    assert_eq!(plan_rm["planId"], plan_id, "{plan_rm}");
}

#[test]
fn v2_resume_replays_history_and_sends_state_update_before_response() {
    let (mut acp, cwd, _) = setup(vec![text("remembered reply")]);
    acp.init_v2(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let _ = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "remember me"}]}));
    let _ = acp.wait_v2_idle(&sid, 0, &mut nothing);
    let _ = acp.call("session/close", json!({"sessionId": sid}));

    let before = acp.log.len();
    let res = acp.call("session/resume", json!({"sessionId": sid, "cwd": *cwd, "replayFrom": {"type": "start"}}));
    assert!(res["result"]["configOptions"].is_array(), "{res}");
    assert!(res["result"]["availableCommands"].is_array(), "{res}");

    let slice = &acp.log[before..];
    let resp_idx = slice.iter().position(|m| m.get("result").is_some()).expect("resume response");
    let replay_done_idx = slice
        .iter()
        .position(|m| m["params"]["update"]["sessionUpdate"] == "replay_complete")
        .expect("replay_complete");
    let state_idx = slice
        .iter()
        .position(|m| {
            m["params"]["update"]["sessionUpdate"] == "state_update" && m["params"]["update"]["state"] == "idle"
        })
        .expect("state_update before resume response");
    assert!(replay_done_idx < resp_idx, "replay_complete must precede resume response");
    assert!(state_idx < resp_idx, "state_update must precede resume response");
    assert!(
        slice[..replay_done_idx].iter().any(|m| {
            m["params"]["update"]["sessionUpdate"] == "user_message_chunk"
                && m["params"]["update"]["messageId"].is_string()
        }),
        "replayed user_message_chunk with messageId"
    );
}

#[test]
fn v2_background_job_appears_in_state_update_and_cancels() {
    let (mut acp, cwd, _) =
        setup(vec![tool_use("b1", "bash", json!({"command": "sleep 30", "async": true})), text("started bg job")]);
    acp.init_v2(json!({}));
    let (sid, _) = acp.new_session(&cwd);
    let _ = acp.call("session/prompt", json!({"sessionId": sid, "prompt": [{"type": "text", "text": "run bg"}]}));
    let idle = acp.wait_v2_idle(&sid, 0, &mut nothing);
    assert_eq!(idle["stopReason"], "end_turn", "{idle}");

    // Wait for a state_update listing the background terminal.
    acp.wait_for("background terminal in state_update", 10, |m| {
        m["method"] == "session/update"
            && m["params"]["update"]["sessionUpdate"] == "state_update"
            && m["params"]["update"]["background"].as_array().is_some_and(|a| !a.is_empty())
    });
    let term_id = acp
        .updates()
        .iter()
        .rev()
        .find_map(|u| {
            (kind_of(u) == "state_update")
                .then(|| u["background"].as_array())
                .flatten()?
                .iter()
                .find(|b| b["type"] == "terminal")
                .and_then(|b| b["terminalId"].as_str())
                .map(String::from)
        })
        .expect("background terminalId");

    // Cancel an unknown terminal -> -32602; unknown session -> -32002.
    let bad_term = acp.call("terminal/cancel", json!({"sessionId": sid, "terminalId": "nope"}));
    assert_eq!(bad_term["error"]["code"], -32602, "{bad_term}");
    let bad_sess = acp.call("terminal/cancel", json!({"sessionId": "nope", "terminalId": term_id}));
    assert_eq!(bad_sess["error"]["code"], -32002, "{bad_sess}");

    // Cancel the live background terminal -> succeeds.
    let ok = acp.call("terminal/cancel", json!({"sessionId": sid, "terminalId": term_id}));
    assert!(ok.get("result").is_some(), "{ok}");
    let _ = acp.call("session/close", json!({"sessionId": sid}));
}

#[test]
fn system_prompt_and_mcp_servers_work_in_v2() {
    // Test systemPrompt append and override, plus rejecting unsupported MCP transport.
    let (mut acp, cwd, seen) = setup(vec![text("ok append"), text("ok override")]);
    acp.init_v2(json!({}));

    let r_bad = acp.call("session/new", json!({"cwd": *cwd, "mcpServers": [{"type": "bogus", "name": "x"}]}));
    assert_eq!(r_bad["error"]["code"], -32602, "unsupported MCP transport must be -32602: {r_bad}");

    let r1 = acp.call(
        "session/new",
        json!({
            "cwd": *cwd,
            "systemPrompt": {"mode": "append", "content": [{"type": "text", "text": "APPEND_MARKER_XYZ"}]}
        }),
    );
    let sid1 = r1["result"]["sessionId"].as_str().expect("sid1").to_string();
    let _ = acp.call("session/prompt", json!({"sessionId": sid1, "prompt": [{"type": "text", "text": "hi"}]}));
    let _ = acp.wait_v2_idle(&sid1, 0, &mut nothing);

    let r2 = acp.call(
        "session/new",
        json!({
            "cwd": *cwd,
            "systemPrompt": {"mode": "override", "content": [{"type": "text", "text": "OVERRIDE_ONLY_XYZ"}]}
        }),
    );
    let sid2 = r2["result"]["sessionId"].as_str().expect("sid2").to_string();
    let _ = acp.call("session/prompt", json!({"sessionId": sid2, "prompt": [{"type": "text", "text": "hi"}]}));
    let _ = acp.wait_v2_idle(&sid2, 0, &mut nothing);

    let reqs = seen.lock().unwrap();
    assert!(reqs.len() >= 2, "expected 2 provider requests, got {}", reqs.len());
    fn body(s: &str) -> &str {
        s.split_once("\r\n\r\n").map_or(s, |(_, b)| b)
    }
    let req1: Value = serde_json::from_str(body(&reqs[0])).unwrap();
    let req2: Value = serde_json::from_str(body(&reqs[1])).unwrap();
    let sys1 = req1["system"].to_string();
    let sys2 = req2["system"].to_string();
    assert!(sys1.contains("APPEND_MARKER_XYZ"), "append marker missing: {sys1}");
    assert!(sys1.len() > "APPEND_MARKER_XYZ".len() + 100, "append should keep base prompt: {sys1}");
    assert!(sys2.contains("OVERRIDE_ONLY_XYZ"), "override marker missing: {sys2}");
    assert!(!sys2.contains("# Rules") && sys2.len() < 200, "override should replace base prompt: {sys2}");
    drop(reqs);

    // A valid stdio MCP server passed via `mcpServers` starts and exposes its tools to the model.
    let script = cwd.join("fake-mcp.sh");
    std::fs::write(
        &script,
        r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -En 's/.*"id":("[0-9]*"|[0-9]*).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"ping_acp","description":"Ping from ACP MCP","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
done
"#,
    )
    .unwrap();
    let (mut acp_mcp, _, seen_mcp) = setup(vec![text("saw mcp")]);
    acp_mcp.init_v2(json!({}));
    let r_mcp = acp_mcp.call(
        "session/new",
        json!({
            "cwd": *cwd,
            "mcpServers": [{"type": "stdio", "name": "demo", "command": "/bin/sh", "args": [script], "env": []}]
        }),
    );
    let sid_mcp = r_mcp["result"]["sessionId"].as_str().unwrap_or_else(|| panic!("sid_mcp: {r_mcp}")).to_string();
    let _ = acp_mcp.call("session/prompt", json!({"sessionId": sid_mcp, "prompt": [{"type": "text", "text": "hi"}]}));
    let _ = acp_mcp.wait_v2_idle(&sid_mcp, 0, &mut nothing);
    let mcp_req = seen_mcp.lock().unwrap()[0].clone();
    assert!(mcp_req.contains("ping_acp"), "stdio MCP tool should reach the model; updates={:#?}", acp_mcp.updates());
}
