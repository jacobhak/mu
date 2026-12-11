//! The user's journeys through the real app. One test each.

use super::*;
use gpui::{TestAppContext, px};

/// The fake model: a prompt that says `run it` calls `bash` (which asks), the result of a call is answered, and
/// anything else gets a greeting.
fn model() -> Say {
    Arc::new(|body: &str| {
        // The body holds the whole conversation: a call is wanted while the `run it` prompts outnumber the results.
        let wanted = body.matches("run it").count();
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < wanted {
            tool_reply(
                &format!("t{wanted}"),
                "bash",
                &json!({"command": "echo e2e-ran > made-by-the-test; echo e2e-said-this"}),
            )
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
    // the window opens on a draft: no agent runs yet, and the chips show what one will start with
    assert!(env.agents().is_empty(), "launching starts no agent");
    assert!(app.vcx.read_entity(&view, |v, _| v.is_draft()));
    // a first message starts the agent; it shows at once, then the streamed reply comes
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let started = env.agents();
    assert_eq!(started.len(), 1, "one agent runs");
    assert_eq!(started[0].owner.as_deref(), Some(format!("gui:{}", std::process::id()).as_str()));
    app.vcx.read_entity(&view, |v, _| {
        let s = &v.agent().status;
        assert_eq!(s.model_id, "anthropic/claude-sonnet-5-5", "the chip's model is the agent's");
        assert_eq!(format!("{:?}", s.permissions), "Ask", "the chip's mode is the agent's");
        assert_eq!(v.transcript_text().matches("hi").count(), 1, "the prompt shows once: {}", v.transcript_text());
    });

    // a call that asks: answered by key
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    // `y` highlights Allow once, Enter chooses it
    app.press("y enter");
    app.wait_for("the result", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the terminal said it"))
    });
    assert!(env.work.path().join("made-by-the-test").exists(), "the approved call ran in the tile's directory");

    // a second call, answered by clicks: the row highlights Allow once, the primary button chooses it
    std::fs::remove_file(env.work.path().join("made-by-the-test")).unwrap();
    send(&mut app, "run it");
    app.wait_for("the approval to click", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.wait_for("the buttons to be laid out", |app| app.bounds("dock-primary").is_some());
    app.click("dock-row-0");
    app.click("dock-primary");
    app.wait_for("the second result", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("the terminal said it").count() == 2)
    });
    assert!(env.work.path().join("made-by-the-test").exists(), "a click on Allow once ran the call");

    // quit with a request waiting: the alert asks, and Stop Agents and Quit stops the agent
    send(&mut app, "run it");
    app.wait_for("the second approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("cmd-q");
    app.wait_for("the quit alert", |app| app.vcx.has_pending_prompt());
    app.vcx.simulate_prompt_answer("Stop Agents and Quit");
    app.wait_for("mu agent list to be empty after Stop Agents and Quit", |_| env.agents().is_empty());
    let started = env.started();
    assert!(started.ids().is_empty(), "started.json forgot the agent: {:?}", started.ids());
}

#[gpui::test]
fn the_agent_list_filters_and_terminates(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the tile to attach to its agent", |app| app.vcx.read_entity(&view, |v, _| v.ready()));
    // a second agent, started as the app starts one
    env.start_agent(&launch::AgentStart::default());
    app.shell.update(&mut app.vcx, |s, cx| s.set_agent_scope(mu_base::config::AgentScope::All, cx));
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

    // `S` stops the selected agent immediately.
    let selected = app.vcx.read_entity(&list, |l, _| l.agents_shown()[l.agents_state().at].clone());
    app.press("shift-s");
    assert!(!app.vcx.has_pending_prompt(), "stopping an agent asks no confirmation");
    app.wait_for("the selected agent to be gone", |_| !env.agents().iter().any(|a| a.id == selected));
    assert_eq!(env.agents().len(), 1, "the other agent runs on");
}

#[gpui::test]
fn new_tabs_splits_and_closed_tiles_start_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let tabs = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.tab_count());
    let tiles = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| s.session_views().len());
    app.press("cmd-t");
    assert_eq!((tabs(&mut app), tiles(&mut app)), (2, 2), "a new tab holds a draft");
    app.press("ctrl-x 3");
    assert_eq!(tiles(&mut app), 3, "a split makes a draft");
    app.press("cmd-w");
    app.press("cmd-w");
    assert_eq!(tiles(&mut app), 1, "closing the drafts costs nothing");
    // let anything that would start an agent have its time
    for _ in 0..10 {
        app.wait_for("a moment", |_| true);
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(env.agents().is_empty(), "no draft started an agent: {:?}", env.agents());
}

#[gpui::test]
fn the_setup_panels_text_field_edits_like_a_native_one_and_the_flow_reads_its_text(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/login");
    app.wait_for("the sign-in list", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_loaded()));
    let rows = app.shell.read_with(&app.vcx, |s, _| s.setup_rows());
    let custom = rows.iter().position(|r| r.contains("custom endpoint")).unwrap_or_else(|| panic!("{rows:?}"));
    app.press(&"down ".repeat(custom));
    app.press("enter");
    // the endpoint's form: a row asks for its text in a field of its own
    app.wait_for("the form", |app| app.bounds("setup-row-0").is_some());
    app.press("enter");
    app.wait_for("a text field", |app| app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx).is_some()));
    app.type_text("some words");
    app.press(if cfg!(target_os = "macos") { "alt-backspace" } else { "ctrl-backspace" });
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), Some("some ".into()));
    assert_eq!(
        app.shell.read_with(&app.vcx, |s, _| s.setup_plain_text()),
        Some("some ".into()),
        "the flow's text follows the field"
    );
    app.press("escape");
    assert_eq!(app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx)), None, "Esc leaves the field");
}

