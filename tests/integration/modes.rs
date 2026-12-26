//! Smoke tests of each front-end mode: the real binary, a private `MU_HOME` and cwd, no omp, and
//! an Anthropic API served by a local fake. Nothing here touches the network or the real `~/.mu`.
use mu_testutil::{Reply, block_on, fake_server};
use serde_json::json;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;

const MODEL: &str = "anthropic/claude-sonnet-5-5";

const ANSWER: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\"}}\n\n\
    event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
    event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello from the fake\"}}\n\n\
    event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
    event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"input_tokens\":10,\"output_tokens\":2}}\n\n\
    event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

/// Serves `replies` in order from a background thread (the fake's task needs a live runtime).
/// Returns its base URL.
fn serve(replies: Vec<Reply>) -> String {
    serve_recording(replies).0
}

fn serve_recording(replies: Vec<Reply>) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        block_on(async move {
            tx.send(fake_server(replies).await).unwrap();
            std::future::pending::<()>().await;
        })
    });
    rx.recv().unwrap()
}

fn sse(body: &str) -> Reply {
    Reply::new(200, body).header("content-type", "text/event-stream")
}

/// A `MU_HOME` (also `HOME`) whose key store holds an Anthropic key that points at `base`.
fn home_with_key(base: &str) -> mu_testutil::TempDir {
    let home = mu_testutil::tmp();
    let store = json!({"version": 1, "providers": {"anthropic": {"key": "sk-test-key", "baseUrl": base}}});
    std::fs::write(home.join("auth.json"), store.to_string()).unwrap();
    std::fs::create_dir_all(home.join("empty-bin")).unwrap();
    home
}

/// The binary with a private home and cwd, and an empty `PATH` so no host program is found.
fn mu(home: &Path, cwd: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mu"));
    c.current_dir(cwd)
        .env("MU_TEST_HOME", home)
        .env("MU_HOME", home)
        .env("HOME", home)
        .env("PATH", home.join("empty-bin"))
        .env_remove("MU_PROFILE")
        .env_remove("OMP_PROFILE")
        .env_remove("MU_GATEWAY_URL")
        .env_remove("MU_THEME")
        .env_remove("ANTHROPIC_API_KEY");
    c
}

fn run_with_stdin(c: &mut Command, stdin: &str) -> Output {
    let dir = mu_testutil::tmp();
    let path = dir.join("stdin");
    std::fs::write(&path, stdin).unwrap();
    c.stdin(Stdio::from(std::fs::File::open(path).unwrap())).output().unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn print_mode_prints_the_final_answer_and_exits_zero() {
    let home = home_with_key(&serve(vec![sse(ANSWER)]));
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "hello", "--model", MODEL]).output().unwrap();
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "hello from the fake\n");
}

#[test]
fn render_system_matches_the_first_print_request_without_sending_or_saving_it() {
    let (base, seen) = serve_recording(vec![sse(ANSWER)]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    std::fs::write(cwd.join("AGENTS.md"), "fresh session instructions\n").unwrap();
    let server = r#"while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%[!0-9]*}
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"instructions":"MCP instructions from discovery"}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo input","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
 done"#;
    let script = home.join("server.sh");
    std::fs::write(&script, server).unwrap();
    let config = json!({"mcpServers": {"witness": {"command": "/bin/sh", "args": [script], "timeout": 5000}}});
    std::fs::write(home.join("mcp.json"), config.to_string()).unwrap();
    let rendered = mu(&home, &cwd).args(["render-system", "-p", "--model", MODEL]).output().unwrap();
    assert!(rendered.status.success(), "{}", stderr(&rendered));
    assert!(seen.lock().unwrap().is_empty());
    assert!(!home.join("sessions").exists());
    assert!(stdout(&rendered).contains("fresh session instructions"));
    assert!(stdout(&rendered).contains("MCP instructions from discovery"), "{}", stderr(&rendered));
    let tool = mu(&home, &cwd)
        .args(["render-system", "-p", "--model", MODEL, "--tool", "mcp__witness_echo"])
        .output()
        .unwrap();
    assert!(tool.status.success(), "{}", stderr(&tool));
    assert!(stdout(&tool).contains("Echo input"));

    let live = mu(&home, &cwd).args(["-p", "hello", "--model", MODEL]).output().unwrap();
    assert!(live.status.success(), "{}", stderr(&live));
    let requests = seen.lock().unwrap();
    let (_, body) = requests[0].split_once("\r\n\r\n").unwrap();
    let sent: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(sent["system"][0]["text"], stdout(&rendered));
}

