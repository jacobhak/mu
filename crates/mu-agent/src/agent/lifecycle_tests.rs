//! The `archive` tool and what may grant it, over scripted turns.

use super::*;
use crate::testing::{agent_in, assistant, results, tmp_dir};
use mu_base::config::Configs;
use mu_base::lifecycle::{Actor, ArchiveOrigin, Membership};
use mu_base::message::Block;
use mu_provider::provider::types::ProviderError;
use mu_session::session::lifecycle::Store;
use mu_testutil::block_on_local as run;
use mu_tools::context::Context;
use serde_json::json;
use std::path::Path;

type Script = Vec<Result<Message, ProviderError>>;

fn archive(action: &str) -> Result<Message, ProviderError> {
    let call = Block::ToolCall { id: "a1".into(), name: "archive".into(), arguments: json!({"action": action}) };
    Ok(assistant(vec![call], StopReason::ToolUse))
}

fn done() -> Result<Message, ProviderError> {
    Ok(assistant(vec![Block::text("done")], StopReason::Stop))
}

fn interactive(script: Script, cwd: &Path) -> Agent {
    let (mut a, rx) = agent_in(script, Configs::default(), RunConfig::default(), cwd);
    // Events are not read; dropping the receiver only makes sends fail.
    drop(rx);
    a.enable_lifecycle();
    a
}

fn membership(a: &Agent) -> Membership {
    let path = &a.session.as_ref().unwrap().path;
    Store::new(Home::from_env()).load(path).unwrap().0.membership
}

fn archived_by_agent(m: &Membership) -> bool {
    matches!(m, Membership::Archived { origin: ArchiveOrigin::Filed { by: Actor::Agent, .. }, .. })
}

/// A skill under `root/<unique name>` that grants archiving.
fn skill(root: &Path, name: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), "---\ndescription: ships it\ngrants: archive\n---\nShip it.\n").unwrap();
}