#[gpui::test]
fn a_click_on_a_row_of_the_setup_panel_chooses_it(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/theme");
    app.wait_for("the theme picker", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    app.wait_for("its rows", |app| app.bounds("setup-row-1").is_some());
    app.click("setup-row-1");
    assert!(!app.shell.read_with(&app.vcx, |s, _| s.setup_open()), "choosing a theme by click closes the picker");
}

/// A session with a prompt and the fake's reply on screen.
fn a_short_conversation(app: &mut App) -> Entity<SessionView> {
    let view = app.session();
    send(app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the blocks to be laid out", |app| {
        app.bounds("block-prompt").is_some() && app.bounds("block-reply").is_some()
    });
    view
}

#[gpui::test]
fn dragging_over_blocks_selects_them_and_cmd_c_copies_them(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    a_short_conversation(&mut app);
    let (from, to) = (app.bounds("block-prompt").unwrap().center(), app.bounds("block-reply").unwrap().center());
    app.drag(from, to);
    app.press("secondary-c");
    assert_eq!(app.clipboard().as_deref(), Some("hi\n\nhello from the fake"), "the blocks, in order");
    // a click elsewhere lets go: the key is the composer's again, which has nothing selected to copy
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string("kept".into()));
    app.vcx.simulate_click(from, gpui::Modifiers::none());
    app.press("secondary-c");
    assert_eq!(app.clipboard().as_deref(), Some("kept"), "a click clears the selection");
}

#[gpui::test]
fn typing_after_a_drag_select_reaches_the_composer(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    let (from, to) = (app.bounds("block-prompt").unwrap().center(), app.bounds("block-reply").unwrap().center());
    app.drag(from, to);
    app.type_text("abc");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "abc", "the selection did not take the keys"));
}

#[gpui::test]
fn the_context_menu_copies_a_block_and_quotes_it_in_the_reply(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    let at = app.bounds("block-reply").unwrap().center();
    let none = gpui::Modifiers::none();
    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu", |app| app.bounds("context-copy-block").is_some());
    assert!(app.bounds("context-open").is_none(), "a reply has no output to open in a tile");
    app.click("context-copy-block");
    assert_eq!(app.clipboard().as_deref(), Some("hello from the fake"));
    assert!(app.bounds("context-copy-block").is_none(), "choosing an item closes the menu");

    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu again", |app| app.bounds("context-quote").is_some());
    app.click("context-quote");
    app.vcx.read_entity(&view, |v, cx| {
        assert!(v.composer_text(cx).contains("hello from the fake"), "the block is quoted in the composer");
    });
}

/// A one-pixel PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xFC, 0xFF, 0xFF, 0x3F, 0x00, 0x05, 0xFE, 0x02, 0xFE, 0xA7, 0x35, 0x81, 0x84,
    0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[gpui::test]
fn a_pasted_picture_is_sent_shown_as_a_thumbnail_and_opens_like_quick_look(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, PNG.to_vec());
    app.vcx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(png)] });
    app.press("secondary-v");
    app.wait_for("the picture in the composer", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.wait_for("its tile", |app| app.bounds("attachment-0").is_some());
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "", "the text holds no marker"));
    send(&mut app, "look");
    app.wait_for("the picture to go with the message", |app| {
        app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0)
    });
    assert!(app.bounds("attachment-0").is_none(), "sending empties the strip");
    // The prompt's local entry is replaced by the agent's own as it starts: the picture is opened once it has.
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the thumbnail", |app| app.bounds("thumbnail").is_some());
    app.click("thumbnail");
    app.wait_for("the panel", |app| app.bounds("quicklook").is_some());
    app.click("quicklook-close");
    app.wait_for("the close button to close the panel", |app| app.bounds("quicklook").is_none());
    app.click("thumbnail");
    app.wait_for("the panel again", |app| app.bounds("quicklook").is_some());
    app.press("escape");
    app.wait_for("Esc to close it too", |app| app.bounds("quicklook").is_none());
}

#[gpui::test]
fn the_image_command_attaches_a_file_by_path(cx: &mut TestAppContext) {
    let env = env();
    std::fs::write(env.work.path().join("pic.png"), PNG).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "/image pic.png");
    app.wait_for("the picture in the composer", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "", "the text holds no marker"));
    app.wait_for("its tile", |app| app.bounds("attachment-0").is_some());

    // a click on the tile opens the picture in the Quick Look panel
    app.click("attachment-0");
    app.wait_for("the panel", |app| app.bounds("quicklook").is_some());
    app.press("escape");
    app.wait_for("the panel to close", |app| app.bounds("quicklook").is_none());

    // the × shows while the pointer is over the tile, and takes the picture off
    let at = app.bounds("attachment-0").unwrap().center();
    app.vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    app.wait_for("the remove button", |app| app.bounds("attachment-remove-0").is_some());
    app.click("attachment-remove-0");
    app.wait_for("the picture to be removed", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0));
    assert!(app.bounds("attachment-0").is_none());

    // Backspace in an empty field takes the last picture back
    send(&mut app, "/image pic.png");
    app.wait_for("the picture again", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 1));
    app.press("backspace");
    app.wait_for("Backspace to remove it", |app| app.vcx.read_entity(&view, |v, cx| v.composer_images(cx) == 0));
}