#[test]
fn render_system_shows_all_or_named_active_tools() {
    let home = mu_testutil::tmp();
    let cwd = mu_testutil::tmp();
    let render = |args: &[&str]| mu(&home, &cwd).arg("render-system").args(args).output().unwrap();
    let all = render(&["--tool-prompts"]);
    assert!(all.status.success(), "{}", stderr(&all));
    for tool in ["read", "bash", "ask", "archive", "wait"] {
        assert!(stdout(&all).contains(&format!("# Tool: {tool}\n")));
    }
    let some = render(&["--tool", "read", "--tool", "bash"]);
    assert!(some.status.success(), "{}", stderr(&some));
    let some = stdout(&some);
    let headings: Vec<_> = some.lines().filter(|s| s.starts_with("# Tool:")).collect();
    assert_eq!(headings.len(), 2);
    assert!(headings.contains(&"# Tool: read") && headings.contains(&"# Tool: bash"));
    assert!(some.contains("\"properties\":"));

    let print = render(&["--headless", "--model", "example/model", "--tool-prompts"]);
    assert!(print.status.success(), "{}", stderr(&print));
    for tool in ["ask", "archive", "wait"] {
        assert!(!stdout(&print).contains(&format!("# Tool: {tool}\n")));
    }
    let missing = render(&["--tool", "read", "--tool", "does_not_exist"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
    assert!(stderr(&missing).contains("no tool named does_not_exist"));
}

#[test]
fn render_system_expands_the_template_and_respects_context_exclusions() {
    let home = mu_testutil::tmp();
    let cwd = mu_testutil::tmp();
    std::fs::create_dir_all(cwd.join(".omp/skills/witness")).unwrap();
    std::fs::write(cwd.join(".omp/skills/witness/SKILL.md"), "---\ndescription: example skill\n---\nbody").unwrap();
    std::fs::create_dir_all(cwd.join("nested")).unwrap();
    std::fs::write(cwd.join("nested/AGENTS.md"), "nested instructions").unwrap();
    std::fs::write(cwd.join("AGENTS.md"), "project instructions").unwrap();
    std::fs::write(cwd.join(".omp/RULES.md"), "example rules").unwrap();
    std::fs::write(cwd.join("template.md"), "test template {model}, {cwd}\n<workstation>\n{arch}\n</workstation>\n")
        .unwrap();
    let render = |model: &str, args: &[&str]| {
        let out = mu(&home, &cwd)
            .args(["render-system", "--system-prompt-template", "template.md", "--model", model])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", stderr(&out));
        out
    };
    let full = render("example/model", &[]);
    assert!(stdout(&full).starts_with(&format!("test template example/model, {}\n", cwd.display())));
    assert!(!stdout(&full).contains("You are mu, a coding agent"));
    let claude = render("claude-code/sonnet", &[]);
    assert!(stdout(&claude).contains(&format!("test template claude-code/sonnet, {}", cwd.display())));
    for (flag, included) in [
        ("--no-project", &["project instructions", "nested/AGENTS.md"][..]),
        ("--no-skills", &["witness: example skill"][..]),
        ("--no-rules", &["example rules"][..]),
    ] {
        let filtered = render("example/model", &[flag, "--tokens"]);
        assert!(stderr(&filtered).contains(" tokens"));
        for item in included {
            assert!(stdout(&full).contains(item), "{item}");
            assert!(!stdout(&filtered).contains(item), "{item}");
        }
    }
}

#[test]
fn print_mode_with_a_rejected_key_exits_nonzero_with_the_error() {
    let body = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
    let home = home_with_key(&serve(vec![Reply::new(401, body)]));
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "hello", "--model", MODEL]).output().unwrap();
    assert!(!o.status.success());
    assert!(stderr(&o).contains("invalid x-api-key"), "stderr: {}", stderr(&o));
}

#[test]
fn headless_runs_the_task_payload_and_reports_its_result() {
    let home = home_with_key(&serve(vec![sse(ANSWER)]));
    let cwd = mu_testutil::tmp();
    let payload = json!({"agent": "task", "task": "say hello"}).to_string();
    let mut c = mu(&home, &cwd);
    let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let lines: Vec<serde_json::Value> = stdout(&o).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let result = lines.last().unwrap();
    assert_eq!(result["type"], "result", "{lines:?}");
    assert_eq!(result["text"], "hello from the fake");
    assert_eq!(result["isError"], false);
}