fn invocation(cwd: &Path, name: &str) -> UserInput {
    let text = Context::load_for(cwd, &Configs::default()).skill_prompt(name, "").unwrap();
    UserInput { text, command: Some(format!("/skill:{name}")), ..Default::default() }
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

#[test]
fn an_offer_is_published_after_a_successful_turn() {
    run(async {
        let mut a = interactive(vec![archive("offer"), done()], &tmp_dir());
        a.turn(Some("finish up".into())).await;
        assert!(a.tool_defs().iter().any(|d| d.name == "archive"));
        assert!(!results(&a)[0].0, "{:?}", results(&a));
        assert!(matches!(membership(&a), Membership::Active { offer: Some(_) }));
    });
}

#[test]
fn archive_without_a_grant_is_refused() {
    run(async {
        let mut a = interactive(vec![archive("archive"), done()], &tmp_dir());
        a.turn(Some("full send, then archive".into())).await;
        let (is_error, text) = results(&a).remove(0);
        assert!(is_error && text.contains("offer"), "{text}");
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

#[test]
fn a_trusted_invocation_lets_the_agent_archive() {
    run(async {
        let name = unique("ship");
        let cwd = tmp_dir();
        let mut a = interactive(vec![archive("archive"), done()], &cwd);
        skill(&mu_common::paths::profile_home().join("skills"), &name);
        a.turn(Some(invocation(&cwd, &name))).await;
        assert!(!results(&a)[0].0, "{:?}", results(&a));
        assert!(archived_by_agent(&membership(&a)), "{:?}", membership(&a));
    });
}

#[test]
fn a_project_skill_or_altered_text_does_not_grant() {
    run(async {
        let (project, user, cwd) = (unique("local"), unique("ship"), tmp_dir());
        skill(&cwd.join(".mu/skills"), &project);
        let mut a = interactive(vec![archive("archive"), done(), archive("archive"), done()], &cwd);
        skill(&mu_common::paths::profile_home().join("skills"), &user);
        a.turn(Some(invocation(&cwd, &project))).await;
        let mut altered = invocation(&cwd, &user);
        altered.text.push_str("\nand more");
        a.turn(Some(altered)).await;
        assert!(results(&a).iter().all(|(is_error, _)| *is_error), "{:?}", results(&a));
        assert!(matches!(membership(&a), Membership::Active { .. }));
    });
}

#[test]
fn a_user_command_grants_unless_a_project_one_shadows_it() {
    run(async {
        mu_testutil::home();
        let (name, cwd) = (unique("ship"), tmp_dir());
        let write = |root: std::path::PathBuf| {
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(format!("{name}.md")), "---\ngrants: archive\n---\nShip it.").unwrap();
        };
        write(mu_common::paths::profile_home().join("commands"));
        let input = UserInput { text: "Ship it.".into(), command: Some(format!("/{name}")), ..Default::default() };
        let grants = || {
            let command = input.command.as_deref().unwrap();
            mu_tools::context::invocation_grants_archive(&cwd, &Configs::default(), command, &input.text)
        };
        assert!(grants());
        write(cwd.join(".mu/commands"));
        assert!(!grants(), "the project's file is the one that was expanded");
    });
}

#[test]
fn a_failed_turn_archives_nothing() {
    run(async {
        let truncated = Ok(assistant(vec![Block::text("cut")], StopReason::Length));
        let mut a = interactive(vec![archive("offer"), truncated], &tmp_dir());
        a.turn(Some("finish up".into())).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

/// An interactive agent that was offered to archive while a background job was running, so the
/// turn's outcome waits for the wake that delivers the job.
async fn deferred(script: Script, cfg: Configs) -> Agent {
    let (mut a, rx) = agent_in(script, cfg, RunConfig::default(), tmp_dir());
    drop(rx);
    a.enable_jobs();
    a.enable_lifecycle();
    let cancel = CancellationToken::new();
    let started = a.run_tool("j1", "bash", json!({"command": "sleep 30", "async": true}), &cancel).await;
    assert!(!started.is_error, "{}", started.text);
    a.turn(Some("finish up".into())).await;
    a
}

/// Cancels the job and runs the turn its result wakes.
async fn wake_on_cancelled_job(a: &mut Agent) {
    let jobs = a.tools.jobs.clone().unwrap();
    jobs.kill(None);
    mu_testutil::wait_until("the cancelled job's result", || jobs.has_undelivered()).await;
    a.turn(None).await;
}

#[test]
fn an_offer_waits_for_the_wake_that_delivers_the_job() {
    run(async {
        let mut a = deferred(vec![archive("offer"), done(), done()], Configs::default()).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
        wake_on_cancelled_job(&mut a).await;
        assert!(matches!(membership(&a), Membership::Active { offer: Some(_) }));
    });
}

#[test]
fn a_truncated_turn_with_a_running_job_drops_the_offer() {
    run(async {
        let truncated = Ok(assistant(vec![Block::text("cut")], StopReason::Length));
        let mut a = deferred(vec![archive("offer"), truncated, done()], Configs::default()).await;
        wake_on_cancelled_job(&mut a).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

#[test]
fn a_wake_the_backend_fails_to_start_does_not_settle_on_the_earlier_reply() {
    run(async {
        let dir = tmp_dir();
        let codex = dir.join("fake-codex");
        mu_testutil::write_executable(
            &codex,
            r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
    *'"method":"thread/start"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"t"}}}\n' "$id" ;;
    *'"method":"turn/start"'*) printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-1,"message":"refused"}}\n' "$id" ;;
  esac
done
"#,
        );
        let mut cfg = Configs::default();
        cfg.mu.codex.enabled = true;
        cfg.mu.codex.command = Some(codex.display().to_string());
        let mut a = deferred(vec![archive("offer"), done()], cfg).await;
        a.model.model = ModelSpec::codex("gpt-test");
        wake_on_cancelled_job(&mut a).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

#[test]
fn a_wake_whose_admission_fails_keeps_its_input() {
    run(async {
        let (mut a, rx) = agent_in(vec![archive("offer"), done()], Configs::default(), RunConfig::default(), tmp_dir());
        drop(rx);
        a.enable_jobs();
        a.enable_notify();
        a.enable_lifecycle();
        a.turn(Some("finish up".into())).await;
        assert!(matches!(membership(&a), Membership::Active { offer: Some(_) }));
        // Waking an offered session rewrites its record; a directory in its place refuses that.
        let record = Home::from_env().profile_home().join("session-state").join(format!("{}.json", a.session_id()));
        std::fs::remove_file(&record).unwrap();
        std::fs::create_dir(&record).unwrap();
        let id = a.session_id();
        mu_session::session::inbox::enqueue(&id, "steward", "say PONG").unwrap();
        let entries = a.messages.len();
        a.turn(None).await;
        assert_eq!(a.messages.len(), entries);
        assert_eq!(mu_session::session::inbox::pending(&id).len(), 1);
    });
}

#[test]
fn a_later_tool_call_withdraws_it() {
    run(async {
        let more = Ok(assistant(vec![crate::testing::call("b1", "bash")], StopReason::ToolUse));
        let mut a = interactive(vec![archive("offer"), more, done()], &tmp_dir());
        a.turn(Some("finish up".into())).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

#[test]
fn queued_input_withdraws_it() {
    run(async {
        let mut a = interactive(vec![archive("offer"), done(), done()], &tmp_dir());
        let follow = Command::FollowUp("one more thing".into());
        assert!(inbox_cmd(follow, None, &a.ports.inbox, &a.ports.events).is_ok());
        a.turn(Some("finish up".into())).await;
        assert!(matches!(membership(&a), Membership::Active { offer: None }));
    });
}

#[test]
fn a_run_nobody_drives_is_not_offered_the_tool() {
    run(async {
        let (mut a, _rx) = agent_in(vec![done()], Configs::default(), RunConfig::default(), tmp_dir());
        a.turn(Some("hi".into())).await;
        assert!(a.tool_defs().iter().all(|d| d.name != "archive"));
    });
}

#[test]
fn a_resumed_print_run_stays_out_of_session_lists_until_used_interactively() {
    use mu_base::lifecycle::{ListArgs, Scope};

    run(async {
        let cwd = tmp_dir();
        let (mut first, _rx) = agent_in(vec![done()], Configs::default(), RunConfig::default(), &cwd);
        let store = Store::new(Home::from_env());
        let listed = |id: &str| {
            let args = ListArgs { scope: Scope::All, query: id.to_string(), cursor: None };
            store.list(&args).unwrap().rows.into_iter().any(|r| r.id.0 == id)
        };
        first.turn(Some("first print turn".into())).await;
        let path = first.session.as_ref().unwrap().path.clone();
        let id = first.session_id();
        drop(first);
        assert!(store.current_row(&path).is_none() && !listed(&id));

        let (mut resumed, _rx) = agent_in(vec![done()], Configs::default(), RunConfig::default(), &cwd);
        assert!(resumed.load_session(&path).await);
        resumed.turn(Some("second print turn".into())).await;
        drop(resumed);
        assert!(
            store.current_row(&path).is_none() && !listed(&id),
            "resuming a print-run session with another print run must keep it out of lists"
        );

        let mut user = interactive(vec![done()], &cwd);
        assert!(user.load_session(&path).await);
        user.turn(Some("taken over interactively".into())).await;
        drop(user);
        assert!(store.current_row(&path).is_some() && listed(&id));
    });
}