#[gpui::test]
fn an_agents_web_search_call_opens_the_web_setup_and_is_answered_when_it_is_closed(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    view.update_in(&mut app.vcx, |v, window, cx| {
        let ev = mu_base::events::AgentEvent::WebSetup { reply };
        v.on_out(crate::bridge::SessionOut::Event(ev), window, cx);
    });
    app.wait_for("the web setup", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    app.press("escape");
    app.wait_for("the setup to close", |app| !app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    assert_eq!(answer.try_recv(), Ok(false), "closing the flow answers the call: no");
}

#[gpui::test]
fn the_review_view_lists_the_changed_files_and_unfolds_one(cx: &mut TestAppContext) {
    let env = env();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(env.work.path())
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    std::fs::write(env.work.path().join("a.txt"), "one\ntwo\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    std::fs::write(env.work.path().join("a.txt"), "one\nTWO\n").unwrap();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    view.update_in(&mut app.vcx, |_, _, cx| cx.emit(crate::session::SessionEvent::OpenView("review")));
    app.wait_for("the changed file", |app| app.bounds("review-file").is_some());
    app.click("review-file");
    app.wait_for("its diff", |app| app.bounds("review-file-open").is_some());
}

#[gpui::test]
fn open_block_in_tile_shows_a_commands_whole_output_beside_the_session(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("y enter");
    app.wait_for("the command's block", |app| app.bounds("block-bash").is_some());
    let at = app.bounds("block-bash").unwrap().center();
    let none = gpui::Modifiers::none();
    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the menu", |app| app.bounds("context-open").is_some());
    app.click("context-open");
    app.wait_for("the output tile", |app| app.bounds("tool-output").is_some());
}

#[gpui::test]
fn dragging_a_divider_resizes_its_split_and_stays_within_the_limits(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    app.press("ctrl-x 3");
    let before = app.bounds("split-divider").expect("a split draws its divider");
    let vertical = before.size.height > before.size.width;
    let at = |b: gpui::Bounds<Pixels>, by: f32| {
        let c = b.center();
        if vertical { gpui::point(c.x + px(by), c.y) } else { gpui::point(c.x, c.y + px(by)) }
    };
    let along = |b: gpui::Bounds<Pixels>| if vertical { f32::from(b.origin.x) } else { f32::from(b.origin.y) };
    app.drag(before.center(), at(before, 120.0));
    let after = app.bounds("split-divider").unwrap();
    let moved = along(after) - along(before);
    assert!((moved - 120.0).abs() < 2.0, "the divider follows the pointer: moved {moved}");
    app.drag(after.center(), at(after, -(along(after) - 5.0)));
    let far = app.bounds("split-divider").unwrap();
    assert!(
        along(far) > 20.0 && along(far) < along(before),
        "a split keeps both its tiles: {} {} {}",
        along(before),
        along(after),
        along(far)
    );
}

#[gpui::test]
fn an_agent_that_does_not_start_gives_the_message_back_and_says_why(cx: &mut TestAppContext) {
    let env = env();
    env.agents_fail_to_start("no agent for you");
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "first words");
    app.wait_for("the failure", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "connection"));
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.composer_text(cx), "first words", "the message is back in the composer");
        assert!(!v.transcript_text().contains("first words"), "and no longer in the transcript");
        assert!(v.is_draft(), "the tile is still a draft");
        assert!(v.dock_line().contains("no agent for you"), "{}", v.dock_line());
    });
    assert!(env.agents().is_empty());
}

#[gpui::test]
fn a_setup_flow_opens_in_a_draft_through_the_host_process_and_leaves_no_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    send(&mut app, "/login");
    app.wait_for("the sign-in panel", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_open()));
    // the panel's screens are the host process's answers: its first screen shows once they come back
    app.wait_for("the host to answer", |app| app.shell.read_with(&app.vcx, |s, _| s.setup_loaded()));
    app.press("escape");
    assert!(!app.shell.read_with(&app.vcx, |s, _| s.setup_open()), "Esc closes the panel");
    assert!(env.agents().is_empty(), "a flow on a draft starts no agent");
}

#[gpui::test]
fn context_lists_and_trusts_the_directory_an_import_was_refused_from(cx: &mut TestAppContext) {
    let env = env();
    let outside = mu_testutil::tmp();
    std::fs::write(outside.join("notes.md"), "imported notes\n").unwrap();
    let agent_dir = env.home.join(".omp/agent");
    std::fs::create_dir_all(&agent_dir).unwrap();
    std::fs::write(agent_dir.join("AGENTS.md"), format!("@{}\n", outside.join("notes.md").display())).unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    let said = |app: &mut App, text: &'static str| {
        app.wait_for(text, |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains(text)))
    };
    send(&mut app, "/context");
    said(&mut app, "no directories are trusted for @-imports");
    send(&mut app, "/context trust");
    said(&mut app, "context files may @-import from");
    let canon = std::fs::canonicalize(&outside).unwrap();
    let stored = std::fs::read_to_string(env.home.join("context/trusted.json")).unwrap();
    assert!(stored.contains(&canon.display().to_string()), "the directory is stored: {stored}");
    send(&mut app, "/context");
    said(&mut app, "context files may @-import from:");
    send(&mut app, &format!("/context untrust {}", outside.display()));
    said(&mut app, "no longer trusting");
    assert!(env.agents().is_empty(), "a command on a draft starts no agent");
}

