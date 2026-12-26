use super::keys::tests::{press, test_app_with_commands, transcript_text};
use super::*;
use crate::host::permissions::PERMISSIONS_SET_MODE;
use crate::host::{Answer, HostInfo, Pushed, Reply};
use crate::text::line::line_text;
use crate::widgets::overlay::OverlayEvent;
use crate::widgets::select::SelectView;
use crossterm::event::{KeyCode, KeyModifiers};
use mu_front::host::onboarding::{Issue, ModelReadiness, READINESS, Readiness, SET_DEFAULT};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

type Calls = Rc<RefCell<Vec<(String, Value)>>>;

/// Answers each call from its queue (the last answer repeats) and records the calls.
struct Fake {
    info: HostInfo,
    calls: Calls,
    replies: RefCell<HashMap<&'static str, VecDeque<Reply>>>,
}

impl Host for Fake {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, name: &str, args: Value) -> Answer {
        self.calls.borrow_mut().push((name.to_string(), args));
        let mut replies = self.replies.borrow_mut();
        let reply = replies.get_mut(name).and_then(|q| if q.len() > 1 { q.pop_front() } else { q.front().cloned() });
        Answer::Ready(reply.unwrap_or_else(|| Err(format!("the host has no call {name}"))))
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        None
    }
}

