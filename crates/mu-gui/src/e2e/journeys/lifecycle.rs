//! Archiving as a user does it, over the real `mu`: the list's `a`, the status bar's Undo, the agent's offer, a
//! deferred archive, and a stored session that is read without an agent until it is written to.

use super::*;
use mu_base::lifecycle::{Group, SessionRow};
use std::sync::Condvar;
use std::sync::Mutex;

/// The stored row of `id`, as the host would list it.
fn stored(env: &Env, id: &str) -> Option<SessionRow> {
    let home = env.home();
    crate::guard::background(|| crate::lifecycle::rows_of(&home, &[id.to_string()])).pop()
}

fn wait_for_group(app: &mut App, env: &Env, id: &str, group: Group) {
    app.wait_for(&format!("{id} to be {group:?}"), |_| stored(env, id).is_some_and(|r| r.group == group));
}

/// The list takes the keys, on its first row.
fn focus_list(app: &mut App) -> Entity<crate::tile_views::TileView> {
    let list = app.shell.read_with(&app.vcx, |s, _| s.agent_list()).expect("the agent list");
    app.press("ctrl-x left");
    app.wait_for("the list to have the focus", |app| app.vcx.update(|w, cx| list.read(cx).has_focus(w)));
    list
}

fn note(app: &mut App) -> String {
    app.shell.read_with(&app.vcx, |s, _| s.note_text())
}

/// Waits until the list's own rows say `id` is `group`, which is what a key on its row acts on.
fn wait_for_listed(app: &mut App, id: &str, group: Group) {
    let hub = app.shell.read_with(&app.vcx, |s, _| s.hub());
    app.wait_for(&format!("the list to know {id} is {group:?}"), |app| {
        app.vcx.read_entity(&hub, |h, _| h.roster().stored.iter().any(|r| r.id.0 == id && r.group == group))
    });
}

#[gpui::test]
fn a_session_is_filed_from_the_list_undone_and_stays_put_when_its_agent_exits(cx: &mut TestAppContext) {
    // Filing closes the tile, and the default list holds only what the tab's tiles show.
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = env.agents().remove(0).id;
    wait_for_listed(&mut app, &id, Group::Idle);
    let list = focus_list(&mut app);
    app.wait_for("the row", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));

    app.press("a");
    wait_for_group(&mut app, &env, &id, Group::Archived);
    app.wait_for("the undo to be offered", |app| app.bounds("status-undo").is_some());
    assert!(note(&mut app).starts_with("Archived "), "{}", note(&mut app));
    wait_for_only_draft(&mut app);
    assert_eq!(env.agents().len(), 1, "archiving stops nothing");

    app.click("status-undo");
    wait_for_group(&mut app, &env, &id, Group::Idle);

    crate::guard::background(|| launch::stop_agent(&env.mu(), &id)).expect("the agent stops");
    app.wait_for("the agent to be gone", |_| env.agents().is_empty());
    app.wait_for("the same row, without an agent", |app| {
        app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()])
    });
    assert_eq!(stored(&env, &id).map(|r| r.group), Some(Group::Idle), "exiting files nothing");
}

#[gpui::test]
fn the_archive_key_files_the_focused_tiles_session_from_its_composer(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = env.agents().remove(0).id;
    wait_for_listed(&mut app, &id, Group::Idle);

    app.press("cmd-shift-a");
    wait_for_group(&mut app, &env, &id, Group::Archived);
    wait_for_only_draft(&mut app);
    assert_eq!(env.agents().len(), 1, "archiving stops nothing");
}

/// Waits until the window's one tile is a draft.
fn wait_for_only_draft(app: &mut App) {
    app.wait_for("the last tile to become a draft", |app| {
        let views = app.shell.read_with(&app.vcx, |s, _| s.session_views());
        matches!(views.as_slice(), [view] if app.vcx.read_entity(view, |v, _| v.is_draft()))
    });
}

#[gpui::test]
fn archiving_the_only_tile_keeps_its_unsent_text_for_when_it_is_opened_again(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = env.agents().remove(0).id;
    wait_for_listed(&mut app, &id, Group::Idle);
    app.type_text("not sent yet");
    let list = focus_list(&mut app);
    app.wait_for("the row", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    app.press("a");
    wait_for_only_draft(&mut app);
    let draft = app.session();
    app.vcx.read_entity(&draft, |v, cx| assert_eq!(v.composer_text(cx), ""));

    app.click("status-undo");
    wait_for_listed(&mut app, &id, Group::Idle);
    app.wait_for("the row again", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    app.press("enter");
    app.wait_for("the unsent text to come back", |app| {
        let view = app.newest_session();
        app.vcx.read_entity(&view, |v, cx| v.composer_text(cx) == "not sent yet")
    });
}

#[gpui::test]
fn a_stored_session_whose_folder_is_gone_is_not_continued_elsewhere(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"all\"\n", model());
    let gone = env.work.path().join("gone");
    let id = old_session_in(&env, &gone);
    let mut app = App::launch(cx);
    wait_for_listed(&mut app, &id, Group::Archived);
    let list = focus_list(&mut app);
    app.wait_for("the row", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    app.press("enter");
    let view = app.newest_session();
    app.wait_for("the stored conversation", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("an old answer"))
    });

    send(&mut app, "hi");
    app.wait_for("the start to fail", |app| {
        app.vcx.read_entity(&view, |v, _| v.phase() == crate::binding::Phase::Failed)
    });
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx), "hi", "the message is kept"));
    assert!(env.agents().is_empty(), "no agent runs in another folder");

    std::fs::create_dir_all(&gone).unwrap();
    app.press("enter");
    wait_for_reply(&mut app, &view, "the reply once the folder is back", "hello from the fake");
}

