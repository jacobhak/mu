//! The user's journeys through the real app. One test each.

use super::*;
use gpui::TestAppContext;

/// The fake model: a prompt that says `run it` calls `bash` (which asks), the result of a call is answered, and
/// anything else gets a greeting.
fn model() -> Say {
    Arc::new(|body: &str| {
        // The body holds the whole conversation: a call is wanted while the `run it` prompts outnumber the results.
        let wanted = body.matches("\"text\":\"run it").count();
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < wanted {
            tool_reply(&format!("t{wanted}"), "bash", &json!({"command": "echo e2e-ran > made-by-the-test"}))
        } else if results > 0 && body.matches("the terminal said it").count() < results {
            text_reply("the terminal said it")
        } else {
            text_reply("hello from the fake")
        }
    })
}

fn env() -> Env {
    Env::new("[permissions]\nmode = \"ask\"\n", model())
}

/// Sends `text` from the composer.
fn send(app: &mut App, text: &str) {
    app.type_text(text);
    app.press("enter");
}

#[gpui::test]
fn launch_message_reply_approval_and_quit_leave_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the tile to attach to its agent", |app| app.vcx.read_entity(&view, |v, _| v.ready()));
    // a first message, and the streamed reply
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one agent runs");

    // a call that asks: answered by key
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    // `y` highlights Allow once, Enter chooses it
    app.press("y enter");
    app.wait_for("the result", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the terminal said it"))
    });
    assert!(env.work.path().join("made-by-the-test").exists(), "the approved call ran in the tile's directory");

    // quit with a request waiting: the alert asks, and Stop Agents and Quit stops the agent
    send(&mut app, "run it");
    app.wait_for("the second approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("cmd-q");
    app.wait_for("the quit alert", |app| app.vcx.has_pending_prompt());
    app.vcx.simulate_prompt_answer("Stop Agents and Quit");
    app.wait_for("mu agent list to be empty after Stop Agents and Quit", |_| env.agents().is_empty());
    let started = launch::Started::load(&launch::Started::path());
    assert!(started.ids().is_empty(), "started.json forgot the agent: {:?}", started.ids());
}

#[gpui::test]
fn the_agent_list_filters_confirms_and_terminates(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the tile to attach to its agent", |app| app.vcx.read_entity(&view, |v, _| v.ready()));
    // a second agent, started as the app starts one
    launch::start_agent(&env.mu, env.work.path()).expect("a second agent");
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).expect("the agent list is in the first tab");
    app.wait_for("both agents in the list", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown().len() == 2));

    // the list takes the keys: Ctrl+X Left moves the focus from the session to the bar on its left
    app.press("ctrl-x left");
    app.wait_for("the list to have the focus", |app| app.vcx.update(|w, cx| list.read(cx).has_focus(w)));

    // `/` opens Find and is not part of the filter; a filter that holds nothing hides the rows; Esc brings them back
    app.press("/");
    app.press("z z");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 0);
    app.press("backspace backspace");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 2, "Backspace undoes the filter");
    app.press("z escape");
    assert_eq!(app.vcx.read_entity(&list, |l, _| l.agents_shown().len()), 2, "Esc leaves Find with the rows back");

    // `S` asks, `y` terminates the selected agent
    let selected = app.vcx.read_entity(&list, |l, _| l.agents_shown()[l.agents_state().at].clone());
    app.press("shift-s");
    assert!(
        matches!(app.vcx.read_entity(&list, |l, _| l.agents_state().mode.clone()), crate::views::agents::Mode::Confirm(k) if k == selected),
        "S asks before it terminates"
    );
    app.press("y");
    app.wait_for("the selected agent to be gone", |_| !env.agents().iter().any(|a| a.id == selected));
    assert_eq!(env.agents().len(), 1, "the other agent runs on");
}