fn app_with(replies: Vec<(&'static str, Vec<Reply>)>) -> (App, UnboundedReceiver<Command>, Calls) {
    let history = std::env::temp_dir().join(format!("mu-onboarding-{}", uuid::Uuid::new_v4())).join("history.jsonl");
    let (mut app, cmds) = test_app_with_commands(history);
    let calls = Calls::default();
    let replies = replies.into_iter().map(|(n, r)| (n, r.into())).collect();
    app.host = Rc::new(Fake { info: HostInfo::default(), calls: calls.clone(), replies: RefCell::new(replies) });
    (app, cmds, calls)
}

fn readiness(new_profile: bool, permission_required: bool, model: ModelReadiness) -> Reply {
    let default_model = None;
    let r = Readiness {
        new_profile,
        permission_required,
        permissions_flag: None,
        saved_permission: None,
        default_model,
        model,
    };
    Ok(serde_json::to_value(r).unwrap())
}

fn ready(selector: &str) -> ModelReadiness {
    ModelReadiness::Ready { selector: selector.into() }
}

fn blocked() -> ModelReadiness {
    ModelReadiness::Blocked { issue: Issue::SignIn, provider: Some("p".into()), message: "Sign in to p.".into() }
}

fn type_text(app: &mut App, s: &str) {
    for c in s.chars() {
        app.on_terminal(press(KeyCode::Char(c), KeyModifiers::NONE));
    }
}

fn key(app: &mut App, code: KeyCode) {
    app.on_terminal(press(code, KeyModifiers::NONE));
}

fn screen(app: &App) -> String {
    let dialog = app.dialogs.shown.as_ref().and_then(|o| o.select());
    let lines = dialog.map(|sel| sel.render(120, 60, &app.keys).0).unwrap_or_default();
    lines.iter().chain(&app.onboarding_bar(120)).map(line_text).collect::<Vec<_>>().join("\n")
}

fn prompts(cmds: &mut UnboundedReceiver<Command>) -> (Vec<String>, Vec<Command>) {
    let mut sent = Vec::new();
    let mut other = Vec::new();
    while let Ok(c) = cmds.try_recv() {
        match c {
            Command::Prompt(p) | Command::Steer(p) | Command::FollowUp(p) => sent.push(p.text),
            c => other.push(c),
        }
    }
    (sent, other)
}

fn count(calls: &Calls, name: &str) -> usize {
    calls.borrow().iter().filter(|(n, _)| n == name).count()
}

#[test]
fn a_returning_profile_sends_at_once_and_is_checked_only_once() {
    let (mut app, mut cmds, calls) = app_with(vec![(READINESS, vec![readiness(false, false, ready("p/m"))])]);
    app.onboarding_start();
    app.agent.status.model_id = "p/m".into();
    type_text(&mut app, "hello");
    key(&mut app, KeyCode::Enter);
    assert!(app.dialogs.shown.is_none());
    assert_eq!(prompts(&mut cmds).0, ["hello"]);
    assert_eq!(count(&calls, READINESS), 1);
}

#[test]
fn a_session_model_other_than_the_checked_one_is_checked_before_the_first_prompt() {
    let checks = vec![readiness(false, false, ready("p/m")), readiness(false, false, blocked())];
    let (mut app, mut cmds, calls) = app_with(vec![(READINESS, checks)]);
    app.onboarding_start();
    app.agent.status.model_id = "p/resumed".into();
    type_text(&mut app, "hello");
    key(&mut app, KeyCode::Enter);
    assert_eq!(calls.borrow()[1].1, json!({"selector": "p/resumed"}));
    assert!(prompts(&mut cmds).0.is_empty());
    let s = screen(&app);
    assert!(s.contains("Sign in to p.") && s.contains("saved question: hello"), "{s}");
    assert!(app.prompt.composer.is_empty(), "typed commands are not appended to the question");
}

#[test]
fn a_new_profile_chooses_permissions_and_a_model_before_the_question_returns() {
    let checks = vec![
        readiness(true, true, ModelReadiness::NoModel),
        readiness(true, true, ModelReadiness::NoModel),
        readiness(true, true, ModelReadiness::NoModel),
        readiness(true, false, ready("p/m")),
    ];
    let (mut app, mut cmds, calls) = app_with(vec![
        (READINESS, checks),
        (PERMISSIONS_SET_MODE, vec![Ok(Value::Null)]),
        (crate::host::models::IMPORT_OFFERS, vec![Ok(json!([]))]),
        (crate::host::mcp::MCP_SERVERS, vec![Ok(json!({"servers": [], "warnings": [], "found": []}))]),
        (SET_DEFAULT, vec![Ok(Value::Null)]),
    ]);
    app.onboarding_start();
    assert!(screen(&app).contains("What may mu do without asking?"), "{}", screen(&app));

    // Esc pauses; the question is kept apart from the composer; Enter on an empty line resumes.
    key(&mut app, KeyCode::Esc);
    type_text(&mut app, "my question");
    key(&mut app, KeyCode::Enter);
    assert!(screen(&app).contains("What may mu do"), "submitting reopens setup: {}", screen(&app));
    key(&mut app, KeyCode::Esc);
    assert!(app.prompt.composer.is_empty());
    let s = screen(&app);
    assert!(s.contains("saved question: my question") && s.contains("Enter on an empty line resumes"), "{s}");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter); // "Ask first"
    assert!(screen(&app).contains("Set up a model"), "{}", screen(&app));
    assert_eq!(count(&calls, PERMISSIONS_SET_MODE), 1);

    app.dialogs.shown = None;
    app.on_overlay_event(OverlayEvent::SetModel("p/m".into()));
    assert!(screen(&app).contains("Use p/m from now on?"), "{}", screen(&app));
    key(&mut app, KeyCode::Enter); // save as default

    let (sent, other) = prompts(&mut cmds);
    assert!(sent.is_empty(), "nothing is sent without Enter: {sent:?}");
    assert!(matches!(other.as_slice(), [Command::SetPermissionMode(_), Command::SetModel(m)] if m == "p/m"));
    assert_eq!(count(&calls, SET_DEFAULT), 1);
    assert_eq!(app.prompt.composer.text(), "my question");
    app.agent.status.model_id = "p/m".into();
    key(&mut app, KeyCode::Enter);
    assert_eq!(prompts(&mut cmds).0, ["my question"]);
}

#[test]
fn a_new_profile_started_with_permissions_saves_the_choice_but_keeps_the_flag_for_this_run() {
    let mut reply = readiness(true, true, ModelReadiness::NoModel).unwrap();
    reply["permissions_flag"] = json!("yolo");
    let (mut app, mut cmds, calls) = app_with(vec![
        (READINESS, vec![Ok(reply)]),
        (PERMISSIONS_SET_MODE, vec![Ok(Value::Null)]),
        (crate::host::models::IMPORT_OFFERS, vec![Ok(json!([]))]),
        (crate::host::mcp::MCP_SERVERS, vec![Ok(json!({"servers": [], "warnings": [], "found": []}))]),
    ]);
    app.onboarding_start();
    let s = screen(&app).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(s.contains("What may mu do without asking?"), "{s}");
    assert!(s.contains("This run keeps --permissions yolo. Choose for future runs."), "{s}");
    let picker = app.dialogs.shown.as_ref().and_then(|o| o.select()).unwrap();
    let narrow = picker.render(50, 20, &app.keys).0.iter().map(line_text).collect::<Vec<_>>().join("\n");
    assert!(narrow.contains("project edits and web fetches"), "{narrow}");
    assert!(narrow.contains("any edit or command"), "{narrow}");

    key(&mut app, KeyCode::Enter); // "Ask first"
    let saved: Vec<Value> =
        calls.borrow().iter().filter(|(n, _)| n == PERMISSIONS_SET_MODE).map(|(_, a)| a.clone()).collect();
    assert_eq!(saved, [json!({"mode": "ask"})]);
    assert!(screen(&app).contains("Set up a model"), "{}", screen(&app));
    let other = prompts(&mut cmds).1;
    assert!(other.is_empty(), "the running mode is untouched");
}