#[gpui::test]
fn a_read_tile_attaches_to_an_agent_started_on_its_session_elsewhere(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"all\"\n", model());
    let id = old_session(&env);
    let file = env.home().session_dir(env.work.path()).join("2026-11-30_old.jsonl");
    let mut app = App::launch(cx);
    wait_for_listed(&mut app, &id, Group::Archived);
    let list = focus_list(&mut app);
    app.wait_for("the row", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));
    app.press("enter");
    let view = app.newest_session();
    app.wait_for("the stored conversation", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("an old answer"))
    });

    crate::guard::background(|| launch::resume_agent(&env.mu(), env.work.path(), &file)).expect("an agent starts");
    app.wait_for("the tile to attach", |app| app.vcx.read_entity(&view, |v, _| v.agent_id() == Some(id.as_str())));
}

/// A session of one turn that no agent has ever held: history from before the profile filed anything.
fn old_session(env: &Env) -> String {
    old_session_in(env, env.work.path())
}

/// `old_session` of an agent that worked in `cwd`.
fn old_session_in(env: &Env, cwd: &std::path::Path) -> String {
    let dir = env.home().session_dir(env.work.path());
    std::fs::create_dir_all(&dir).unwrap();
    let slot = r#"{"type":"title","v":1,"title":"Old conversation"}"#;
    let header = json!({"type":"session","version":3,"id":"old","cwd":cwd});
    let user = json!({"type":"message","id":"e1","parentId":null,
        "message":{"role":"user","content":"what was said long ago","timestamp":1}});
    let usage = json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}});
    let reply = json!({"type":"message","id":"e2","parentId":"e1",
        "message":{"role":"assistant","content":[{"type":"text","text":"an old answer"}],"api":"a","provider":"p",
        "model":"m","usage":usage,"stopReason":"stop","timestamp":2}});
    std::fs::write(dir.join("2026-11-30_old.jsonl"), format!("{slot:255}\n{header}\n{user}\n{reply}\n")).unwrap();
    "old".to_string()
}

#[gpui::test]
fn an_archived_session_is_read_without_an_agent_and_a_message_restores_it(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"all\"\n", model());
    let id = old_session(&env);
    let mut app = App::launch(cx);
    wait_for_listed(&mut app, &id, Group::Archived);
    let list = focus_list(&mut app);
    app.wait_for("the archived row", |app| app.vcx.read_entity(&list, |l, _| l.agents_shown() == [id.clone()]));

    // `a` restores and files a session no agent runs, and starts none
    app.press("a");
    wait_for_group(&mut app, &env, &id, Group::Idle);
    wait_for_listed(&mut app, &id, Group::Idle);
    app.press("a");
    wait_for_group(&mut app, &env, &id, Group::Archived);
    wait_for_listed(&mut app, &id, Group::Archived);
    assert!(env.agents().is_empty());

    app.press("enter");
    let view = app.newest_session();
    app.wait_for("the stored conversation", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("an old answer"))
    });
    app.wait_for("the tile to say it is archived", |app| app.bounds("strip-unarchive").is_some());
    assert!(env.agents().is_empty(), "reading starts no agent");
    assert_eq!(stored(&env, &id).map(|r| r.group), Some(Group::Archived), "reading files and restores nothing");

    send(&mut app, "hi");
    wait_for_reply(&mut app, &view, "the reply to the old session", "hello from the fake");
    wait_for_group(&mut app, &env, &id, Group::Idle);
    assert_eq!(env.agents().into_iter().map(|a| a.id).collect::<Vec<_>>(), [id]);
    app.vcx.read_entity(&view, |v, _| {
        assert!(v.transcript_text().contains("an old answer"), "the history stays: {}", v.transcript_text());
    });
}