/// The number of the prompt `q<n>` that begins the oldest turn a tile holds, and of the newest.
fn held_turns(app: &mut App, view: &Entity<SessionView>) -> (usize, usize, usize) {
    app.vcx.read_entity(view, |v, _| {
        let prompts: Vec<usize> = v
            .agent()
            .entries()
            .iter()
            .filter_map(|e| match &e.block {
                mu_front::block::Block::UserPrompt { text, .. } => text.trim_start_matches('q').parse().ok(),
                _ => None,
            })
            .collect();
        (prompts.first().copied().unwrap_or(0), prompts.last().copied().unwrap_or(0), v.agent().held_bytes())
    })
}

#[gpui::test]
fn a_long_session_shows_its_tail_and_pages_earlier_history_in_and_out_within_the_window(cx: &mut TestAppContext) {
    use mu_front::limits::{BROWSING_FACTOR, WINDOW_CAP_BYTES};
    let env = env();
    // 1,500 turns, 6,000 messages, 30 MB on disk
    let id = env.long_session(1500, 10);
    let mut app = App::launch(cx);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.show_agent(id.clone(), window, cx));
    let view = app
        .shell
        .read_with(&app.vcx, |s, cx| s.session_views().into_iter().find(|v| v.read(cx).agent_id() == Some(&id)))
        .expect("the tile of the agent");
    app.wait_for("the newest turn", |app| held_turns(app, &view).1 == 1500);
    let (oldest, newest, held) = held_turns(&mut app, &view);
    assert_eq!(newest, 1500);
    assert!(held < 2 * 1024 * 1024, "attaching to a 30 MB session holds {held} bytes");
    assert!(oldest > 1000, "attaching holds a tail of the turns, not all: from q{oldest}");
    assert!(app.vcx.read_entity(&view, |v, _| v.agent().earlier().is_some()), "the rest is on disk");

    // reading back: wheel up over the transcript until it stops reading (a page at a time, in front)
    let centre = app.vcx.update(|w, _| w.viewport_size()).center();
    let mut before = oldest;
    for _ in 0..200 {
        app.vcx.simulate_event(gpui::ScrollEvent {
            position: centre,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(4000.))),
            ..Default::default()
        });
        app.wait_for("earlier page", |app| !app.vcx.read_entity(&view, |v, _| v.paging()));
        let (now, _, _) = held_turns(&mut app, &view);
        if now < before {
            before = now;
        }
        if app.vcx.read_entity(&view, |v, _| v.agent().held_bytes()) >= WINDOW_CAP_BYTES * BROWSING_FACTOR {
            break;
        }
    }
    // A page is read by the host and comes back later than the wheel turns above, which wait only for a read that
    // has already begun: keep reading back until the first page is in.
    app.wait_for("an earlier page in front", |app| {
        app.vcx.simulate_event(gpui::ScrollEvent {
            position: centre,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(4000.))),
            ..Default::default()
        });
        held_turns(app, &view).0 < oldest
    });
    let (oldest_now, newest_now, held) = held_turns(&mut app, &view);
    assert!(oldest_now < oldest, "reading back brought earlier turns in: q{oldest_now} against q{oldest}");
    assert_eq!(newest_now, 1500, "the end is still held");
    assert!(held <= WINDOW_CAP_BYTES * BROWSING_FACTOR + 256 * 1024, "browsing holds {held} bytes");

    // back to the end: the window shrinks to its size again
    for _ in 0..200 {
        app.vcx.simulate_event(gpui::ScrollEvent {
            position: centre,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-4000.))),
            ..Default::default()
        });
        app.wait_for("a frame", |_| true);
        if app.vcx.read_entity(&view, |v, _| !v.agent().browsing()) {
            break;
        }
    }
    app.wait_for("the window back to its size", |app| held_turns(app, &view).2 <= WINDOW_CAP_BYTES);
}

#[gpui::test]
fn a_follower_attaches_to_an_agent_only_while_it_waits_or_runs(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    // an agent the app did not start a tile for, in ask mode so that its call waits for an answer
    let start = launch::AgentStart {
        model: Some("anthropic/claude-sonnet-5-5".into()),
        thinking: None,
        permissions: Some("ask".into()),
    };
    let id = env.start_agent(&start);
    app.shell.update(&mut app.vcx, |s, cx| s.set_agent_scope(mu_base::config::AgentScope::All, cx));
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).expect("the agent list");
    app.wait_for("the agent in the list", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    // idle: the app holds no connection to it, however long the list shows it
    for _ in 0..5 {
        app.wait_for("a poll", |_| true);
        std::thread::sleep(Duration::from_millis(100));
    }
    let followers = |app: &mut App| app.shell.read_with(&app.vcx, |s, cx| s.followers(&id, cx));
    assert_eq!(followers(&mut app).0, 0, "an idle agent has no follower");
    assert!(env.agents()[0].clients.is_empty(), "and no client: {:?}", env.agents()[0].clients);

    // a message wakes it, its call asks, and the follower sees the request
    let said = std::process::Command::new(&env.mu).args(["notify", &id, "run it"]).output().expect("mu notify");
    assert!(said.status.success(), "{}", String::from_utf8_lossy(&said.stderr));
    app.wait_for("the request to be seen", |app| {
        let (n, status) = followers(app);
        n == 1 && status.is_some_and(|s| s.waiting.is_some())
    });
    let row = &env.agents()[0];
    assert!(row.running && row.clients.iter().any(|c| c.observer), "the follower is an observer: {row:?}");
}