#[test]
fn running_claude_task_shows_streamed_cost_until_the_result_settles_it() {
    let home = mu_testutil::tmp();
    let cwd = mu_testutil::tmp();
    let cli = home.join("claude");
    mu_testutil::write_executable(
        &cli,
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "${id%%\"*}" ;;
    *'"type":"user"'*)
      printf '%s\n' '{"type":"system","subtype":"init","session_id":"cli","mcp_servers":[{"name":"mu","status":"connected"}]}'
      printf '%s\n' '{"type":"stream_event","event":{"type":"message_start","message":{"id":"m1","model":"claude-sonnet-5-6","usage":{"input_tokens":10000}}}}'
      printf '%s\n' '{"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":1000}}}'
      printf '%s\n' '{"type":"control_request","request_id":"read1","request":{"subtype":"mcp_message","server_name":"mu","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"path":"sample.txt"},"_meta":{"claudecode/toolUseId":"tu1"}}}}}' ;;
    # Only the task's tool reply: the title one-shot runs this fake too and declines the call later.
    *'"request_id":"read1"'*'"mcp_response"'*)
      /bin/cp "$HOME"/sessions/*/*.jsonl "$HOME/running.jsonl" || exit 1
      printf '%s\n' '{"type":"result","subtype":"success","total_cost_usd":0.02,"result":"done"}' ;;
    *'"request_id":"read1"'*)
      printf '%s\n' '{"type":"result","subtype":"success","total_cost_usd":0.02,"result":"done"}' ;;
  esac
done
"#,
    );
    std::fs::write(cwd.join("sample.txt"), "sample").unwrap();
    std::fs::write(home.join("config.toml"), format!("[claude]\nenabled=true\ncommand='{}'\n", cli.display())).unwrap();
    let payload = json!({"agent":"task", "task":"read the sample"}).to_string();
    let o = run_with_stdin(mu(&home, &cwd).args(["--headless", "--model", "claude-code/sonnet"]), &payload);
    assert!(o.status.success(), "{} {}", stdout(&o), stderr(&o));
    let result: serde_json::Value = serde_json::from_str(stdout(&o).lines().last().unwrap()).unwrap();
    let path = Path::new(result["session"].as_str().unwrap());
    let mut tree = mu_session::session::tree_cost::TreeCost::default();
    tree.poll(None, &[(home.join("running.jsonl"), true)]);
    assert!((tree.total() - 0.03).abs() < 1e-9, "during tool: {}", tree.total());
    tree.poll(None, &[(path.to_owned(), true)]);
    assert!((tree.total() - 0.02).abs() < 1e-9, "after result: {}", tree.total());
    assert_eq!(result["cost"], 0.02);
}

#[test]
fn task_continues_on_its_fallback_after_claude_code_hits_the_session_limit() {
    let (base, seen) = serve_recording(vec![sse(ANSWER)]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let cli = home.join("claude");
    mu_testutil::write_executable(
        &cli,
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "${id%%\"*}" ;;
    *'"type":"user"'*)
      printf '%s\n' '{"type":"system","subtype":"init","session_id":"cli","mcp_servers":[{"name":"mu","status":"connected"}]}'
      printf '%s\n' '{"type":"control_request","request_id":"read1","request":{"subtype":"mcp_message","server_name":"mu","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"path":"sample.txt"},"_meta":{"claudecode/toolUseId":"tu1"}}}}}' ;;
    *'"request_id":"read1"'*)
      printf '%s\n' "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":true,\"total_cost_usd\":0.05,\"result\":\"You've hit your 5-hour limit · resets 9pm (UTC)\"}" ;;
  esac
done
"#,
    );
    std::fs::write(cwd.join("sample.txt"), "already read by Claude").unwrap();
    std::fs::write(home.join("config.toml"), format!("[claude]\nenabled=true\ncommand='{}'\n", cli.display())).unwrap();
    std::fs::write(
        home.join("models.toml"),
        format!("[sets.main]\ntask='claude-code/sonnet'\n[failover.sets.main]\ntask=['{MODEL}']\n"),
    )
    .unwrap();
    let payload = json!({"agent": "task", "task": "read the sample"}).to_string();
    let o = run_with_stdin(mu(&home, &cwd).args(["--headless", "--model", "@task"]), &payload);
    assert!(o.status.success(), "{} {}", stdout(&o), stderr(&o));
    let output = stdout(&o);
    let events: Vec<serde_json::Value> = output.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(events.last().unwrap()["text"], "hello from the fake");
    assert!(events.last().unwrap()["cost"].as_f64().unwrap() >= 0.05);
    assert_eq!(events.iter().filter(|e| e["type"] == "tool" && e["name"] == "read").count(), 1);
    let models: Vec<_> = events.iter().filter(|e| e["type"] == "model").map(|e| e["label"].as_str().unwrap()).collect();
    assert_eq!(models, ["task · claude-code/sonnet", &format!("task · {MODEL}")]);
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("read the sample"));
    assert!(requests[0].contains("already read by Claude"));
    assert!(!requests[0].contains("5-hour limit"));
}

/// A scout payload carries no agent file. Without a built-in one it ran the main agent's prompt and
/// was told to use a shell it does not have.
#[test]
fn a_scout_gets_its_own_prompt_and_no_shell() {
    let (base, seen) = serve_recording(vec![sse(ANSWER)]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let payload = json!({"agent": "scout", "task": "say hello"}).to_string();
    let mut c = mu(&home, &cwd);
    let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let result: serde_json::Value = stdout(&o).lines().map(|l| serde_json::from_str(l).unwrap()).next_back().unwrap();
    assert_eq!(result["text"], "hello from the fake");
    let requests = seen.lock().unwrap();
    let body = requests.first().expect("a request");
    assert!(body.contains("This run has no shell"), "the scout prompt: {body}");
    assert!(!body.contains("MUST use `bash`"), "no shell rules for a scout: {body}");
    assert!(body.contains("\"name\":\"read\""), "read is offered: {body}");
    assert!(!body.contains("\"name\":\"bash\""), "bash is not offered: {body}");
}

/// Nobody can approve `enter_mode` in a print run or a subagent, and a subagent cannot plan at all.
#[test]
fn print_and_headless_runs_are_offered_neither_plan_tool() {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        block_on(async move {
            tx.send(fake_server(vec![sse(ANSWER), sse(ANSWER)]).await).unwrap();
            std::future::pending::<()>().await;
        })
    });
    let (base, seen) = rx.recv().unwrap();
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "hello", "--model", MODEL]).output().unwrap();
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let payload = json!({"agent": "task", "task": "say hello"}).to_string();
    let mut c = mu(&home, &cwd);
    let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let requests = seen.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for body in requests.iter() {
        assert!(body.contains("\"name\":\"read\""), "tools are offered: {body}");
        assert!(!body.contains("\"name\":\"enter_mode\"") && !body.contains("\"name\":\"propose_plan\""), "{body}");
    }
}

/// Every line of every session file under `dir`.
fn session_texts(dir: &Path) -> String {
    let mut out = String::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
            }
        }
    }
    out
}

/// `[task] soft_request_budget` reaches the child: a scout on a budget of 2 is steered to wrap up
/// on its second request, and the notice is in its own session.
#[test]
fn a_subagent_runs_under_the_configured_request_budget() {
    let replies = vec![
        tool_use("t1", "read", json!({"path": "a.txt"})),
        tool_use("t2", "read", json!({"path": "a.txt"})),
        tool_use("t3", "read", json!({"path": "a.txt"})),
        sse(ANSWER),
    ];
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        block_on(async move {
            tx.send(fake_server(replies).await).unwrap();
            std::future::pending::<()>().await;
        })
    });
    let (base, _seen) = rx.recv().unwrap();
    let home = home_with_key(&base);
    std::fs::write(home.join("config.toml"), "[task]\nsoft_request_budget = 2\n").unwrap();
    let cwd = mu_testutil::tmp();
    std::fs::write(cwd.join("a.txt"), "x\n").unwrap();
    let payload = json!({"agent": "scout", "task": "look"}).to_string();
    let mut c = mu(&home, &cwd);
    let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let sessions = session_texts(&home.join("sessions"));
    assert!(sessions.contains("[budget notice]"), "the wrap-up notice is in the child session");
    assert!(sessions.contains("soft budget: 2"), "the configured budget, not the bundled 100");
    assert!(sessions.contains("no more tools will run"), "the stop follows");
}

#[test]
fn plan_mode_without_a_parked_plan_exits_nonzero() {
    // The fake answers with text only, so the plan is never proposed and parked.
    let home = home_with_key(&serve(vec![sse(ANSWER)]));
    let cwd = mu_testutil::repo();
    let o = mu(&home, &cwd).args(["--model", MODEL, "plan", "new", "add a greeting"]).output().unwrap();
    assert!(!o.status.success());
    assert!(stderr(&o).contains("no plan was parked"), "stderr: {}", stderr(&o));
}

fn tool_use(id: &str, name: &str, input: serde_json::Value) -> Reply {
    sse(&tool_use_body(id, name, &input))
}

fn tool_use_body(id: &str, name: &str, input: &serde_json::Value) -> String {
    format!(
        "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"m1\"}}}}\n\n\
         event: content_block_start\ndata: {}\n\n\
         event: content_block_delta\ndata: {}\n\n\
         event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
         event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}}}}\n\n\
         event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
    )
}

#[test]
fn the_model_can_search_mu_docs_with_grep() {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        block_on(async move {
            let replies = vec![
                tool_use("t1", "grep", json!({"pattern": "migrate-profile", "path": "mu://reference"})),
                sse(ANSWER),
            ];
            tx.send(fake_server(replies).await).unwrap();
            std::future::pending::<()>().await;
        })
    });
    let (base, seen) = rx.recv().unwrap();
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "how do I move a profile?", "--model", MODEL]).output().unwrap();
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let requests = seen.lock().unwrap();
    let second = requests.get(1).expect("a second request carries the tool result");
    assert!(second.contains("mu://reference/cli.md:"), "{second}");
    assert!(home.join("docs").is_dir(), "the docs were written under MU_HOME");
}

const SCHEMA: &str = r#"{"type":"object","required":["n"],"properties":{"n":{"type":"integer"}}}"#;
const LABEL_SCHEMA: &str = r#"{"type":"object","required":["label"],"properties":{"label":{"type":"string"}}}"#;

/// Runs `mu -p` with `args` against a fake model answering `replies` in order; returns the output
/// and the requests the model got.
fn structured(replies: Vec<Reply>, args: &[&str], files: &[(&str, &str)]) -> (Output, Vec<String>) {
    let (base, seen) = serve_recording(replies);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    for (path, text) in files {
        let path = cwd.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let o = mu(&home, &cwd).args(["-p", "count", "--model", MODEL]).args(args).output().unwrap();
    let seen = seen.lock().unwrap().clone();
    (o, seen)
}

fn yields(id: &str, args: serde_json::Value) -> Reply {
    tool_use(id, "yield", args)
}

fn print_session(o: &Output) -> String {
    let log = stderr(o);
    log.lines().find_map(|line| line.strip_prefix("session: ")).unwrap_or_else(|| panic!("{log}")).into()
}

#[test]
fn a_resumed_schema_run_cannot_reuse_a_prior_yield() {
    let (base, seen) = serve_recording(vec![yields("old", json!({"data": {"n": 3}})), sse(ANSWER)]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "count", "--model", MODEL, "--output-schema", SCHEMA]).output().unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":3}\n");
    let o = mu(&home, &cwd)
        .args(["-p", "label it", "--model", MODEL, "--resume", &print_session(&o), "--output-schema", LABEL_SCHEMA])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(4), "stdout: {}\nstderr: {}", stdout(&o), stderr(&o));
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("without a yield result"), "{}", stderr(&o));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "one prior turn, one new turn and one reminder");
    assert!(seen[2].contains("Call the `yield` tool now"), "{}", seen[2]);
}

#[test]
fn a_resumed_schema_run_can_yield_after_a_prior_rejection_limit() {
    let replies = (0..6)
        .map(|i| yields(&format!("bad{i}"), json!({})))
        .chain(std::iter::once(yields("new", json!({"data": {"label": "three"}}))))
        .collect();
    let (base, seen) = serve_recording(replies);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let o = mu(&home, &cwd).args(["-p", "count", "--model", MODEL, "--output-schema", SCHEMA]).output().unwrap();
    assert_eq!(o.status.code(), Some(4), "{}", stderr(&o));
    assert!(stderr(&o).contains("yield was rejected 6 times"), "{}", stderr(&o));
    let o = mu(&home, &cwd)
        .args(["-p", "label it", "--model", MODEL, "--resume", &print_session(&o), "--output-schema", LABEL_SCHEMA])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "{\"label\":\"three\"}\n");
    assert_eq!(seen.lock().unwrap().len(), 7);
}

#[test]
fn a_resumed_structured_subagent_cannot_reuse_a_prior_yield() {
    let (base, seen) = serve_recording(vec![yields("old", json!({"data": {"n": 3}})), sse(ANSWER)]);
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    let run = |payload: serde_json::Value| {
        let o = run_with_stdin(mu(&home, &cwd).args(["--headless", "--model", MODEL]), &payload.to_string());
        let result: serde_json::Value = serde_json::from_str(stdout(&o).lines().last().unwrap()).unwrap();
        assert_eq!(result["type"], "result", "{result}");
        (o, result)
    };
    let schema = |s| serde_json::from_str::<serde_json::Value>(s).unwrap();
    let (o, prior) = run(json!({"task": "count", "outputSchema": schema(SCHEMA)}));
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(prior["data"], json!({"n": 3}));
    let (o, result) = run(json!({
        "task": "label it",
        "resume": prior["session"].as_str().unwrap(),
        "outputSchema": schema(LABEL_SCHEMA),
    }));
    assert_eq!(o.status.code(), Some(1), "{result}");
    assert_eq!(result["schemaOk"], false, "{result}");
    assert_eq!(result["isError"], true, "{result}");
    assert!(result.get("data").is_none(), "{result}");
    assert!(result["text"].as_str().unwrap().contains("finished without calling yield"), "{result}");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "one prior turn, one new turn and one reminder");
    assert!(seen[2].contains("Call the `yield` tool now"), "{}", seen[2]);
}

#[test]
fn an_output_schema_run_prints_only_the_validated_result() {
    let replies = || vec![yields("y1", json!({"data": {"n": 3}})), sse(&text_reply("never asked"))];
    let by_value: &[&str] = &["--output-schema", SCHEMA];
    let by_path: &[&str] = &["--output-schema", "s.json"];
    let jtd: &[&str] = &["--output-schema", r#"{"properties":{"n":{"type":"int32"}}}"#];
    for (args, files) in [(by_value, &[][..]), (by_path, &[("s.json", SCHEMA)][..]), (jtd, &[][..])] {
        let (o, seen) = structured(replies(), args, files);
        assert!(o.status.success(), "{args:?} stderr: {}", stderr(&o));
        assert_eq!(stdout(&o), "{\"n\":3}\n", "{args:?}");
        assert_eq!(seen.len(), 1, "no request after the yield");
        assert!(seen[0].contains("\"name\":\"yield\""), "{}", seen[0]);
    }
}

#[test]
fn a_mismatching_result_is_returned_to_the_model_to_fix() {
    let replies = vec![yields("y1", json!({"data": {"n": "x"}})), yields("y2", json!({"data": {"n": 4}}))];
    let (o, seen) = structured(replies, &["--output-schema", SCHEMA], &[]);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":4}\n");
    assert!(seen[1].contains("does not match the output schema"), "{}", seen[1]);
}

#[test]
fn a_run_without_a_yield_is_reminded_then_exits_4() {
    let (o, seen) = structured(vec![sse(&text_reply("three"))], &["--output-schema", SCHEMA], &[]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("without a yield result"), "{}", stderr(&o));
    assert_eq!(seen.len(), 2);
    assert!(seen[1].contains("Call the `yield` tool now"), "{}", seen[1]);
}

#[test]
fn a_reminded_model_can_still_submit() {
    let replies = vec![sse(&text_reply("three")), yields("y1", json!({"data": {"n": 3}}))];
    let (o, _) = structured(replies, &["--output-schema", SCHEMA], &[]);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":3}\n");
}

#[test]
fn a_yielded_error_exits_4() {
    let (o, seen) =
        structured(vec![yields("y1", json!({"error": "nothing to count"}))], &["--output-schema", SCHEMA], &[]);
    assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("nothing to count"), "{}", stderr(&o));
    assert_eq!(seen.len(), 1);
}

#[test]
fn a_result_that_never_matches_fails_strict_and_is_printed_permissive() {
    let bad = |id: &str| yields(id, json!({"data": {"n": "x"}}));
    let replies = || vec![bad("y1"), bad("y2"), bad("y3"), bad("y4")];
    for strict in [&[][..], &["--output-schema-mode", "strict"][..]] {
        let (o, seen) = structured(replies(), &[&["--output-schema", SCHEMA], strict].concat(), &[]);
        assert_eq!(o.status.code(), Some(4), "stderr: {}", stderr(&o));
        assert_eq!(stdout(&o), "");
        assert_eq!(seen.len(), 4, "three rejections, then the run ends");
    }
    let (o, _) = structured(replies(), &["--output-schema", SCHEMA, "--output-schema-mode", "permissive"], &[]);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":\"x\"}\n");
    assert!(stderr(&o).contains("does not match the output schema"), "{}", stderr(&o));
}

#[test]
fn an_output_schema_run_works_with_every_other_tool_disabled() {
    let agent = "---\nname: bare\ndescription: no tools\ntools: []\n---\nAnswer.\n";
    let (o, seen) = structured(
        vec![yields("y1", json!({"data": {"n": 1}}))],
        &["--agent", "bare", "--output-schema", SCHEMA],
        &[(".mu/agents/bare.md", agent)],
    );
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":1}\n");
    assert_eq!(offered_tools(&seen[0]), ["yield"]);
}

#[test]
fn a_print_run_with_no_tools_advertises_none_and_refuses_a_tool_call() {
    let (o, seen) = structured(
        vec![tool_use("r1", "read", json!({"path":"file.txt"})), sse(ANSWER)],
        &["--no-tools", "--permissions", "yolo"],
        &[("file.txt", "not for the model")],
    );
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "hello from the fake\n");
    assert!(offered_tools(&seen[0]).is_empty());
    assert!(seen[1].contains("Tool `read` is not allowed"), "{}", seen[1]);
    assert!(!seen[1].contains("not for the model"));
}

#[test]
fn no_tools_with_an_output_schema_overrides_the_agents_tool_list_but_keeps_yield() {
    let agent = "---\nname: reader\ndescription: read files\ntools: [read]\n---\nAnswer.\n";
    let (o, seen) = structured(
        vec![yields("y1", json!({"data": {"n": 1}}))],
        &["--agent", "reader", "--no-tools", "--output-schema", SCHEMA],
        &[(".mu/agents/reader.md", agent)],
    );
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "{\"n\":1}\n");
    assert_eq!(offered_tools(&seen[0]), ["yield"]);
}

fn offered_tools(request: &str) -> Vec<String> {
    let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
    body["tools"].as_array().into_iter().flatten().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn a_print_run_stops_after_six_malformed_yields_in_either_schema_mode() {
    for mode in ["strict", "permissive"] {
        let replies = [json!({}), json!({"data": {"n": 1}, "error": "both"}), json!({"error": 42})]
            .into_iter()
            .cycle()
            .take(6)
            .enumerate()
            .map(|(i, args)| yields(&format!("bad{i}"), args))
            .chain(std::iter::once(yields("valid", json!({"data": {"n": 1}}))))
            .collect();
        let args = ["--no-tools", "--output-schema", SCHEMA, "--output-schema-mode", mode];
        let (o, seen) = structured(replies, &args, &[]);
        assert_eq!(o.status.code(), Some(4), "{mode} stderr: {}", stderr(&o));
        assert_eq!(stdout(&o), "");
        assert!(stderr(&o).contains("yield was rejected 6 times"), "{}", stderr(&o));
        assert_eq!(seen.len(), 6, "no more requests or reminders after the sixth rejection");
    }
}

#[test]
fn a_bad_output_schema_is_refused_before_any_request() {
    let cases: [(&[&str], &str); 5] = [
        (&["--output-schema", "{nope"], "invalid JSON"),
        (&["--output-schema", "missing.json"], "cannot read missing.json"),
        (&["--output-schema", r#"{"type":"strng"}"#], "invalid output schema"),
        (&["--output-schema", "{}"], "does not constrain"),
        (&["--output-schema-mode", "strict"], "--output-schema"),
    ];
    for (args, want) in cases {
        let (o, seen) = structured(vec![sse(ANSWER)], args, &[]);
        assert!(!o.status.success() && o.status.code() != Some(4), "{args:?}");
        assert!(stderr(&o).contains(want), "{args:?}: {}", stderr(&o));
        assert!(seen.is_empty(), "{args:?}");
    }
}

fn text_reply(text: &str) -> String {
    ANSWER.replace("hello from the fake", text)
}

/// A fake model that routes on the request body, since mu also sends title requests whose timing
/// is not fixed: a title, the parent's first call (answers with a `task` call), the parent's call
/// after the task result, and otherwise the child's.
pub(super) fn task_model(child_says: &str) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::Read;
    let child_says = child_says.to_string();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let call =
        json!({"tasks": [{"name": "Speak", "task": "say the word", "agent": "task", "solutionSpace": "one word"}]});
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { return };
            let (call, child_says, seen) = (call.clone(), child_says.clone(), log.clone());
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let n = sock.read(&mut chunk).unwrap_or(0);
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf);
                    let Some(p) = text.find("\r\n\r\n") else {
                        if n == 0 {
                            return;
                        }
                        continue;
                    };
                    let len = text[..p]
                        .to_lowercase()
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
                        .unwrap_or(0);
                    if buf.len() >= p + 4 + len || n == 0 {
                        break;
                    }
                }
                let req = String::from_utf8_lossy(&buf).into_owned();
                let body = if req.contains("3–7 word title") {
                    text_reply("A title")
                } else if req.contains("\"tool_result\"") {
                    text_reply("parent finished")
                } else if req.contains("delegate it") {
                    tool_use_body("t1", "task", &call)
                } else {
                    text_reply(&child_says)
                };
                seen.lock().unwrap().push(req);
                let out = format!(
                    "HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(out.as_bytes());
            });
        }
    });
    (base, seen)
}

/// What the server saw split by who sent it: the child's requests carry the task text and no
/// parent prompt.
pub(super) fn child_requests(seen: &[String]) -> Vec<&String> {
    seen.iter()
        .filter(|r| r.contains("say the word") && !r.contains("delegate it") && !r.contains("3–7 word title"))
        .collect()
}

#[test]
fn a_local_task_runs_on_the_task_role_model() {
    let (base, seen) = task_model("role model result");
    let home = home_with_key(&base);
    let cwd = mu_testutil::tmp();
    std::fs::write(home.join("config.toml"), "[task]\nlauncher = ['false']\nlaunch = ['task']\n").unwrap();
    std::fs::write(
        home.join("models.toml"),
        format!("[sets.main]\ndefault = \"{MODEL}\"\ntask = \"anthropic/claude-haiku-5-5\"\n"),
    )
    .unwrap();
    let o = mu(&home, &cwd).args(["-p", "delegate it", "--model", MODEL]).output().unwrap();
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let requests = seen.lock().unwrap();
    let children = child_requests(&requests);
    assert!(children.iter().any(|r| r.contains("claude-haiku-5-5")), "child requests: {children:?}");
    assert!(requests.iter().any(|r| r.contains("\"tool_result\"") && r.contains("role model result")), "{requests:?}");
}

/// A home with the MCP servers `alpha` and `beta`, each logging its starts, and an agent `limited`
/// declared with `mcp: {mcp}`.
fn home_with_mcp(base: &str, mcp: &str) -> mu_testutil::TempDir {
    let home = home_with_key(base);
    let script = home.join("server.sh");
    std::fs::write(
        &script,
        r#"echo "$1" >> "$2"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -En 's/.*"id":("[0-9]*"|[0-9]*).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"instructions":"%s-guidance"}}\n' "$id" "$1" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"ping","description":"Ping","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
done
"#,
    )
    .unwrap();
    let server = |name: &str| json!({"command": "/bin/sh", "args": [script, name, home.join("starts")], "env": {"PATH": "/usr/bin:/bin"}});
    let servers = json!({"mcpServers": {"alpha": server("alpha"), "beta": server("beta")}});
    std::fs::write(home.join("mcp.json"), servers.to_string()).unwrap();
    std::fs::create_dir_all(home.join("agents")).unwrap();
    let agent = format!("---\nname: limited\ndescription: d\nmcp: {mcp}\n---\nwork\n");
    std::fs::write(home.join("agents/limited.md"), agent).unwrap();
    home
}

/// The servers whose tools and instructions a provider request carries, checked to agree.
fn offered(request: &str) -> Vec<&'static str> {
    ["alpha", "beta"]
        .into_iter()
        .filter(|s| {
            let tool = request.contains(&format!("mcp__{s}_ping"));
            assert_eq!(tool, request.contains(&format!("{s}-guidance")), "{s}: {request}");
            tool
        })
        .collect()
}

fn started(home: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(home.join("starts")).unwrap_or_default();
    let mut names: Vec<String> = log.lines().map(String::from).collect();
    names.sort();
    names.dedup();
    names
}

#[test]
fn a_subagent_sees_and_starts_only_the_mcp_servers_in_its_scope() {
    // (agent file `mcp:`, extra config, payload, the servers it gets)
    let limited = json!({"agent": "limited", "task": "t"});
    let cases: [(&str, &str, serde_json::Value, &[&str]); 7] = [
        ("none", "", limited.clone(), &[]),
        ("", "", limited.clone(), &[]),
        ("[alpha]", "", limited.clone(), &["alpha"]),
        ("'*'", "", limited.clone(), &["alpha", "beta"]),
        ("none", "[task.agent_mcp]\nlimited = [\"beta\"]\n", limited.clone(), &["beta"]),
        ("'*'", "", json!({"agent": "limited", "task": "t", "mcpServers": ["beta"]}), &["beta"]),
        ("none", "[task.agent_mcp]\ntask = \"alpha, beta\"\n", json!({"task": "t", "mcpServers": ["beta"]}), &["beta"]),
    ];
    for (mcp, config, payload, want) in cases {
        let (base, seen) = serve_recording(vec![sse(ANSWER)]);
        let home = home_with_mcp(&base, mcp);
        std::fs::write(home.join("config.toml"), config).unwrap();
        let cwd = mu_testutil::tmp();
        let mut c = mu(&home, &cwd);
        let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload.to_string());
        assert!(o.status.success(), "stderr: {}", stderr(&o));
        assert_eq!(offered(&seen.lock().unwrap()[0]), want, "mcp: {mcp} {config} {payload}");
        assert_eq!(started(&home), want, "mcp: {mcp} {config} {payload}");
    }
}

#[test]
fn a_scout_hides_cached_mcp_instructions_unless_configured() {
    let (base, seen) = serve_recording(vec![sse(ANSWER)]);
    let home = home_with_mcp(&base, "none");
    let cwd = mu_testutil::tmp();
    let run = |agent: &str| {
        let payload = json!({"agent": agent, "task": format!("test {agent}")}).to_string();
        let o = run_with_stdin(mu(&home, &cwd).args(["--headless", "--model", MODEL]), &payload);
        assert!(o.status.success(), "stderr: {}", stderr(&o));
    };
    // Warm both caches as a worker: the scout's tool allowlist skips cold listings.
    run("task");
    assert_eq!(offered(&seen.lock().unwrap()[0]), ["alpha", "beta"]);
    std::fs::remove_file(home.join("starts")).unwrap();

    for (config, want_alpha) in [("", false), ("[task.agent_mcp]\nscout = [\"alpha\"]\n", true)] {
        std::fs::write(home.join("config.toml"), config).unwrap();
        let start = seen.lock().unwrap().len();
        run("scout");
        let seen = seen.lock().unwrap();
        let request = &seen[start];
        assert_eq!(request.contains("alpha-guidance"), want_alpha, "config: {config}");
        assert!(!request.contains("beta-guidance"), "config: {config}");
        assert!(!request.contains("mcp__alpha_ping") && !request.contains("mcp__beta_ping"));
        assert!(started(&home).is_empty());
    }
}

#[test]
fn a_subagents_own_subagents_inherit_its_mcp_scope() {
    let call = json!({"tasks": [{"task": "go on", "solutionSpace": "given"}]});
    // Every request after the first gets the last reply, so their order does not matter.
    let (base, seen) = serve_recording(vec![tool_use("t1", "task", call), sse(ANSWER)]);
    let home = home_with_mcp(&base, "[alpha]");
    // The grandchild picks its own model.
    std::fs::write(home.join("models.toml"), format!("[sets.main]\ndefault = \"{MODEL}\"\n")).unwrap();
    let cwd = mu_testutil::tmp();
    let payload = json!({"agent": "limited", "task": "delegate"}).to_string();
    let mut c = mu(&home, &cwd);
    let o = run_with_stdin(c.args(["--headless", "--model", MODEL]), &payload);
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    let seen = seen.lock().unwrap();
    // The grandchild's request opens with its own task; the parent's title request does not.
    let grandchild = seen.iter().find(|r| r.contains(r#""text":"go on""#)).expect("a grandchild request");
    assert_eq!(offered(grandchild), ["alpha"]);
    assert_eq!(started(&home), ["alpha"]);
}
