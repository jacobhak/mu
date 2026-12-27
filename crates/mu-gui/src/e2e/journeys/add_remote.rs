//! `Add Remote…` in a draft's host pop-up.

use super::*;
use crate::places::DraftHost;
use crate::views::session::row_id;
use mu_base::config::Configs;

const MESSAGE: &str = "add a retry to the upload client";

/// The app with a message typed in its draft, once the configured remote is listed.
fn draft_with_message(cx: &mut TestAppContext) -> (App, Entity<SessionView>) {
    let mut app = App::launch(cx);
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    let view = app.session();
    app.type_text(MESSAGE);
    (app, view)
}

fn form(app: &App) -> Option<(String, String, Option<String>)> {
    app.shell.read_with(&app.vcx, |s, cx| s.add_remote_form(cx))
}

/// The host pop-up's shortcut, up (which wraps to its last row, `Add Remote…`) and Return.
fn open_by_keyboard(app: &mut App) {
    app.press("cmd-shift-o");
    app.press("up");
    app.press("enter");
    app.wait_for("the form", |app| form(app).is_some());
}

fn fill(app: &mut App, name: &str, host: &str) {
    app.type_text(name);
    app.press("tab");
    app.type_text(host);
}

fn draft_host(app: &App, view: &Entity<SessionView>) -> DraftHost {
    app.vcx.read_entity(view, |v, _| v.draft_place().expect("a draft").0)
}

fn composer(app: &App, view: &Entity<SessionView>) -> String {
    app.vcx.read_entity(view, |v, cx| v.composer_text(cx))
}

fn configured(env: &Env, name: &str) -> Option<String> {
    Configs::load_in(&env.home()).mu.remote.get(name).map(|r| r.host.clone())
}

#[gpui::test]
fn a_remote_added_by_keyboard_is_saved_listed_and_selected_and_the_message_stays(cx: &mut TestAppContext) {
    let env = remote_env();
    let (mut app, view) = draft_with_message(cx);
    open_by_keyboard(&mut app);
    fill(&mut app, "there", "box");
    app.press("shift-tab");
    app.press("tab");
    app.press("enter");
    let there = DraftHost::Remote("there".into());
    app.wait_for("the new remote to be selected", |app| draft_host(app, &view) == there);
    assert_eq!(form(&app), None);
    assert_eq!(configured(&env, "there").as_deref(), Some("box"));
    assert_eq!(composer(&app, &view), MESSAGE);
}

#[gpui::test]
fn a_remote_that_does_not_answer_keeps_the_form_and_can_be_tried_again(cx: &mut TestAppContext) {
    let env = remote_env();
    let (mut app, view) = draft_with_message(cx);
    let offline = env.home.join("offline");
    std::fs::write(&offline, "").unwrap();
    open_by_keyboard(&mut app);
    fill(&mut app, "there", "box");
    app.press("enter");
    app.wait_for("the failure", |app| form(app).is_some_and(|f| f.2.is_some()));
    let (name, host, error) = form(&app).unwrap();
    assert_eq!((name.as_str(), host.as_str()), ("there", "box"), "what was typed stays");
    let error = error.unwrap();
    assert!(error.contains("Saved there") && error.contains("no route to host"), "{error}");
    assert_eq!(configured(&env, "there").as_deref(), Some("box"), "saved before it is checked");
    assert_eq!(draft_host(&app, &view), DraftHost::Local);
    assert_eq!(composer(&app, &view), MESSAGE);

    std::fs::remove_file(&offline).unwrap();
    app.click("setup-primary");
    let there = DraftHost::Remote("there".into());
    app.wait_for("the new remote to be selected", |app| draft_host(app, &view) == there);
    assert_eq!(composer(&app, &view), MESSAGE);
}

#[gpui::test]
fn cancelling_add_remote_keeps_the_draft_and_an_existing_name_is_not_overwritten(cx: &mut TestAppContext) {
    let env = remote_env();
    let (mut app, view) = draft_with_message(cx);
    app.click("place-host");
    let last = app.vcx.read_entity(&view, |v, _| v.place_rows()).len() - 1;
    app.wait_for("the host pop-up", |app| app.bounds(row_id(last)).is_some());
    app.click(row_id(last));
    app.wait_for("the form", |app| form(app).is_some());
    app.type_text("there");
    app.press("escape");
    assert_eq!(form(&app), None);
    assert_eq!(configured(&env, "there"), None);
    assert_eq!(draft_host(&app, &view), DraftHost::Local);
    app.type_text("!");
    assert_eq!(composer(&app, &view), format!("{MESSAGE}!"), "the composer has the keys again");

    open_by_keyboard(&mut app);
    fill(&mut app, "here", "box");
    app.press("enter");
    app.wait_for("the refusal", |app| form(app).is_some_and(|f| f.2.is_some()));
    assert!(form(&app).unwrap().2.unwrap().contains("already a remote"));
    assert_eq!(configured(&env, "here").as_deref(), Some("here"));
    app.click("setup-leading-0");
    assert_eq!(form(&app), None);
    assert_eq!(composer(&app, &view), format!("{MESSAGE}!"));
}