/// Another connection takes the agent from the app's tile; a command the tile then sends (not only a message) asks
/// to take control back, and an answer of Take Control makes the tile the controller again.
#[gpui::test]
fn a_tile_another_connection_took_the_agent_from_asks_before_any_command_takes_it_back(cx: &mut TestAppContext) {
    use mu_base::wire::{ClientLine, History, Role, WIRE, to_line};
    use std::process::Stdio;
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents()[0].id.clone();

    // the other connection takes control and holds it while its stdin stays open
    let mut other = std::process::Command::new(&env.mu)
        .args(["attach", "--stdio", &id])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .expect("mu attach");
    let hello = ClientLine::Hello {
        wire: WIRE,
        min_wire: None,
        version: "test".into(),
        reconnect: false,
        host: "other".into(),
        client: "other-client".into(),
        take: true,
        role: Role::Control,
        attend: true,
        host_only: false,
        history: History::None,
    };
    let line = to_line(&hello) + "\n";
    other.stdin.as_mut().expect("its stdin").write_all(line.as_bytes()).expect("the hello");
    app.wait_for("the tile to be demoted", |app| app.vcx.read_entity(&view, |v, _| v.is_observing()));

    // `/rename` is no message: it used to be refused with a notice, with no way to take control
    send(&mut app, "/rename taken back");
    app.wait_for("the question", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "ask"));
    app.press("y enter");
    app.wait_for("the tile to control again", |app| app.vcx.read_entity(&view, |v, _| !v.is_observing()));
    let _ = other.kill();
    let _ = other.wait();
}

#[gpui::test]
fn a_click_on_an_agent_row_opens_that_agent(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    // an agent the app has no tile for
    let id = env.start_agent(&launch::AgentStart::default());
    app.shell.update(&mut app.vcx, |s, cx| s.set_agent_scope(mu_base::config::AgentScope::All, cx));
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).expect("the agent list");
    app.wait_for("the agent in the list", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    app.wait_for("its row to be laid out", |app| app.bounds("agent-row-0").is_some());
    app.click("agent-row-0");
    app.wait_for("a tile to show the agent", |app| {
        let views = app.shell.read_with(&app.vcx, |s, _| s.session_views());
        views.iter().any(|v| app.vcx.read_entity(v, |v, _| v.agent_id() == Some(id.as_str())))
    });
}

/// The window as it was left comes back: a session whose agent stopped (what quitting does) is resumed on its file,
/// in the tile it was in, with its conversation.
#[gpui::test]
fn the_window_comes_back_as_it_was_left(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let first = env.agents().remove(0).id;
    // The workspace names the session once its agent has said where the file is.
    app.wait_for("the workspace to be saved", |_| {
        std::fs::read_to_string(crate::workspace::path()).is_ok_and(|t| t.contains(&first) && t.contains(".jsonl"))
    });
    // The first start's agent goes, as quitting stops it, and its window with it.
    crate::guard::background(|| launch::stop_agent(&env.mu, &first)).expect("the agent stops");
    app.window.update(&mut app.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    assert!(env.agents().is_empty(), "no agent runs between the two starts");

    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the conversation to come back", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let agents = env.agents();
    assert_eq!(agents.len(), 1, "the session runs in an agent again: {agents:?}");
    assert_eq!(agents[0].id, first, "an agent id is its session's: the same session came back");
    assert!(!app.vcx.read_entity(&view, |v, _| v.is_draft()), "the tile is the session, not a draft");
}

fn remote_env() -> Env {
    Env::with_remote("[permissions]\nmode = \"ask\"\n", model())
}

/// Puts the first tile's draft on the remote `host`, in `dir`, the way a person does: the host button, the host's
/// row, the folder button, "Other Folder…", the path pasted, Return. It waits for a poll to find the remote first.
fn draft_on(app: &mut App, host: &str, dir: &std::path::Path) {
    use crate::views::session::row_id;
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == host))
    });
    let view = app.session();
    app.click("place-host");
    let rows = app.vcx.read_entity(&view, |v, _| v.place_rows());
    let at = rows.iter().position(|r| r == host).unwrap_or_else(|| panic!("no row for {host} in {rows:?}"));
    app.wait_for("the host pop-up", |app| app.bounds(row_id(at)).is_some());
    app.click(row_id(at));
    app.click("place-folder");
    let last = app.vcx.read_entity(&view, |v, _| v.place_rows()).len() - 1;
    app.wait_for("the folder pop-up", |app| app.bounds(row_id(last)).is_some());
    app.click(row_id(last));
    app.vcx.write_to_clipboard(gpui::ClipboardItem::new_string(dir.display().to_string()));
    app.press("ctrl-v");
    app.press("enter");
    let want = (crate::places::DraftHost::Remote(host.to_string()), dir.to_path_buf());
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.draft_place()), Some(want), "the draft is where it was sent");
}

