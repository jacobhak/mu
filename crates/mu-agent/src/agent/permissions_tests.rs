//! The gate: what prompts in each mode, and what a decision does to the call and the turn.

use super::*;
use crate::agent::RunConfig;
use crate::testing::{agent_in, agent_run, assistant};
use mu_base::config::Configs;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
use mu_testutil::block_on_local as run;

fn ask() -> RunConfig {
    RunConfig { permission_mode: Some(PermissionMode::Ask), ..RunConfig::default() }
}

fn bash_call(id: &str, cmd: &str) -> Block {
    Block::ToolCall { id: id.into(), name: "bash".into(), arguments: json!({"command": cmd}) }
}

fn tool_texts(a: &Agent) -> Vec<String> {
    a.messages
        .iter()
        .filter_map(|m| match m {
            Message::ToolResult { content, .. } => Some(text_of(content)),
            _ => None,
        })
        .collect()
}

/// A directory outside the checkout, held at its resolved path. macOS resolves `/etc` and `/tmp`
/// through symlinks and the gate matches subjects as resolved, so the platform's own directories
/// cannot serve as fixtures.
fn outside(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mu-perm-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Runs one turn while a task answers every approval with `answer`.
async fn turn_answered(
    a: &mut Agent,
    mut rx: UnboundedReceiver<AgentEvent>,
    text: &str,
    answer: impl Fn(&ApprovalRequest) -> ApprovalDecision + 'static,
) -> Vec<ApprovalRequest> {
    let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
    let log = seen.clone();
    let task = tokio::task::spawn_local(async move {
        while let Some(e) = rx.recv().await {
            match e {
                AgentEvent::Approve { request, reply } => {
                    log.borrow_mut().push(request.clone());
                    let _ = reply.send(answer(&request));
                }
                AgentEvent::TurnEnd { .. } => break,
                _ => {}
            }
        }
    });
    a.turn(Some(text.to_string().into())).await;
    task.await.unwrap();
    seen.borrow().clone()
}

#[test]
fn automatic_reload_changes_permissions_before_the_next_call_of_an_active_turn() {
    run_active_reload(false);
}

#[test]
fn explicit_reload_updates_permissions_during_the_turn_without_replacing_the_cli_mode() {
    run_active_reload(true);
}

fn run_active_reload(explicit: bool) {
    run(async {
        let dir = crate::testing::tmp_dir();
        let home = Home::at(dir.clone());
        std::fs::create_dir_all(home.mu_home()).unwrap();
        let config = home.mu_home().join("config.toml");
        let models = home.profile_home().join("models.toml");
        std::fs::write(&config, "[ask]\nnudge = false\n[permissions]\nmode = 'ask'\n").unwrap();
        let run_cfg = if explicit { ask() } else { RunConfig::default() };
        let script = vec![
            Ok(assistant(
                vec![
                    bash_call("pause", "touch permission-pause"),
                    bash_call("next", "ls"),
                    bash_call("blocked", "pwd"),
                ],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("done")], StopReason::Stop)),
        ];
        let (a, mut events) = agent_in(script, Configs::load_in(&home), run_cfg, &dir);
        let (cmd, rx) = unbounded_channel();
        let (changed, changes) = unbounded_channel();
        let task = tokio::task::spawn_local(a.run_with_config_changes(rx, home, (!explicit).then_some(changes)));
        cmd.send(Command::Prompt("go".into())).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let reply = loop {
                match events.recv().await.unwrap() {
                    AgentEvent::Approve { request, reply } => {
                        assert_eq!(request.call_id, "pause");
                        break reply;
                    }
                    AgentEvent::TurnEnd { .. } => panic!("expected a call paused for approval"),
                    _ => {}
                }
            };
            std::fs::write(
                &config,
                "[ask]\nnudge = false\n[permissions]\nmode = 'yolo'\nreadonly_bash = false\n\
                 [permissions.rules]\nbash = { 'pwd' = 'deny' }\n",
            )
            .unwrap();
            if explicit {
                cmd.send(Command::ReloadConfig).unwrap();
            } else {
                // A valid mode change must not take effect alongside a malformed models.toml.
                std::fs::write(&models, "[sets.main\n").unwrap();
                changed.send(()).unwrap();
                loop {
                    match events.recv().await.unwrap() {
                        AgentEvent::Notice(s) if s.contains("config reload failed") => break,
                        AgentEvent::PermissionMode(m) => panic!("malformed reload changed mode to {m:?}"),
                        _ => {}
                    }
                }
                std::fs::remove_file(models).unwrap();
                changed.send(()).unwrap();
            }
            loop {
                match events.recv().await.unwrap() {
                    AgentEvent::Notice(s) if explicit && s == "reloaded config" => break,
                    AgentEvent::PermissionMode(PermissionMode::Yolo) if !explicit => break,
                    AgentEvent::TurnEnd { .. } => panic!("turn ended before the reload"),
                    _ => {}
                }
            }
            let deny = || ApprovalDecision::Deny { note: Some("not needed".into()) };
            reply.send(deny()).unwrap();
            let mut saw_next = false;
            let mut saw_blocked = false;
            let mut asked_next = false;
            loop {
                match events.recv().await.unwrap() {
                    AgentEvent::Approve { request, reply } => {
                        assert!(explicit, "automatic reload should have switched the gate to yolo");
                        assert_eq!(request.call_id, "next");
                        asked_next = true;
                        reply.send(deny()).unwrap();
                    }
                    AgentEvent::ToolEnd { id, output, .. } if id == "next" => {
                        saw_next = true;
                        assert_eq!(output.is_error, explicit, "{}", output.text);
                    }
                    AgentEvent::ToolEnd { id, output, .. } if id == "blocked" => {
                        saw_blocked = true;
                        assert!(output.is_error && output.text.contains("permission rule"), "{}", output.text);
                    }
                    AgentEvent::TurnEnd { aborted } => {
                        assert!(!aborted);
                        break;
                    }
                    _ => {}
                }
            }
            assert!(saw_next && saw_blocked);
            assert_eq!(asked_next, explicit);
            cmd.send(Command::Exit).unwrap();
            task.await.unwrap();
        })
        .await
        .expect("reload and the second call must happen while the original turn is active");
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn a_deny_with_a_note_does_not_run_the_call_and_the_turn_goes_on() {
    run(async {
        let script = vec![
            Ok(assistant(vec![bash_call("t1", "touch permission-test-a")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_run(script, Configs::default(), ask());
        let reqs = turn_answered(&mut a, rx, "go", |_| ApprovalDecision::Deny { note: Some("no".into()) }).await;
        assert_eq!(reqs.len(), 1, "one prompt for the exec-tier call");
        assert_eq!(reqs[0].title, "bash: touch permission-test-a");
        assert_eq!(tool_texts(&a), ["Not run: the user denied this bash call: no"]);
        let ended = a.messages.iter().filter(|m| matches!(m, Message::Assistant { .. })).count();
        assert_eq!(ended, 2, "the model replied after the denial");
    });
}

#[test]
fn a_session_grant_covers_later_calls() {
    run(async {
        // The calls really run, so the command has to stay cheap: a `cargo test` here built and ran
        // the suite inside this test.
        let script = vec![
            Ok(assistant(vec![bash_call("t1", "cargo tree")], StopReason::ToolUse)),
            Ok(assistant(vec![bash_call("t2", "cargo tree --depth 1")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_run(script, Configs::default(), ask());
        let reqs = turn_answered(&mut a, rx, "go", |_| ApprovalDecision::Allow {
            scope: ApprovalScope::Session,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        })
        .await;
        assert_eq!(reqs.len(), 1, "the second call is covered by the session grant");
        assert_eq!(reqs[0].grant.as_ref().unwrap().patterns, ["cargo tree *"]);
        assert_eq!(tool_texts(&a).len(), 2);
    });
}

#[test]
fn read_only_commands_do_not_prompt() {
    run(async {
        let script = vec![
            Ok(assistant(vec![bash_call("t1", "ls")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_run(script, Configs::default(), ask());
        let reqs = turn_answered(&mut a, rx, "go", |_| panic!("no prompt expected")).await;
        assert!(reqs.is_empty());
        assert_eq!(tool_texts(&a).len(), 1);
    });
}

#[test]
fn a_read_outside_the_project_prompts_and_is_granted_by_its_path() {
    run(async {
        let outside = outside("read-outside");
        let path = outside.join("passwd").to_string_lossy().into_owned();
        let call = Block::ToolCall { id: "t1".into(), name: "read".into(), arguments: json!({"path": &path}) };
        let script = vec![
            Ok(assistant(vec![call], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let root = mu_testutil::repo();
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", |_| ApprovalDecision::Deny { note: Some("not that".into()) }).await;
        assert_eq!(reqs.len(), 1, "reading outside the project prompts");
        assert_eq!(reqs[0].title, format!("read: {path}"));
        assert_eq!(reqs[0].reason, "ask mode: reading outside the project needs approval");
        assert_eq!(reqs[0].grant.as_ref().unwrap().patterns, [path]);
        assert_eq!(tool_texts(&a), ["Not run: the user denied this read call: not that"]);
        std::fs::remove_dir_all(&outside).ok();
    });
}

#[test]
fn a_wider_answer_covers_a_neighbouring_file() {
    run(async {
        let outside = outside("wider");
        let dir = outside.to_string_lossy().into_owned();
        let (first, second) = (outside.join("passwd"), outside.join("hosts"));
        let call = |path: String, id: &str| Block::ToolCall {
            id: id.into(),
            name: "read".into(),
            arguments: json!({"path": path}),
        };
        let script = vec![
            Ok(assistant(vec![call(first.to_string_lossy().into_owned(), "t1")], StopReason::ToolUse)),
            Ok(assistant(vec![call(second.to_string_lossy().into_owned(), "t2")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let root = mu_testutil::repo();
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let width = format!("{dir}/*");
        let answer = width.clone();
        let reqs = turn_answered(&mut a, rx, "go", move |_| ApprovalDecision::Allow {
            scope: ApprovalScope::Session,
            note: None,
            patterns: Some(vec![answer.clone()]),
            model: None,
            secret: None,
        })
        .await;
        assert_eq!(reqs.len(), 1, "the second file is covered by the directory grant");
        assert_eq!(reqs[0].grant.as_ref().unwrap().wider[0].patterns, [width]);
        assert_eq!(tool_texts(&a).len(), 2, "both reads ran");
        std::fs::remove_dir_all(&outside).ok();
    });
}

#[test]
fn a_granted_directory_covers_grep_too() {
    run(async {
        let outside = outside("granted-dir");
        let dir = outside.to_string_lossy().into_owned();
        let (passwd, hosts) = (outside.join("passwd"), outside.join("hosts"));
        let script = vec![
            Ok(assistant(
                vec![Block::ToolCall {
                    id: "t1".into(),
                    name: "read".into(),
                    arguments: json!({"path": passwd.to_string_lossy()}),
                }],
                StopReason::ToolUse,
            )),
            Ok(assistant(
                vec![Block::ToolCall {
                    id: "t2".into(),
                    name: "grep".into(),
                    arguments: json!({"pattern": "x", "path": hosts.to_string_lossy()}),
                }],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let root = mu_testutil::repo();
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", move |_| ApprovalDecision::Allow {
            scope: ApprovalScope::Session,
            note: None,
            patterns: Some(vec![format!("{dir}/*")]),
            model: None,
            secret: None,
        })
        .await;
        assert_eq!(reqs.len(), 1, "the grant covers grep of the same directory");
        assert_eq!(tool_texts(&a).len(), 2, "both calls ran");
        std::fs::remove_dir_all(&outside).ok();
    });
}

#[test]
fn a_write_grant_covers_editing_the_same_file() {
    run(async {
        let root = mu_testutil::repo();
        let script = vec![
            Ok(assistant(
                vec![Block::ToolCall {
                    id: "t1".into(),
                    name: "write".into(),
                    arguments: json!({"path": "c.txt", "content": "x\n"}),
                }],
                StopReason::ToolUse,
            )),
            Ok(assistant(
                vec![Block::ToolCall {
                    id: "t2".into(),
                    name: "edit".into(),
                    // The write's result names the file as `[c.txt#9396]`, a hash of the content it wrote.
                    arguments: json!({"input": "[c.txt#9396]\nPUT 1.=1:\n+y\n"}),
                }],
                StopReason::ToolUse,
            )),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", |_| ApprovalDecision::Allow {
            scope: ApprovalScope::Session,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        })
        .await;
        assert_eq!(reqs.len(), 1, "the write's grant covers editing that file");
        assert_eq!(tool_texts(&a).len(), 2, "both calls ran");
        assert_eq!(std::fs::read_to_string(root.join("c.txt")).unwrap(), "y\n");
    });
}

fn set_cwd_call(id: &str, path: &std::path::Path) -> Block {
    Block::ToolCall { id: id.into(), name: "set_cwd".into(), arguments: json!({"path": path.to_string_lossy()}) }
}

fn allow_once() -> ApprovalDecision {
    ApprovalDecision::Allow { scope: ApprovalScope::Once, note: None, patterns: None, model: None, secret: None }
}

#[test]
fn the_model_switches_directory_unasked_in_yolo() {
    run(async {
        let target = outside("cwd-yolo");
        let script = vec![
            Ok(assistant(vec![set_cwd_call("t1", &target)], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let run_cfg = RunConfig { permission_mode: Some(PermissionMode::Yolo), ..RunConfig::default() };
        let (mut a, rx) = agent_run(script, Configs::default(), run_cfg);
        let reqs = turn_answered(&mut a, rx, "go", |_| panic!("no prompt expected")).await;
        assert!(reqs.is_empty());
        assert_eq!(a.cwd, target);
        assert_eq!(a.tools.cwd, target);
        assert!(tool_texts(&a)[0].starts_with("Working directory is now"), "{:?}", tool_texts(&a));
        let users = a.messages.iter().filter(|m| matches!(m, Message::User { .. })).count();
        assert_eq!(users, 1, "the tool's text is the model's only notice");
        std::fs::remove_dir_all(&target).ok();
    });
}

#[test]
fn a_switch_outside_the_project_asks_and_a_denial_leaves_the_directory() {
    run(async {
        let target = outside("cwd-deny");
        let script = vec![
            Ok(assistant(vec![set_cwd_call("t1", &target)], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let root = mu_testutil::repo();
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", |_| ApprovalDecision::Deny { note: Some("no".into()) }).await;
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].title.starts_with("set_cwd"), "{}", reqs[0].title);
        assert_eq!(a.cwd, root.path());
        assert_eq!(a.tools.cwd, root.path());
        assert!(tool_texts(&a)[0].starts_with("Not run: the user denied"));
        std::fs::remove_dir_all(&target).ok();
    });
}

#[test]
fn an_approved_switch_moves_the_project_so_the_new_directory_is_judged_as_the_project() {
    run(async {
        let target = outside("cwd-allow");
        let write = Block::ToolCall {
            id: "t2".into(),
            name: "write".into(),
            arguments: json!({"path": "c.txt", "content": "x\n"}),
        };
        let script = vec![
            Ok(assistant(vec![set_cwd_call("t1", &target)], StopReason::ToolUse)),
            Ok(assistant(vec![write], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let root = mu_testutil::repo();
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", |_| allow_once()).await;
        // `ask` mode asks for every write; the root moved with set_cwd, so the write is not "outside".
        assert_eq!(reqs.len(), 2, "{:?}", reqs.iter().map(|r| r.title.clone()).collect::<Vec<_>>());
        assert!(reqs[0].title.starts_with("set_cwd"), "{}", reqs[0].title);
        assert!(reqs[1].title.starts_with("write"), "{}", reqs[1].title);
        assert!(!reqs[1].reason.contains("outside"), "{}", reqs[1].reason);
        assert_eq!(a.cwd, target);
        assert_eq!(std::fs::read_to_string(target.join("c.txt")).unwrap(), "x\n");
        assert!(!root.join("c.txt").exists());
        std::fs::remove_dir_all(&target).ok();
    });
}

#[test]
fn a_switch_inside_the_project_needs_no_approval() {
    run(async {
        let root = mu_testutil::repo();
        let sub = root.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let script = vec![
            Ok(assistant(vec![set_cwd_call("t1", &sub)], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_in(script, Configs::default(), ask(), &root);
        let reqs = turn_answered(&mut a, rx, "go", |_| panic!("no prompt expected")).await;
        assert!(reqs.is_empty());
        assert_eq!(a.cwd, sub);
    });
}

#[test]
fn esc_denies_and_ends_the_turn() {
    run(async {
        let script = vec![
            Ok(assistant(vec![bash_call("t1", "touch permission-test-b")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, mut rx) = agent_run(script, Configs::default(), ask());
        let answer = tokio::task::spawn_local(async move {
            while let Some(e) = rx.recv().await {
                match e {
                    AgentEvent::Approve { reply, .. } => {
                        let _ = reply.send(ApprovalDecision::Deny { note: None });
                    }
                    AgentEvent::TurnEnd { aborted } => return aborted,
                    _ => {}
                }
            }
            false
        });
        a.turn(Some("go".to_string().into())).await;
        assert!(answer.await.unwrap(), "the turn was cancelled");
        assert_eq!(tool_texts(&a), ["Not run: the user denied this call."]);
        assert!(!std::path::Path::new("/tmp/permission-test-b").exists());
    });
}

#[test]
fn a_deny_rule_never_prompts() {
    run(async {
        let script = vec![
            Ok(assistant(vec![bash_call("t1", "git push")], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let run_cfg = RunConfig {
            permission_mode: Some(PermissionMode::Yolo),
            inherited_permissions: Some(json!({
                "mode": "yolo",
                "session": [{"tool": "bash", "pattern": "git push *", "action": "deny"}],
            })),
            ..Default::default()
        };
        let (mut a, rx) = agent_run(script, Configs::default(), run_cfg);
        let reqs = turn_answered(&mut a, rx, "go", |_| panic!("no prompt expected")).await;
        assert!(reqs.is_empty());
        assert_eq!(tool_texts(&a), ["Not run: permission rule \"git push *\" = \"deny\" for bash (this session)."]);
    });
}

#[test]
fn bash_secret_runs_once_redacts_output_and_does_not_persist() {
    run(async {
        let token = "ghp_oneTimeSecretValue98765";
        let secret_call = Block::ToolCall {
            id: "t1".into(),
            name: "bash".into(),
            arguments: json!({
                "command": "printf 'len=%d val=%s' \"${#GH_TEST_TOKEN}\" \"$GH_TEST_TOKEN\"",
                "secret": {"label": "GitHub token", "env": "GH_TEST_TOKEN"},
            }),
        };
        let followup = bash_call("t2", "printf 'after=%s' \"${GH_TEST_TOKEN:-unset}\"");
        let script = vec![
            Ok(assistant(vec![secret_call], StopReason::ToolUse)),
            Ok(assistant(vec![followup], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("done")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_run(
            script,
            Configs::default(),
            RunConfig { permission_mode: Some(PermissionMode::Yolo), ..Default::default() },
        );
        let reqs = turn_answered(&mut a, rx, "go", move |req| {
            let s = req.secret.as_ref().expect("secret request present");
            assert_eq!(s.label, "GitHub token");
            assert_eq!(s.env, "GH_TEST_TOKEN");
            assert!(req.grant.is_none());
            ApprovalDecision::Allow {
                scope: ApprovalScope::Once,
                note: None,
                patterns: None,
                model: None,
                secret: Some(mu_common::secret::Secret::new(token.into())),
            }
        })
        .await;
        assert_eq!(reqs.len(), 1, "only the secret call prompted");
        let texts = tool_texts(&a);
        assert_eq!(texts.len(), 2);
        assert!(texts[0].contains(&format!("len={}", token.len())), "{}", texts[0]);
        assert!(texts[0].contains("[REDACTED:GH_TEST_TOKEN]"), "{}", texts[0]);
        assert!(!texts[0].contains(token), "secret must be redacted from tool output: {}", texts[0]);
        assert!(texts[1].contains("after=unset"), "secret must not persist to next bash call: {}", texts[1]);
    });
}

#[test]
fn bash_secret_refuses_when_client_returns_allow_without_secret() {
    run(async {
        let secret_call = Block::ToolCall {
            id: "t1".into(),
            name: "bash".into(),
            arguments: json!({
                "command": "echo should-not-run",
                "secret": {"label": "API token", "env": "API_TOKEN"},
            }),
        };
        let script = vec![
            Ok(assistant(vec![secret_call], StopReason::ToolUse)),
            Ok(assistant(vec![Block::text("ok")], StopReason::Stop)),
        ];
        let (mut a, rx) = agent_run(
            script,
            Configs::default(),
            RunConfig { permission_mode: Some(PermissionMode::Yolo), ..Default::default() },
        );
        let _ = turn_answered(&mut a, rx, "go", |_| allow_once()).await;
        let texts = tool_texts(&a);
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("cannot prompt for a command secret"), "{}", texts[0]);
        assert!(!texts[0].contains("should-not-run"), "{}", texts[0]);
    });
}
