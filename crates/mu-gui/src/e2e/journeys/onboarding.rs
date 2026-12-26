//! First-run setup: a new profile is asked for permissions and a model before its first message goes.

use super::*;
use crate::views::onboarding::Step;

const MESSAGE: &str = "add a retry to the upload client";
const REPLY: &str = "hello from the new profile";

fn new_profile() -> Env {
    let env = Env::new("", Arc::new(|body| text_reply(if is_title_request(body) { "Retry uploads" } else { REPLY })));
    std::fs::remove_file(env.home.join("config.toml")).unwrap();
    std::fs::remove_file(env.home.join("models.toml")).unwrap();
    env
}

fn composer(app: &App, view: &Entity<SessionView>) -> String {
    app.vcx.read_entity(view, |v, cx| v.composer_text(cx))
}

/// Whether the checklist is up, and whether the row of `step` is done.
fn row(app: &App, view: &Entity<SessionView>, step: Step) -> Option<bool> {
    app.vcx.read_entity(view, |v, _| v.setup_card()?.rows.iter().find(|r| r.step == step).map(|r| r.done))
}

fn sheet(app: &App) -> Option<(&'static str, Vec<String>, bool)> {
    app.shell.read_with(&app.vcx, |s, cx| s.setup_sheet(cx))
}

fn saved(env: &Env, file: &str) -> String {
    std::fs::read_to_string(env.home.join(file)).unwrap_or_default()
}

#[gpui::test]
fn no_models_opens_sign_in_and_cancelling_returns_to_the_draft(cx: &mut TestAppContext) {
    let env = new_profile();
    std::fs::remove_file(env.home.join("auth.json")).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the checklist", |app| row(app, &view, Step::Model) == Some(false));
    app.type_text(MESSAGE);
    app.click("onboard-2");
    app.wait_for("the sign-in list", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_loaded()));
    app.press("escape");
    app.wait_for("back to the draft", |app| {
        app.shell.read_with(&app.vcx, |s, _| !s.setup_loaded()) && sheet(app).is_none()
    });
    assert_eq!(composer(&app, &view), MESSAGE);
    assert_eq!(row(&app, &view, Step::Model), Some(false));
    assert!(app.shell.read_with(&app.vcx, |s, _| s.note_text().is_empty()));
}

#[gpui::test]
fn a_new_profile_sets_up_by_keyboard_before_its_first_message_goes(cx: &mut TestAppContext) {
    let env = new_profile();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the checklist", |app| row(app, &view, Step::Permissions) == Some(false));

    // Return on an empty message reaches the checklist, and Escape goes back to typing.
    app.press("enter");
    app.press("enter");
    app.wait_for("the permission sheet", |app| sheet(app).is_some());
    app.press("escape");

    send(&mut app, MESSAGE);
    app.wait_for("the message held in the composer", |app| composer(app, &view) == MESSAGE);
    assert_eq!(row(&app, &view, Step::Model), Some(false));

    // The checklist has the keys, on the first unfinished row.
    app.press("enter");
    app.wait_for("the permission sheet", |app| sheet(app).is_some_and(|s| s.0 == "Permissions"));
    app.press("enter");
    app.wait_for("the choice saved", |app| row(app, &view, Step::Permissions) == Some(true));
    assert!(saved(&env, "config.toml").contains("mode = \"ask\""), "{}", saved(&env, "config.toml"));

    app.click("onboard-2");
    app.wait_for("the models", |app| sheet(app).is_some_and(|s| s.0 == "Choose a model" && s.2));
    app.type_text("claude-sonnet-5-5");
    app.press("enter");
    app.wait_for("the default saved", |app| row(app, &view, Step::Model) == Some(true) && sheet(app).is_none());
    assert!(saved(&env, "models.toml").contains("claude-sonnet-5-5"), "{}", saved(&env, "models.toml"));
    assert_eq!(composer(&app, &view), MESSAGE, "nothing was sent for the user");

    app.press("enter");
    app.wait_for("the reply", |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(REPLY)));
    assert_eq!(row(&app, &view, Step::Model), None, "the checklist is gone");
}

#[gpui::test]
fn a_session_only_model_is_not_saved_and_cancelling_keeps_the_message(cx: &mut TestAppContext) {
    let env = new_profile();
    let mut app = App::launch(cx);
    let sibling = app.session();
    app.wait_for("the checklist", |app| row(app, &sibling, Step::Permissions) == Some(false));
    app.press("cmd-t");
    let view = app.newest_session();
    app.wait_for("the second checklist", |app| row(app, &view, Step::Model) == Some(false));
    app.type_text(MESSAGE);

    app.click("onboard-1");
    app.wait_for("the permission sheet", |app| sheet(app).is_some());
    app.press("escape");
    assert_eq!(sheet(&app), None);
    assert!(!saved(&env, "config.toml").contains("mode"), "cancelled: nothing saved");
    assert_eq!(composer(&app, &view), MESSAGE);

    app.click("onboard-1");
    app.wait_for("the permission sheet", |app| sheet(app).is_some());
    app.click("setup-row-2");
    app.click("setup-primary");
    app.wait_for("the choice saved", |app| row(app, &view, Step::Permissions) == Some(true));
    assert!(saved(&env, "config.toml").contains("mode = \"yolo\""));

    app.click("onboard-2");
    app.wait_for("the models", |app| sheet(app).is_some_and(|s| s.2));
    app.type_text("claude-sonnet-5-5");
    app.click("setup-leading-1");
    app.wait_for("the session's model", |app| sheet(app).is_none() && row(app, &view, Step::Model) == Some(true));
    app.wait_for("the other draft's checklist", |app| row(app, &sibling, Step::Model).is_some());
    assert_eq!(row(&app, &sibling, Step::Model), Some(false));
    assert!(!saved(&env, "models.toml").contains("claude"), "{}", saved(&env, "models.toml"));
    assert_eq!(composer(&app, &view), MESSAGE);
    app.press("enter");
    app.wait_for("the reply", |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(REPLY)));
}