/// A remote agent's request is answered from its tile, and the agent started where the draft said, not recorded as
/// one the app must stop.
#[gpui::test]
fn a_remote_agents_request_is_answered_from_its_tile(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    // The reference `local` adapter takes the folder as a name: the agent runs in `agents/<last component>` under
    // its own state directory (docs/adapters.md, "start --dir"). Other adapters, ssh's among them, `cd` to the path.
    let dir = env.home.join("remote-state/local/agents/sub");
    draft_on(&mut app, "here", &env.work.path().join("sub"));
    let view = app.session();
    send(&mut app, "run it");
    app.wait_for("the approval", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "approve"));
    app.press("y enter");
    app.wait_for("the result", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the terminal said it"))
    });
    assert!(dir.join("made-by-the-test").exists(), "the approved call ran in the agent's folder on the remote");
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.host_name().to_string()), "here", "the header names the remote");
    let agents = env.agents();
    assert_eq!(agents.len(), 1, "one agent runs: {agents:?}");
    assert_eq!(std::path::Path::new(&agents[0].cwd), dir, "the draft's folder reached the adapter");
    assert!(env.started().ids().is_empty(), "an agent a remote started is not the app's to stop on quit");
}

/// `/remote` from a composer: `new` makes a draft on the remote, `notify` reaches the agent and `stop` ends it.
#[gpui::test]
fn the_remote_command_starts_notifies_and_stops_an_agent_on_a_remote(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    app.wait_for("the remote to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_targets().iter().any(|n| n == "here"))
    });
    let dir = env.work.path().join("sub");
    send(&mut app, &format!("/remote new here {}", dir.display()));
    let view = app.newest_session();
    app.wait_for("a draft on the remote", |app| {
        let want = (crate::places::DraftHost::Remote("here".into()), dir.clone());
        app.vcx.read_entity(&view, |v, _| v.draft_place()) == Some(want)
    });
    send(&mut app, "hello");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    app.wait_for("the agent's row", |app| app.shell.read_with(&app.vcx, |s, _| !s.remote_agent_ids().is_empty()));
    let id = app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().remove(0));
    send(&mut app, &format!("/remote notify {id} look at this"));
    app.wait_for("the adapter's answer", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("message to"))
    });
    send(&mut app, "/remote stop nothing-like-this");
    app.wait_for("the refusal", |app| {
        app.vcx
            .read_entity(&view, |v, _| v.transcript_text().contains("No agent on a remote matches nothing-like-this"))
    });
    assert_eq!(env.agents().len(), 1, "a stop that names no agent stops none");
    send(&mut app, &format!("/remote stop {id}"));
    assert!(!app.vcx.has_pending_prompt(), "stopping a remote agent asks no confirmation");
    app.wait_for("the agent to stop", |_| env.agents().is_empty());
}

/// A tile on a remote's agent comes back after a restart, attached, with its conversation.
#[gpui::test]
fn a_remote_tile_is_restored_after_a_restart(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hi");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;
    app.wait_for("the workspace to be saved", |_| {
        std::fs::read_to_string(crate::workspace::path()).is_ok_and(|t| t.contains("here/") && t.contains("attach"))
    });
    // Closing the window leaves the remote's agent running: it is not the app's.
    app.window.update(&mut app.vcx, |_, window, _| window.remove_window()).expect("the window closes");
    assert_eq!(env.agents().len(), 1, "the remote agent outlives the window");

    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the conversation to come back", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    assert!(!app.vcx.read_entity(&view, |v, _| v.is_draft()), "the tile is the agent, not a draft");
    assert_eq!(app.vcx.read_entity(&view, |v, _| v.host_name().to_string()), "here");
    assert_eq!(env.agents().len(), 1, "no second agent was started: {:?}", env.agents());
    assert_eq!(env.agents()[0].id, id);
}

/// A model that explains each step: it thinks, says what it is about to do and then calls `bash`. The first call
/// takes two seconds; the answer to the next request is such a message again, then the end.
fn explaining_model() -> Say {
    Arc::new(|body: &str| {
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results == 0 {
            let call = json!({"command": "sleep 2; echo first"});
            thought_text_and_tool_reply("start it", "I will start the job.", "t1", "bash", &call)
        } else if results == 1 {
            let call = json!({"command": "echo second"});
            thought_text_and_tool_reply("answer the question", "A loop is running.", "t2", "bash", &call)
        } else {
            text_reply("all done")
        }
    })
}

/// What the tile holds, in order: the assistant's prose, the user's prompts and the tool calls and their results.
fn spoken(view: &Entity<SessionView>, app: &mut App) -> Vec<String> {
    use mu_front::block::Block;
    app.vcx.read_entity(view, |v, _| {
        v.agent()
            .entries()
            .iter()
            .filter_map(|e| match &e.block {
                Block::Prose { md, .. } => Some(format!("said: {}", md.src)),
                Block::UserPrompt { text, .. } => Some(format!("asked: {text}")),
                Block::Call(c) => Some(format!("call: {}", c.name)),
                Block::Result { .. } | Block::Tool(_) => Some("result".to_string()),
                _ => None,
            })
            .collect()
    })
}

/// A model message that thinks, says something and calls a tool keeps what it said, also when a prompt is sent while
/// the tool runs and is taken in before the next message.
#[gpui::test]
fn what_a_reply_says_before_its_tool_call_stays_when_a_prompt_arrives_while_the_call_runs(cx: &mut TestAppContext) {
    let _env = Env::new("[permissions]\nmode = \"yolo\"\n", explaining_model());
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "start it");
    app.wait_for("the first call to run", |app| app.vcx.read_entity(&view, |v, _| !v.agent().open_calls().is_empty()));
    send(&mut app, "what are you running now?");
    app.wait_for("the end", |app| app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("all done")));
    let heard = spoken(&view, &mut app);
    let place = |what: &str| {
        heard.iter().position(|s| s.contains(what)).unwrap_or_else(|| panic!("{what:?} is not in {heard:?}"))
    };
    let (first, asked, second) =
        (place("I will start the job."), place("what are you running now?"), place("A loop is running."));
    assert!(first < asked && asked < second, "in the order said: {heard:?}");
    // What a message says comes before the calls it makes.
    let first_call = heard.iter().position(|s| s.starts_with("call:") || s == "result").expect("a call");
    assert!(first < first_call, "the text comes before its call: {heard:?}");
}