#[gpui::test]
fn a_restored_tile_of_an_archived_session_says_so_though_the_list_leaves_it_out(cx: &mut TestAppContext) {
    use crate::layouts::LayoutNode;
    use crate::workspace::{SavedSession, SavedTab, Workspace};
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let id = old_session(&env);
    let file = env.home().session_dir(env.work.path()).join("2026-11-30_old.jsonl");
    let layout = Workspace {
        tabs: vec![SavedTab {
            name: None,
            root: Some(LayoutNode::Session { agent: id.clone() }),
            left: None,
            right: None,
            focus: None,
            zoom: None,
        }],
        sessions: [(id, SavedSession { file, cwd: env.work.path().to_path_buf(), attach: None })].into(),
        ..Workspace::default()
    };
    let path = crate::workspace::path(&env.home());
    crate::guard::background(|| layout.save_to(&path)).expect("the parked layout is written");
    let mut app = App::launch(cx);
    let view = app.session();
    app.wait_for("the stored conversation", |app| {
        app.vcx.read_entity(&view, |v, _| v.transcript_text().contains("an old answer"))
    });
    app.wait_for("the tile to say it is archived", |app| app.bounds("strip-unarchive").is_some());
    assert!(env.agents().is_empty(), "restoring starts no agent");
}

#[gpui::test]
fn accepting_the_agents_offer_files_the_session_and_closes_its_tile(cx: &mut TestAppContext) {
    let say: Say = Arc::new(|body: &str| {
        if is_title_request(body) {
            text_reply("A title")
        } else if body.contains("\"type\":\"tool_result\"") {
            text_reply("all done")
        } else {
            tool_reply("t1", "archive", &json!({"action": "offer"}))
        }
    });
    let env = Env::new("", say);
    let mut app = App::launch(cx);
    app.press("ctrl-x 3");
    let view = app.newest_session();
    send(&mut app, "finish up");
    wait_for_reply(&mut app, &view, "the final reply", "all done");
    let id = env.agents().remove(0).id;
    app.wait_for("the offer under the reply", |app| app.bounds("strip-archive").is_some());
    assert_eq!(stored(&env, &id).map(|r| r.group), Some(Group::Idle), "an offer files nothing");

    app.click("strip-archive");
    wait_for_group(&mut app, &env, &id, Group::Archived);
    app.wait_for("the tile to close", |app| app.shell.read_with(&app.vcx, |s, _| s.session_views().len() == 1));
    assert_eq!(env.agents().len(), 1, "the agent runs on");
}

#[gpui::test]
fn a_working_session_is_archived_when_it_finishes_unless_cancelled(cx: &mut TestAppContext) {
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let held = gate.clone();
    let say: Say = Arc::new(move |body: &str| {
        if is_title_request(body) {
            return text_reply("A title");
        }
        let (open, moved) = &*held;
        let mut open = open.lock().unwrap();
        while !*open {
            open = moved.wait(open).unwrap();
        }
        text_reply("finished at last")
    });
    let env = Env::new("", say);
    let mut app = App::launch(cx);
    let view = app.session();
    send(&mut app, "take your time");
    app.wait_for("the agent", |_| env.agents().first().is_some_and(|a| a.running));
    let id = env.agents().remove(0).id;
    wait_for_listed(&mut app, &id, Group::Working);
    focus_list(&mut app);

    app.press("a");
    app.wait_for("the deferred archive", |app| note(app).starts_with("Scheduled "));
    app.press("a");
    app.wait_for("the cancel", |app| note(app) == "Archive cancelled");
    app.press("a");
    app.wait_for("it to be deferred again", |app| note(app).starts_with("Scheduled "));
    assert_eq!(stored(&env, &id).map(|r| r.group), Some(Group::Working), "still working");

    let (open, moved) = &*gate;
    *open.lock().unwrap() = true;
    moved.notify_all();
    wait_for_reply(&mut app, &view, "the reply", "finished at last");
    wait_for_group(&mut app, &env, &id, Group::Archived);
    assert_eq!(app.shell.read_with(&app.vcx, |s, _| s.session_views().len()), 1, "it was not filed by a press here");
    app.wait_for("the tile to say so", |app| app.bounds("strip-unarchive").is_some());
}

#[gpui::test]
fn the_pointer_on_a_row_shows_its_archive_button_which_files_the_session(cx: &mut TestAppContext) {
    let env = Env::new("[gui]\nagent_list = \"live\"\n", model());
    let mut app = App::launch(cx);
    let view = app.session();
    send_first_turn(&mut app, &view);
    let id = env.agents().remove(0).id;
    wait_for_listed(&mut app, &id, Group::Idle);
    app.wait_for("the row", |app| app.bounds("agent-row-0").is_some());
    assert!(app.bounds("row-archive-0").is_none(), "the button shows only under the pointer");

    let row = app.bounds("agent-row-0").unwrap();
    app.vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    app.wait_for("the Archive button", |app| app.bounds("row-archive-0").is_some());
    let button = app.bounds("row-archive-0").unwrap();
    assert!(row.contains(&button.origin) && button.right() <= row.right(), "inside its row: {button:?} in {row:?}");

    app.click("row-archive-0");
    wait_for_group(&mut app, &env, &id, Group::Archived);
}
