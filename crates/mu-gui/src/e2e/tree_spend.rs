use super::{App, Env, text_reply};
use crate::{guard, launch, views::composer::bar_facts};
use gpui::{AppContext, TestAppContext};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

fn stored_session(env: &Env, n: u8, parent: Option<&Path>, cost: f64) -> PathBuf {
    let id = format!("00000000-0000-4000-8000-{n:012}");
    let path = env.home.join(format!("2026-01-01T00-00-{n:02}-000Z_{id}.jsonl"));
    let mut header = json!({"type":"session","version":3,"id":id,
        "timestamp":format!("2026-01-01T00:00:{n:02}.000Z"),"cwd":env.work.path()});
    if let Some(parent) = parent {
        header["parentSession"] = json!(parent);
    }
    let prompt = json!({"type":"message","id":"00000001","parentId":null,
        "message":{"role":"user","content":"original prompt","timestamp":1}});
    let reply = json!({"type":"message","id":"00000002","parentId":"00000001","message":{
        "role":"assistant","content":[{"type":"text","text":"stored reply"}],
        "api":"anthropic-messages","provider":"anthropic","model":"claude-sonnet-5-5",
        "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":cost}},
        "stopReason":"stop","timestamp":2}});
    std::fs::write(&path, format!("{header}\n{prompt}\n{reply}\n")).expect("the stored session");
    path
}

#[gpui::test]
fn resumed_session_shows_descendant_spend(cx: &mut TestAppContext) {
    let env = Env::new("", Arc::new(|_| text_reply("unused")));
    let root = stored_session(&env, 1, None, 1.0);
    // No live jobs: the host must discover both descendants from their session headers.
    let child = stored_session(&env, 2, Some(&root), 0.25);
    stored_session(&env, 3, Some(&child), 0.50);
    stored_session(&env, 4, None, 8.00);
    let id = guard::background(|| launch::resume_agent(&env.mu(), env.work.path(), &root)).expect("the resumed agent");

    let mut app = App::launch(cx);
    app.shell.update_in(&mut app.vcx, |s, window, cx| s.show_agent(id.clone(), window, cx));
    let view = app
        .shell
        .read_with(&app.vcx, |s, cx| s.session_views().into_iter().find(|v| v.read(cx).agent_id() == Some(&id)))
        .expect("the resumed agent's tile");
    app.wait_for("the session bar to show $1.00 (+0.75)", |app| {
        app.vcx.read_entity(&view, |v, _| bar_facts(v.agent(), Instant::now()).cost == "$1.00 (+0.75)")
    });
}