/// A remote whose start command fails gives the message back and says why.
#[gpui::test]
fn a_remote_start_that_fails_puts_the_prompt_back(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "broken", env.work.path());
    let view = app.session();
    send(&mut app, "first words");
    app.wait_for("the failure", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "connection"));
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.composer_text(cx), "first words", "the message is back in the composer");
        assert!(v.is_draft(), "the tile is still a draft");
        assert!(v.dock_line().contains("broken: no route to host"), "{}", v.dock_line());
    });
    assert!(env.agents().is_empty());
}

fn fleet_env() -> Env {
    Env::with_fleet("[permissions]\nmode = \"ask\"\n", model())
}

/// The Updates card lists a remote whose agents run an older build; its `Update` runs the remote's update command
/// off the window's thread, and the card goes once the next poll finds nothing stale.
#[gpui::test]
fn the_updates_card_updates_a_remote_with_stale_agents(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("the Updates card", |app| app.bounds("update-0").is_some());
    assert!(app.bounds("update-all").is_some(), "the card's header offers Update All");
    assert!(!env.home.join("stale-updated").exists(), "listing the remote does not update it");
    app.click("update-0");
    app.wait_for("the update to run", |_| env.home.join("stale-updated").exists());
    app.wait_for("the card to go", |app| app.bounds("update-0").is_none());
}

/// A remote behind this mu's wire: its tile says so in a banner under the header. `Retry` (by key) attaches again
/// and meets the same wall; `Update <host>` runs the remote's update and attaches again, on the new wire.
#[gpui::test]
fn a_wire_mismatch_banner_retries_and_updates_the_remote(cx: &mut TestAppContext) {
    let env = fleet_env();
    let mut app = App::launch(cx);
    app.wait_for("the remote's agent to be listed", |app| {
        app.shell.read_with(&app.vcx, |s, _| s.remote_agent_ids().iter().any(|id| id == "oldagent"))
    });
    send(&mut app, "/remote attach oldagent");
    let view = app.newest_session();
    let log = env.home.join("old-attaches");
    let attaches = || std::fs::read_to_string(&log).unwrap_or_default().lines().map(String::from).collect::<Vec<_>>();
    let behind = format!("is behind (wire 25; this mu speaks {}–{})", mu_base::wire::MIN_WIRE, mu_base::wire::WIRE);
    let banner = |app: &mut App| app.vcx.read_entity(&view, |v, _| v.dock_line().contains(&behind));
    app.wait_for("the banner", banner);
    assert!(app.bounds("dock-primary").is_some() && app.bounds("dock-button-0").is_some(), "Update and Retry");
    assert_eq!(attaches(), ["25"]);

    app.press("r");
    app.wait_for("the second attach", |_| attaches().len() == 2);
    app.wait_for("the banner again", banner);

    app.click("dock-primary");
    app.wait_for("the update to run", |_| env.home.join("old-updated").exists());
    app.wait_for("the attach on the new wire", |_| attaches().last().is_some_and(|w| w == "27"));
    app.wait_for("the banner to go", |app| app.vcx.read_entity(&view, |v, _| !v.dock_line().contains("is behind")));
}

/// The fake model for the artifact journeys: `show images` asks about three pictures, `show page` asks about a
/// document, a page and a file; the user's answer is repeated back.
fn artifact_model() -> Say {
    Arc::new(|body: &str| {
        let calls = body.matches("show images").count() + body.matches("show page").count();
        let results = body.matches("\"type\":\"tool_result\"").count();
        if is_title_request(body) {
            text_reply("A title")
        } else if results < calls {
            let options = if body.rfind("show page") > body.rfind("show images") {
                json!([
                    {"label": "Notes", "artifact": "notes.md"},
                    {"label": "Site", "artifact": "https://example.com/mockup"},
                    {"label": "Mockup", "artifact": "mockup.html"}
                ])
            } else {
                json!([
                    {"label": "Red", "artifact": "red.png"},
                    {"label": "Green", "artifact": "green.png"},
                    {"label": "Blue", "artifact": "blue.png"}
                ])
            };
            let ask = json!({"questions": [{"id": "pick", "question": "Which one?", "options": options}]});
            tool_reply(&format!("a{calls}"), "ask", &ask)
        } else {
            let said: String =
                body.rsplit("pick: ").next().unwrap_or("").chars().take_while(|c| c.is_alphanumeric()).collect();
            text_reply(&format!("the user picked {said}"))
        }
    })
}