#[gpui::test]
fn a_saved_permission_reaches_a_draft_that_inherited_another(cx: &mut TestAppContext) {
    let env = new_profile();
    let mut app = App::launch(cx);
    let first = app.session();
    app.wait_for("the checklist", |app| row(app, &first, Step::Permissions) == Some(false));
    app.press("cmd-t");
    let second = app.newest_session();
    app.wait_for("the second checklist", |app| row(app, &second, Step::Permissions) == Some(false));
    app.click("onboard-1");
    app.wait_for("the permission sheet", |app| sheet(app).is_some());
    app.click("setup-row-0");
    app.click("setup-primary");
    app.wait_for("the choice saved", |app| row(app, &second, Step::Permissions) == Some(true));
    assert!(saved(&env, "config.toml").contains("mode = \"ask\""));
    let mode = app.vcx.read_entity(&first, |v, _| v.draft_start().expect("a draft").0.permissions);
    assert_eq!(mode.as_deref(), Some("ask"));
}

#[gpui::test]
fn a_running_agents_first_task_waits_for_setup(cx: &mut TestAppContext) {
    let env = new_profile();
    let mut app = App::launch(cx);
    let draft = app.session();
    app.wait_for("the checklist", |app| row(app, &draft, Step::Permissions) == Some(false));
    let id = env
        .start_agent(&launch::AgentStart { model: Some("anthropic/claude-sonnet-5-5".into()), ..Default::default() });
    click_only_agent(&mut app, &id);
    app.wait_for("the agent's tile", |app| {
        let view = app.newest_session();
        app.vcx.read_entity(&view, |v, _| !v.is_draft() && !v.catching_up())
    });
    let view = app.newest_session();
    send(&mut app, MESSAGE);
    app.wait_for("the message held", |app| {
        composer(app, &view) == MESSAGE && row(app, &view, Step::Permissions) == Some(false)
    });
    assert!(!app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(REPLY)));

    app.click("onboard-0");
    app.wait_for("the permission sheet", |app| sheet(app).is_some());
    app.click("setup-row-0");
    app.click("setup-primary");
    app.wait_for("the choice saved", |app| sheet(app).is_none() && row(app, &view, Step::Permissions) == Some(true));
    let notices =
        |app: &App| app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("permissions: ask").count());
    app.wait_for("the agent to apply Ask", |app| notices(app) > 0);
    app.press("enter");
    app.wait_for("the reply", |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(REPLY)));
    assert_eq!(notices(&app), 1);
}

#[gpui::test]
fn a_shown_mcp_server_is_imported(cx: &mut TestAppContext) {
    let env = new_profile();
    std::fs::write(env.home.join(".claude.json"), r#"{"mcpServers":{"web":{"type":"http","url":"https://web.test"}}}"#)
        .unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the servers found", |app| row(app, &view, Step::Mcp) == Some(false));
    let at =
        app.vcx.read_entity(&view, |v, _| v.setup_card().and_then(|c| c.rows.iter().position(|r| r.step == Step::Mcp)));
    app.click(["onboard-0", "onboard-1", "onboard-2", "onboard-3", "onboard-4"][at.expect("the row")]);
    app.wait_for("the import sheet", |app| sheet(app).is_some_and(|s| s.0 == "Import settings"));
    let server = sheet(&app).and_then(|s| s.1.iter().position(|r| r == "web")).expect("web is listed");
    app.click(["setup-row-0", "setup-row-1", "setup-row-2", "setup-row-3"][server]);
    app.click("setup-primary");
    app.wait_for("the server added", |_| saved(&env, "mcp.json").contains("web.test"));
    assert!(app.shell.read_with(&app.vcx, |s, _| s.note_text().is_empty()));
}

#[gpui::test]
fn an_existing_profile_whose_model_cannot_be_reached_keeps_the_message_and_offers_a_fix(cx: &mut TestAppContext) {
    let env = Env::new("", Arc::new(|_| text_reply(REPLY)));
    std::fs::write(env.home.join("models.toml"), "[sets.main]\ndefault = \"openai/gpt-5\"\n").unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, MESSAGE);
    app.wait_for("the fix", |app| row(app, &view, Step::Model) == Some(false));
    assert_eq!(row(&app, &view, Step::Permissions), None, "not first-run setup");
    assert_eq!(composer(&app, &view), MESSAGE);
}
