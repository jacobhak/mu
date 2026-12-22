//! Choose a model from the composer's chip, send, and see which model the real `mu` asked the provider for.

use super::*;
use crate::e2e::layout::assert_layout;

const FIRST: &str = "anthropic/picked-first";
const SECOND: &str = "anthropic/picked-second";

fn pick(app: &mut App, view: &Entity<SessionView>, query: &str, id: &str) {
    app.click("chip-model");
    app.wait_for("the model picker to list the choice", |app| {
        app.vcx.read_entity(view, |v, cx| v.model_choices(cx).iter().any(|m| m == id))
    });
    app.press(&query.chars().map(String::from).collect::<Vec<_>>().join(" "));
    app.press("enter");
    app.wait_for("the chip to show the choice", |app| {
        app.vcx.read_entity(view, |v, _| v.agent().status.model_id == id)
    });
}

#[gpui::test]
fn a_model_chosen_from_the_chip_is_the_one_the_agent_asks_for(cx: &mut TestAppContext) {
    let provider = Arc::new(|request: &str| {
        if is_title_request(request) {
            return text_reply("A title");
        }
        let (_, body) = request.split_once("\r\n\r\n").unwrap();
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        text_reply(&format!("Answered by {}", body["model"].as_str().unwrap()))
    });
    let env = Env::new("[permissions]\nmode = \"ask\"\n", provider);
    std::fs::write(
        env.home.join("models.toml"),
        format!(
            "[sets.main]\ndefault = \"anthropic/claude-sonnet-5-5\"\n\n\
             [models.\"{FIRST}\"]\ncontext_window = 100000\n\n[models.\"{SECOND}\"]\ncontext_window = 100000\n"
        ),
    )
    .expect("models.toml");
    let mut app = App::launch(cx);
    let view = app.session();

    pick(&mut app, &view, "first", FIRST);
    send(&mut app, "hi");
    wait_for_reply(&mut app, &view, "the draft's model", "Answered by picked-first");

    app.wait_for("the blocks to be laid out", |app| {
        app.bounds("block-prompt").is_some() && app.bounds("block-reply").is_some()
    });
    assert_layout(&mut app, &["chip-model", "chip-thinking"], &["composer-field", "block-prompt", "block-reply"]);

    pick(&mut app, &view, "second", SECOND);
    send(&mut app, "again");
    wait_for_reply(&mut app, &view, "the running agent's new model", "Answered by picked-second");
    assert_eq!(env.agents().len(), 1, "switching the model starts no second agent");
}