/// An ask whose options carry artifacts: the strip and the artifact come up, the arrows and the digits work, the
/// answer reaches the agent, and the model hears which option was chosen.
#[gpui::test]
fn an_ask_with_artifacts_shows_them_and_its_answer_reaches_the_agent(cx: &mut TestAppContext) {
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";
    let env = Env::new("", artifact_model());
    for name in ["red.png", "green.png", "blue.png"] {
        std::fs::write(env.work.path().join(name), [PNG, name.as_bytes()].concat()).unwrap();
    }
    std::fs::write(env.work.path().join("notes.md"), "# Notes\n\nthe plan in words").unwrap();
    std::fs::write(env.work.path().join("mockup.html"), "<h1>mockup</h1>").unwrap();
    let mut app = App::launch(cx);
    let view = app.session();
    let state = |app: &mut App| app.vcx.read_entity(&view, |v, _| v.artifact_state());

    // layout A, the default: the artifact fills the tile, the strip is the dock
    send(&mut app, "show images");
    app.wait_for("the ask", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "ask"));
    app.wait_for("the first picture", |app| state(app) == "Red: image");
    assert!(app.bounds("artifact-surface").is_some() && app.bounds("dock-row-2").is_some());
    app.press("right");
    app.wait_for("the next picture", |app| state(app) == "Green: image");
    app.press("3");
    app.wait_for("the answer to reach the model", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the user picked Blue"))
    });
    assert_eq!(state(&mut app), "none", "the ask is over and the artifacts are gone");

    // layout B: a document, a page and a file, in a pane beside the session
    view.update(&mut app.vcx, |v, cx| v.set_ask_layout(mu_base::config::AskLayout::Beside, cx));
    send(&mut app, "show page");
    app.wait_for("the second ask", |app| app.vcx.read_entity(&view, |v, _| v.dock_name() == "ask"));
    app.wait_for("the document", |app| state(app) == "Notes: document 0..26 of 26");
    assert!(app.vcx.read_entity(&view, |v, _| v.artifact_pane_shown()));
    app.press("down");
    app.wait_for("the page", |app| state(app) == "Site: link");
    app.wait_for("its card", |app| app.bounds("artifact-open").is_some());
    app.click("artifact-open");
    assert_eq!(app.vcx.opened_url().as_deref(), Some("https://example.com/mockup"), "the button opens the page");
    app.press("down");
    app.wait_for("the file", |app| state(app) == "Mockup: link");
    app.press("1");
    app.wait_for("the second answer", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("the user picked Notes"))
    });
}

/// Stopping a local agent leaves the tile in `Exited` with `Restart`; pressing Return restarts it in place on the
/// same session so the prior conversation returns and new prompts work.
#[gpui::test]
fn a_stopped_local_agent_can_be_restarted_in_place(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "first hello");
    app.wait_for("the first reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;

    crate::guard::background(|| crate::launch::stop_agent(&env.mu, &id)).expect("stop the agent");
    app.wait_for("the exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    assert!(app.bounds("dock-primary").is_some(), "Restart button is shown");

    app.press("enter");
    app.wait_for("the restarted agent to attach", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one resumed agent runs");
    assert_eq!(env.agents()[0].id, id, "the same session id was resumed");
    assert!(env.started().contains(&id), "the restarted agent stays tracked for quit");

    send(&mut app, "second hello");
    app.wait_for("the follow-up reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}

/// Killing a local agent abruptly (`SIGKILL`) drops the pipe into `Reconnecting` with `Restart`; pressing Return
/// stops the retry loop and restarts the agent in place on the same session.
#[gpui::test]
fn a_killed_local_agent_can_be_restarted_from_reconnecting(cx: &mut TestAppContext) {
    let env = env();
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "before crash");
    app.wait_for("the reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;
    let rec: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(env.home.join("run").join(format!("{id}.json"))).expect("owner record"),
    )
    .expect("owner json");
    let pid = rec["pid"].as_i64().expect("agent pid") as i32;
    // SAFETY: kills the test's own detached agent process.
    unsafe { libc::kill(pid, libc::SIGKILL) };

    app.wait_for("reconnecting dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("reconnecting")));
    app.press("enter");
    app.wait_for("the restarted agent to attach", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one resumed agent runs after SIGKILL");
    assert_eq!(env.agents()[0].id, id, "the same session id was resumed");
    send(&mut app, "after crash");
    app.wait_for("the reply after restart", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}

/// Stopping a remote agent leaves the tile in `Exited` with `Restart`; pressing Return runs `new --resume <id>` on
/// the remote and reattaches the same tile with its conversation intact.
#[gpui::test]
fn a_stopped_remote_agent_can_be_restarted_in_place(cx: &mut TestAppContext) {
    let env = remote_env();
    let mut app = App::launch(cx);
    draft_on(&mut app, "here", env.work.path());
    let view = app.session();
    send(&mut app, "hi remote");
    app.wait_for("the first remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("hello from the fake"))
    });
    let id = env.agents().remove(0).id;

    crate::guard::background(|| crate::launch::stop_agent(&env.mu, &id)).expect("stop the remote agent");
    app.wait_for("the remote exited dock", |app| app.vcx.read_entity(&view, |v, _| v.dock_line().contains("exited")));
    app.press("enter");
    app.wait_for("the remote agent to restart and replay", |app| {
        app.vcx.read_entity(&view, |v, _| v.ready() && v.transcript_text().contains("hello from the fake"))
    });
    assert_eq!(env.agents().len(), 1, "one remote agent runs after restart");
    assert_eq!(env.agents()[0].id, id, "the same remote session id was resumed");
    assert!(env.started().ids().is_empty(), "a restarted remote agent is not tracked in local started.json");
    send(&mut app, "still there");
    app.wait_for("the follow-up remote reply", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().matches("hello from the fake").count() >= 2)
    });
}
