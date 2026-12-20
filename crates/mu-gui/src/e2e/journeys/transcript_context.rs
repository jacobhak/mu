use super::*;

fn open_menu(app: &mut App, block: &'static str) {
    let at = app.bounds(block).unwrap().center();
    let none = gpui::Modifiers::none();
    app.vcx.simulate_mouse_down(at, gpui::MouseButton::Right, none);
    app.vcx.simulate_mouse_up(at, gpui::MouseButton::Right, none);
    app.wait_for("the transcript menu", |app| app.bounds("context-copy-block").is_some());
}

fn select_both_blocks(app: &mut App) {
    let from = app.bounds("block-prompt").unwrap().center();
    let to = app.bounds("block-reply").unwrap().center();
    app.drag(from, to);
}

#[gpui::test]
fn prompts_and_replies_have_no_disclosure_and_stay_visible(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    app.wait_for("the completed reply", |app| app.vcx.read_entity(&view, |v, _| !v.agent().busy()));

    for _ in 0..3 {
        app.press("ctrl-shift-r home z");
        app.drain();
        assert!(app.bounds("block-prompt").is_some());
        assert!(app.bounds("block-reply").is_some());
        assert!(app.bounds("outline-collapse").is_none());
        assert!(app.bounds("outline-expand").is_none());
        app.press("left right y");
        assert_eq!(app.clipboard().as_deref(), Some("hi"));
        app.press("down z left right y");
        assert_eq!(app.clipboard().as_deref(), Some("hello from the fake"));
        app.press("escape ctrl-o");
    }
}

#[gpui::test]
fn quote_selection_and_quote_block_have_distinct_scopes(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);

    open_menu(&mut app, "block-reply");
    assert!(app.bounds("context-quote-selection").is_none(), "a right click alone doesn't select text");
    app.press("escape");
    select_both_blocks(&mut app);
    open_menu(&mut app, "block-reply");
    assert!(app.bounds("context-quote-selection").is_some());
    app.click("context-quote");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx).trim(), "> hello from the fake"));

    select_both_blocks(&mut app);
    open_menu(&mut app, "block-reply");
    app.click("context-quote-selection");
    app.vcx.read_entity(&view, |v, cx| {
        assert_eq!(v.composer_text(cx).trim(), "> hello from the fake\n\n> hi\n\n> hello from the fake");
    });
}

#[gpui::test]
fn reply_picker_takes_the_keys_from_a_transcript_selection(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);
    select_both_blocks(&mut app);
    app.press("ctrl-r home shift-right enter");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx).trim(), "> hello from"));
}

#[gpui::test]
fn transcript_menu_opens_the_browser_or_the_reply_picker(cx: &mut TestAppContext) {
    let _env = env();
    let mut app = App::launch(cx);
    let view = a_short_conversation(&mut app);

    select_both_blocks(&mut app);
    open_menu(&mut app, "block-prompt");
    assert!(app.bounds("context-pick-reply").is_none(), "a prompt is not a reply");
    app.click("context-browse-transcript");
    assert!(!app.vcx.read_entity(&view, |v, _| v.wants_composer()), "the browser takes the keys");
    app.press("home y escape");
    assert_eq!(app.clipboard().as_deref(), Some("hi"), "the browser can copy the first block");
    assert!(app.vcx.read_entity(&view, |v, _| v.wants_composer()), "one Escape returns to the composer");

    open_menu(&mut app, "block-reply");
    app.click("context-pick-reply");
    assert!(!app.vcx.read_entity(&view, |v, _| v.wants_composer()), "the picker takes the keys");
    app.click("reply-unit-0");
    app.click("reply-quote");
    app.vcx.read_entity(&view, |v, cx| assert_eq!(v.composer_text(cx).trim(), "> hello from the fake"));
}