#[test]
fn session_only_choice_saves_no_default() {
    let none = || readiness(false, false, ModelReadiness::NoModel);
    let checks = vec![none(), none(), readiness(false, false, ready("p/m"))];
    let (mut app, mut cmds, calls) = app_with(vec![(READINESS, checks)]);
    app.onboarding_start();
    assert!(app.dialogs.shown.is_none(), "a returning profile is asked only when it sends");
    type_text(&mut app, "q");
    key(&mut app, KeyCode::Enter);
    let s = screen(&app);
    assert!(s.contains("Set up a model") && !s.contains("without asking"), "{s}");
    app.dialogs.shown = None;
    app.on_overlay_event(OverlayEvent::SetModel("p/m".into()));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(count(&calls, SET_DEFAULT), 0);
    let (sent, other) = prompts(&mut cmds);
    assert!(sent.is_empty() && matches!(other.as_slice(), [Command::SetModel(m)] if m == "p/m"));
    assert_eq!(app.prompt.composer.text(), "q");
}

#[test]
fn an_older_host_keeps_the_question_while_a_model_is_chosen_for_the_session() {
    let (mut app, mut cmds, calls) = app_with(vec![]);
    app.onboarding_start();
    type_text(&mut app, "q");
    key(&mut app, KeyCode::Enter);
    assert!(screen(&app).contains("Set up a model") && app.prompt.composer.is_empty(), "{}", screen(&app));
    app.dialogs.shown = None;
    app.on_overlay_event(OverlayEvent::SetModel("p/m".into()));
    assert!(matches!(prompts(&mut cmds).1.as_slice(), [Command::SetModel(m)] if m == "p/m"));
    assert_eq!(app.prompt.composer.text(), "q");
    assert_eq!(count(&calls, READINESS), 1, "an older host is not asked again");
    assert!(!transcript_text(&app).contains("cannot check"));
}

#[test]
fn confirming_an_import_sends_its_preview_and_a_refusal_shows_a_fresh_offer() {
    use crate::host::models::{IMPORT_MODELS, IMPORT_OFFERS};
    let offer = |id: &str| Ok(json!([{"source":"pi", "lines":[id], "models_path":"models.toml", "preview":id}]));
    let (mut app, _, calls) = app_with(vec![
        (READINESS, vec![readiness(true, false, ModelReadiness::NoModel)]),
        (IMPORT_OFFERS, vec![offer("first"), offer("replacement")]),
        (IMPORT_MODELS, vec![Err("changed".into())]),
    ]);
    app.onboarding_start();
    assert!(screen(&app).contains("Copy from pi"));
    key(&mut app, KeyCode::Enter);
    assert!(calls.borrow().contains(&(IMPORT_MODELS.into(), json!({"source":"pi", "preview":"first"}))));
    assert!(screen(&app).contains("replacement"));
    assert_eq!(count(&calls, IMPORT_MODELS), 1);
}

#[test]
fn runtime_login_happens_in_the_host_shell_not_in_mu() {
    for (provider, command) in
        [("claude-code", "claude auth login"), ("antigravity", "antigravity"), ("codex", "codex login")]
    {
        let problem = ModelReadiness::Blocked {
            issue: Issue::SignIn,
            provider: Some(provider.into()),
            message: format!("Run {command} on this host."),
        };
        let checks = vec![readiness(false, false, ready("p/m")), readiness(false, false, problem)];
        let (mut app, mut cmds, _) = app_with(vec![(READINESS, checks)]);
        app.onboarding_start();
        app.agent.status.model_id = format!("{provider}/m");
        type_text(&mut app, "hello");
        key(&mut app, KeyCode::Enter);
        let s = screen(&app);
        assert!(s.contains(command) && s.contains("Try again") && !s.contains("Sign in"), "{s}");
        assert!(prompts(&mut cmds).0.is_empty());
    }
}

#[test]
fn commands_that_start_a_task_wait_for_setup_and_return_as_typed() {
    for (typed, expanded) in [
        ("/plan inspect project", json!({"Mode": {"name": "plan", "prompt": "inspect project"}})),
        ("/skill:x now", json!({"Prompt": "the skill's text"})),
        ("/review the diff", Value::Null),
        ("/deliver 3", Value::Null),
    ] {
        let (mut app, mut cmds, _) = app_with(vec![
            (READINESS, vec![readiness(true, true, ready("p/m"))]),
            (PERMISSIONS_SET_MODE, vec![Ok(Value::Null)]),
            (crate::host::models::IMPORT_OFFERS, vec![Ok(json!([]))]),
            (crate::host::mcp::MCP_SERVERS, vec![Ok(json!({"servers": [], "warnings": [], "found": []}))]),
            (crate::host::completion::EXPAND, vec![Ok(expanded)]),
        ]);
        app.agent.status.model_id = "p/m".into();
        app.onboarding_start();
        key(&mut app, KeyCode::Esc);
        type_text(&mut app, typed);
        key(&mut app, KeyCode::Enter);
        let other = prompts(&mut cmds);
        assert!(other.0.is_empty() && other.1.is_empty(), "{typed} ran before setup");
        assert!(screen(&app).contains("Ask first"), "{typed}: {}", screen(&app));
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.prompt.composer.text(), typed);
        assert!(prompts(&mut cmds).0.is_empty());
    }
}

#[test]
fn a_held_command_runs_once_the_check_passes() {
    let checks = vec![readiness(false, false, ready("p/m")), readiness(false, false, ready("p/other"))];
    let mode = json!({"Mode": {"name": "plan", "prompt": "inspect"}});
    let (mut app, mut cmds, _) = app_with(vec![(READINESS, checks), (crate::host::completion::EXPAND, vec![Ok(mode)])]);
    app.onboarding_start();
    app.agent.status.model_id = "p/other".into();
    type_text(&mut app, "/plan inspect");
    key(&mut app, KeyCode::Enter);
    let (sent, other) = prompts(&mut cmds);
    assert!(sent.is_empty(), "{sent:?}");
    assert!(matches!(other.as_slice(), [Command::Mode { name, .. }] if name == "plan"));
}

#[test]
fn the_model_that_arrives_after_start_up_is_checked_once_permissions_are_saved() {
    let checks = vec![readiness(true, true, ModelReadiness::NoModel), readiness(true, false, ready("p/flag"))];
    let (mut app, mut cmds, calls) = app_with(vec![
        (READINESS, checks),
        (PERMISSIONS_SET_MODE, vec![Ok(Value::Null)]),
        (crate::host::models::IMPORT_OFFERS, vec![Ok(json!([]))]),
        (crate::host::mcp::MCP_SERVERS, vec![Ok(json!({"servers": [], "warnings": [], "found": []}))]),
    ]);
    app.onboarding_start();
    let status = mu_base::events::StatusSnapshot { model_id: "p/flag".into(), ..Default::default() };
    app.on_agent(AgentEvent::Status(status));
    key(&mut app, KeyCode::Enter); // "Ask first"
    assert!(app.dialogs.shown.is_none(), "{}", screen(&app));
    let asked: Vec<Value> = calls.borrow().iter().filter(|(n, _)| n == READINESS).map(|(_, a)| a.clone()).collect();
    assert_eq!(asked[1], json!({"selector": "p/flag"}));
    assert!(!prompts(&mut cmds).1.iter().any(|c| matches!(c, Command::SetModel(_))));
}

#[test]
fn a_failed_check_keeps_the_question_for_a_retry() {
    let checks = vec![readiness(false, false, ready("p/m")), Err("connection lost".into())];
    let (mut app, mut cmds, _) = app_with(vec![(READINESS, checks)]);
    app.onboarding_start();
    app.agent.status.model_id = "p/other".into();
    type_text(&mut app, "q");
    key(&mut app, KeyCode::Enter);
    assert!(transcript_text(&app).contains("connection lost"));
    assert!(screen(&app).contains("saved question: q"));
    assert!(prompts(&mut cmds).0.is_empty());
}
