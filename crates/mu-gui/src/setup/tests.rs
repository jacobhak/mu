//! The driver over a fake host: the shell's part is played by the test, which answers each call the acts made.
use super::*;
use mu_front::host::chatgpt::{CHATGPT_PASTE, CHATGPT_START, Url};
use mu_front::host::gateway_login::{GATEWAY_LOGIN, GATEWAY_LOGIN_CANCEL, GATEWAY_LOGIN_INPUT};
use mu_front::host::keys::{CHECK_KEY, KEY_TARGET as TARGET, KeyFacts, KeyRow, TargetKind};
use mu_front::host::models::REFRESH_SOURCE;
use mu_front::host::web::{SET_WEB, WEB_STATE as WEB_STATE_NAME, WebState};
use serde_json::json;
use std::path::Path;

pub(super) fn driver() -> Setup {
    Setup::new(Rc::new(Keymap::defaults()))
}

pub(super) fn calls(acts: &[Act]) -> Vec<(Tag, &'static str, Value)> {
    acts.iter()
        .filter_map(|a| match a {
            Act::Call { tag, name, args } => Some((tag.clone(), *name, args.clone())),
            _ => None,
        })
        .collect()
}

/// The one call the acts made, which the test answers as the host would.
pub(super) fn only_call(acts: &[Act]) -> (Tag, &'static str, Value) {
    let c = calls(acts);
    assert_eq!(c.len(), 1, "one call: {acts:?}");
    c.into_iter().next().unwrap()
}

pub(super) fn answer(s: &mut Setup, acts: &[Act], reply: Value) -> Vec<Act> {
    let (tag, _, _) = only_call(acts);
    s.reply(tag, Ok(reply))
}

fn facts() -> KeyFacts {
    KeyFacts {
        rows: vec![
            KeyRow {
                id: "anthropic".into(),
                label: "Anthropic".into(),
                kind: TargetKind::Provider,
                env_hint: "ANTHROPIC_API_KEY".into(),
                stored: true,
                env_set: false,
                routes_chat: true,
            },
            KeyRow {
                id: "openai".into(),
                label: "OpenAI".into(),
                kind: TargetKind::Provider,
                env_hint: "OPENAI_API_KEY".into(),
                stored: false,
                env_set: false,
                routes_chat: false,
            },
        ],
        chatgpt: None,
        customs: Vec::new(),
        error: None,
    }
}

pub(super) fn openai() -> Value {
    json!({
        "id": "openai",
        "label": "OpenAI",
        "env_hint": "OPENAI_API_KEY",
        "key_url": "https://platform.openai.com/api-keys",
        "kind": "Provider",
        "keyless": false,
        "asks_chat": true,
        "env_set": false,
        "stored_chat": null,
        "providers_path": "/home/u/.mu/providers.toml",
        "saved": null,
    })
}

/// The login picker's rows, and the `Panel::List` of them.
fn picker_rows(s: &Setup) -> Vec<String> {
    match s.panel() {
        Some(Panel::List(l)) => l.rows.iter().map(|r| r.label.clone()).collect(),
        other => panic!("not a list: {other:?}"),
    }
}

fn open_login(s: &mut Setup) {
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let reply = serde_json::to_value(facts()).unwrap();
    let acts = answer(s, &acts, reply);
    assert_eq!(only_call(&acts).1, GATEWAY_LOGINS);
    assert!(matches!(s.panel(), Some(Panel::List(_))), "native choices show while gateway sign-ins load");
    let acts = answer(s, &acts, json!([]));
    assert!(acts.is_empty());
}

#[test]
fn a_delayed_gateway_login_reply_preserves_the_native_selection() {
    let mut s = driver();
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let gateway = answer(&mut s, &acts, serde_json::to_value(facts()).unwrap());
    assert_eq!(only_call(&gateway).1, GATEWAY_LOGINS);
    let before = match s.panel() {
        Some(Panel::List(list)) => list.rows[list.selected].label.clone(),
        other => panic!("native login picker should be visible: {other:?}"),
    };
    s.step(1);
    let selected = match s.panel() {
        Some(Panel::List(list)) => list.rows[list.selected].label.clone(),
        other => panic!("native login picker should stay visible: {other:?}"),
    };
    assert_ne!(before, selected);
    answer(&mut s, &gateway, json!([]));
    assert!(matches!(s.panel(), Some(Panel::List(list)) if list.rows[list.selected].label == selected));
}

fn open_login_with_gateway(s: &mut Setup) {
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let acts = answer(s, &acts, serde_json::to_value(facts()).unwrap());
    let rows =
        json!([{"id": "anthropic", "label": "Claude Pro/Max (omp)"}, {"id": null, "label": "Another provider (omp)"}]);
    assert!(answer(s, &acts, rows).is_empty());
}

fn gateway_start(s: &mut Setup, row: usize) -> Vec<Act> {
    open_login_with_gateway(s);
    for _ in 0..row {
        s.step(1);
    }
    let acts = s.choose(None);
    let (tag, name, _) = only_call(&acts);
    assert_eq!(name, GATEWAY_LOGIN);
    assert!(s.panel().is_some(), "the panel waits for the program");
    s.reply(tag, Ok(Value::Null))
}

fn step(s: &mut Setup, v: Value) -> Vec<Act> {
    s.pushed(Pushed { name: GATEWAY_STEP.into(), data: v })
}

#[test]
fn the_gateways_sign_ins_are_rows_after_chatgpt() {
    let mut s = driver();
    open_login_with_gateway(&mut s);
    let rows = picker_rows(&s);
    assert_eq!(&rows[..3], ["Continue with ChatGPT", "Claude Pro/Max (omp)", "Another provider (omp)"]);
}

#[test]
fn runtime_login_rows_enter_the_optional_dependency_flow() {
    let mut s = driver();
    open_login_with_gateway(&mut s);
    let rows = picker_rows(&s);
    let at = |label: &str| rows.iter().position(|r| r == label).unwrap_or_else(|| panic!("no {label} row: {rows:?}"));
    assert_eq!(at("Antigravity"), at("Claude Code") + 1);
    assert_eq!(rows.last().map(String::as_str), Some("+ Add a custom endpoint…"));

    let acts = s.choose(Some(at("Claude Code")));
    assert_eq!(only_call(&acts).1, mu_front::host::dependencies::DEPENDENCIES);
    assert!(matches!(s.panel(), Some(Panel::Loading(_))), "the dependency state loads on the panel");
}

#[test]
fn typing_narrows_the_login_list_and_esc_clears_it_before_closing() {
    let mut s = driver();
    open_login_with_gateway(&mut s);
    let shown = |s: &Setup| match s.panel() {
        Some(Panel::List(l)) => l.shown().into_iter().map(|i| l.rows[i].label.clone()).collect::<Vec<_>>(),
        other => panic!("not a list: {other:?}"),
    };
    for c in ["O", "p", "e", "n", "A", "I"] {
        s.type_text(Some(c));
    }
    assert_eq!(shown(&s), ["API key: OpenAI"], "matched ignoring case");
    // Enter chooses the row the filter holds, not the one highlighted before.
    let acts = s.choose(None);
    assert_eq!(only_call(&acts).1, TARGET);
    assert_eq!(only_call(&acts).2, json!("openai"));

    let mut s = driver();
    open_login_with_gateway(&mut s);
    s.type_text(Some("zzz"));
    assert!(shown(&s).is_empty());
    assert!(s.choose(None).is_empty(), "nothing to choose");
    s.type_text(None);
    s.type_text(None);
    s.type_text(None);
    assert_eq!(shown(&s).len(), picker_rows(&s).len(), "Backspace takes the filter back");
    s.type_text(Some("omp"));
    s.step(1);
    assert_eq!(s.panel().and_then(|p| if let Panel::List(l) = p { Some(l.selected) } else { None }), Some(2));
    assert!(s.cancel().is_empty() && s.panel().is_some(), "Esc clears the filter first");
    assert_eq!(shown(&s).len(), picker_rows(&s).len());
    s.cancel();
    assert!(s.panel().is_none(), "then closes");
}

#[test]
fn a_gateway_sign_in_opens_its_link_asks_its_prompts_masked_and_ends_released() {
    let mut s = driver();
    let acts = gateway_start(&mut s, 1);
    assert!(acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains("signing in"))));
    let acts = step(&mut s, json!({"Url": "https://auth.example/a"}));
    assert!(acts.iter().any(|a| matches!(a, Act::Open { .. })), "{acts:?}");
    let acts = step(&mut s, json!({"Prompt": {"label": "API key:", "secret": true}}));
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(true))), "{acts:?}");
    for c in ["s", "k"] {
        s.type_text(Some(c));
    }
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!(f.value.shown(), "••", "a secret prompt's typed text is drawn as bullets");
    assert!(f.value.is_hidden() && f.label == "API key:" && f.common.notes[0].contains("https://auth.example/a"));
    let acts = s.choose(None);
    let (tag, name, args) = only_call(&acts);
    assert_eq!(name, GATEWAY_LOGIN_INPUT);
    assert_eq!(args, json!({"text": "sk"}));
    assert!(!format!("{acts:?}").contains("sk"), "the answer stays out of Debug");
    assert!(s.reply(tag, Ok(Value::Null)).is_empty());
    let acts = step(&mut s, json!({"Done": {"Ok": null}}));
    assert_eq!(calls(&acts).last().map(|c| c.1), Some(REFRESH_SOURCE));
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(false))));
    assert!(!s.open(), "{:?}", s.panel());
}

#[test]
fn esc_stops_a_gateway_sign_in_and_a_late_end_is_ignored() {
    let mut s = driver();
    gateway_start(&mut s, 2);
    let acts = s.cancel();
    assert_eq!(calls(&acts)[0].1, GATEWAY_LOGIN_CANCEL);
    assert!(!s.open());
    assert!(step(&mut s, json!({"Done": {"Err": "late"}})).is_empty());
}

#[test]
fn login_lists_the_keys_with_chatgpt_first_and_the_host_named() {
    let mut s = driver();
    open_login(&mut s);
    let rows = picker_rows(&s);
    assert_eq!(rows[0], "Continue with ChatGPT");
    assert!(rows.contains(&"API key: Anthropic".to_string()), "{rows:?}");
    assert_eq!(
        s.panel().map(|p| match p {
            Panel::List(l) => l.common.host,
            _ => None,
        }),
        Some(Some("laptop".to_string()))
    );
}

#[test]
fn a_key_row_asks_the_host_for_its_target_and_shows_the_way_to_give_one() {
    let mut s = driver();
    open_login(&mut s);
    let row = picker_rows(&s).iter().position(|r| r == "API key: OpenAI").unwrap();
    let acts = s.choose(Some(row));
    let (tag, name, args) = only_call(&acts);
    assert_eq!((name, args), (TARGET, json!("openai")));
    let acts = s.reply(tag, Ok(openai()));
    assert!(calls(&acts).is_empty(), "the key flow shows its choice and asks nothing more: {acts:?}");
    let Some(Panel::List(l)) = s.panel() else { panic!("the choice is a list") };
    assert_eq!(l.common.title, "OpenAI API key");
    assert!(l.rows.iter().any(|r| r.label == "Paste a key"), "{:?}", l.rows);
}

#[test]
fn a_pasted_key_is_masked_and_leaves_only_in_its_check() {
    let mut s = driver();
    open_login(&mut s);
    let row = picker_rows(&s).iter().position(|r| r == "API key: OpenAI").unwrap();
    let (tag, _, _) = only_call(&s.choose(Some(row)));
    s.reply(tag, Ok(openai()));

    let acts = s.choose(Some(0));
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(true))), "{acts:?}");
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert!(f.value.is_hidden() && f.value.is_empty());

    for c in "sk-test-123".chars() {
        s.type_text(Some(&c.to_string()));
    }
    s.type_text(None);
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!(f.value.shown(), "•".repeat("sk-test-12".len()), "backspace removes the last character");

    let acts = s.choose(None);
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, CHECK_KEY);
    assert!(args.to_string().contains("sk-test-12"), "the key is in the check");
    assert!(!format!("{acts:?}").contains("sk-test"), "Debug shows no key");
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(false))), "the masks are released: {acts:?}");
    let Some(Panel::Loading(c)) = s.panel() else { panic!("checking") };
    assert_eq!(c.title, "OpenAI API key");
    assert!(s.typed.is_none(), "nothing typed is kept after the send");
}

#[test]
fn a_secret_field_deletes_by_word_and_by_line_and_a_plain_field_is_the_live_editors() {
    let mut s = driver();
    open_login(&mut s);
    let row = picker_rows(&s).iter().position(|r| r == "API key: OpenAI").unwrap();
    let (tag, _, _) = only_call(&s.choose(Some(row)));
    s.reply(tag, Ok(openai()));
    s.choose(Some(0));
    assert!(s.has_field());
    assert_eq!(s.plain_field(), None, "a secret is kept by the panel, not the live editor");
    s.type_text(Some("one two three"));
    s.delete(Delete::Word);
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!(f.value.shown(), "•".repeat("one two ".len()));
    s.delete(Delete::Line);
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert!(f.value.is_empty());
}

#[test]
fn esc_in_the_paste_field_writes_nothing_and_closes() {
    let mut s = driver();
    open_login(&mut s);
    let row = picker_rows(&s).iter().position(|r| r == "API key: OpenAI").unwrap();
    let (tag, _, _) = only_call(&s.choose(Some(row)));
    s.reply(tag, Ok(openai()));
    s.choose(Some(0));
    s.type_text(Some("sk-half"));

    let acts = s.cancel();
    assert!(calls(&acts).is_empty(), "no call: nothing is saved: {acts:?}");
    assert!(acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains("no key was saved"))));
    assert!(s.panel().is_none(), "the panel closes");
}

#[test]
fn a_late_reply_to_a_cancelled_login_is_ignored() {
    let mut s = driver();
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    assert!(s.cancel().is_empty());
    assert!(s.reply(tag, Ok(serde_json::to_value(facts()).unwrap())).is_empty());
    assert!(s.panel().is_none(), "a reply that comes late opens nothing");
}

#[test]
fn a_chatgpt_sign_in_shows_the_link_and_sends_the_paste_under_its_flow() {
    let mut s = driver();
    let acts = s.start(Start::ChatGpt, Some("laptop".into()), Path::new("/w"));
    let (tag, name, args) = only_call(&acts);
    assert_eq!(name, CHATGPT_START);
    assert!(args.is_null(), "the host mints the sign-in's id, so the start names none");
    let flow = 42;
    let acts = s.reply(tag, Ok(json!({ "flow": flow })));
    assert!(acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains("signing in"))), "{acts:?}");

    let url = "https://auth.openai.com/oauth/authorize?client_id=app_mu&state=7Hc2";
    let pushed = Pushed {
        name: mu_front::host::chatgpt::URL.into(),
        data: serde_json::to_value(Url { flow, url: url.into() }).unwrap(),
    };
    let acts = s.pushed(pushed);
    assert!(acts.iter().any(|a| matches!(a, Act::Open { .. })), "the link opens: {acts:?}");
    let Some(Panel::Link(l)) = s.panel() else { panic!("the link screen") };
    assert_eq!(l.url, url);

    for c in "http://localhost/cb?code=c".chars() {
        s.type_text(Some(&c.to_string()));
    }
    let acts = s.choose(None);
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, CHATGPT_PASTE);
    assert_eq!(args["flow"], json!(flow));
    assert!(!format!("{acts:?}").contains("code=c"), "the redirect is not in Debug");
}

#[test]
fn a_late_sign_in_push_of_another_flow_is_dropped() {
    let mut s = driver();
    let acts = s.start(Start::ChatGpt, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    s.reply(tag, Ok(json!({ "flow": 42 })));
    let pushed = Pushed {
        name: mu_front::host::chatgpt::URL.into(),
        data: serde_json::to_value(Url { flow: 99, url: "https://auth.openai.com/old".into() }).unwrap(),
    };
    let acts = s.pushed(pushed);
    assert!(!acts.iter().any(|a| matches!(a, Act::Open { .. })), "another sign-in's link opens nothing: {acts:?}");
    assert!(!matches!(s.panel(), Some(Panel::Link(l)) if l.url.contains("old")));
}

#[test]
fn web_search_lists_its_backends_and_saves_the_one_chosen() {
    let mut s = driver();
    let acts = s.start(Start::Web, Some("laptop".into()), Path::new("/w"));
    let (tag, name, _) = only_call(&acts);
    assert_eq!(name, WEB_STATE_NAME);
    let acts = s.reply(tag, Ok(serde_json::to_value(WebState::default()).unwrap()));
    assert!(acts.is_empty(), "{acts:?}");
    let Some(Panel::List(l)) = s.panel() else { panic!("the backends") };
    assert_eq!(l.rows.len(), 7, "the seven backends in fixed order");
    assert_eq!(l.rows.last().unwrap().label, "Off");
    let acts = s.choose(Some(6));
    let (_, name, _) = only_call(&acts);
    assert_eq!(name, SET_WEB);
}

#[test]
fn a_late_web_pick_is_refused_once_the_flow_is_gone() {
    let mut s = driver();
    let acts = s.start(Start::Web, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    s.reply(tag, Ok(serde_json::to_value(WebState::default()).unwrap()));
    s.cancel();
    assert!(s.panel().is_none());
    assert!(s.choose(Some(0)).is_empty(), "no picker, nothing chosen");
}

#[test]
fn mcp_add_reads_the_servers_then_the_wizard_asks_its_lines() {
    let mut s = driver();
    let acts = s.start(Start::McpAdd, Some("laptop".into()), Path::new("/w"));
    let (tag, name, _) = only_call(&acts);
    assert_eq!(name, mu_front::host::mcp::MCP_SERVERS);
    let acts = s.reply(tag, Ok(json!({ "servers": [], "warnings": [], "found": [] })));
    let (tag, name, _) = only_call(&acts);
    assert_eq!(name, mu_front::host::mcp::MCP_ENV_SET);
    s.reply(tag, Ok(json!([])));
    let Some(Panel::List(l)) = s.panel() else { panic!("the wizard's source") };
    assert_eq!(l.common.title, "Add an MCP server");
    let custom = l.rows.iter().position(|r| r.label.starts_with("Custom command")).unwrap();
    assert!(s.choose(Some(custom)).is_empty(), "a wizard's pick asks the host nothing");
    let Some(Panel::Field(f)) = s.panel() else { panic!("the command line is a text step") };
    assert!(!f.value.is_hidden(), "wizard lines are shown as typed");
    assert_eq!(f.buttons.primary, Some("Next"));
}

#[test]
fn mcp_environment_values_are_masked_while_typed_and_unmasked_after() {
    let mut s = driver();
    let acts = s.start(Start::McpAdd, Some("laptop".into()), Path::new("/w"));
    let acts = answer(&mut s, &acts, json!({ "servers": [], "warnings": [], "found": [] }));
    answer(&mut s, &acts, json!([]));
    let custom = picker_rows(&s).iter().position(|r| r.starts_with("Custom command")).unwrap();
    s.choose(Some(custom));
    s.type_text(Some("npx srv"));
    let acts = s.choose(None);
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(true))), "{acts:?}");
    let Some(Panel::Field(f)) = s.panel() else { panic!("the environment line") };
    assert!(f.label.starts_with("Environment") && f.value.is_hidden());
    s.type_text(Some("GITHUB_TOKEN=ghp_9xQ4Lr"));
    let Some(Panel::Field(f)) = s.panel() else { panic!("the environment line") };
    assert_eq!(f.value.shown(), "•".repeat("GITHUB_TOKEN=ghp_9xQ4Lr".len()), "the value is drawn as bullets");
    assert!(!format!("{f:?}").contains("ghp_"), "Debug shows no secret");
    let acts = s.choose(None);
    assert!(acts.iter().any(|a| matches!(a, Act::Mask(false))), "{acts:?}");
    let save_to = picker_rows(&s);
    assert!(save_to.iter().any(|r| r.starts_with("User")), "{save_to:?}");
}

#[test]
fn tab_moves_focus_to_cancel_on_a_field_panel() {
    let mut s = driver();
    let acts = s.start(Start::McpAdd, Some("laptop".into()), Path::new("/w"));
    let acts = answer(&mut s, &acts, json!({ "servers": [], "warnings": [], "found": [] }));
    answer(&mut s, &acts, json!([]));
    let custom = picker_rows(&s).iter().position(|r| r.starts_with("Custom command")).unwrap();
    s.choose(Some(custom));
    let Some(Panel::Field(f)) = s.panel() else { panic!("expected field panel, got {:?}", s.panel()) };
    assert_eq!(f.buttons.focus.active(2), Some(1), "primary button is active by default");
    let tab = mu_front::keys::Key::plain(mu_front::keys::KeyCode::Tab);
    assert!(s.button_key(&tab).is_some(), "Tab is consumed by the button row");
    let Some(Panel::Field(f)) = s.panel() else { panic!("still on field panel") };
    assert_eq!(f.buttons.focus.active(2), Some(0), "Tab moves focus to Cancel");
    let _ = s.choose(None);
    assert!(matches!(s.panel(), None | Some(Panel::List(_))), "Return on Cancel leaves the field");
}

#[test]
fn a_panel_with_no_flow_is_closed_and_steps_wrap() {
    let mut s = driver();
    assert!(!s.open() && s.panel().is_none());
    s.step(1);
    open_login(&mut s);
    let n = picker_rows(&s).len();
    s.step(-1);
    let Some(Panel::List(l)) = s.panel() else { panic!("list") };
    assert_eq!(l.selected, n - 1, "up from the first row wraps to the last");
}

#[test]
fn a_gateway_that_cannot_list_its_sign_ins_is_said_not_swallowed() {
    let mut s = driver();
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let acts = answer(&mut s, &acts, serde_json::to_value(facts()).unwrap());
    let (tag, _, _) = only_call(&acts);
    s.reply(tag, Err("the gateway is not running".into()));
    match s.panel() {
        Some(Panel::List(l)) => {
            let said = l.common.status.map(|st| st.line.to_string()).unwrap_or_default();
            assert!(said.contains("gateway") && said.contains("is not running"), "{said:?}");
            assert!(!l.rows.is_empty(), "the keys still list");
        }
        other => panic!("not a list: {other:?}"),
    }
}

#[test]
fn a_push_the_app_cannot_read_is_a_failure_not_silence() {
    let mut s = driver();
    for name in [chatgpt_host::URL, chatgpt_host::NOTICE, chatgpt_host::DONE, GATEWAY_STEP, "mcp_login_url"] {
        let acts = s.pushed(Pushed { name: name.into(), data: json!("garbled") });
        assert!(
            acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("Unreadable") || t.contains("unreadable"))),
            "{name}: {acts:?}"
        );
    }
}

fn esc_hint(s: &Setup) -> String {
    match s.panel() {
        Some(Panel::List(l)) => l.hints.iter().find(|(k, _)| *k == "Esc").map(|(_, what)| what.to_string()).unwrap(),
        other => panic!("not a list: {other:?}"),
    }
}

/// Each screen's Esc does what its footer names: "Back" goes one step back, "Close" ends the flow.
#[test]
fn esc_does_what_the_screens_hint_names() {
    let mut s = driver();
    open_login(&mut s);
    assert_eq!(esc_hint(&s), "Close");
    assert!(s.cancel().is_empty() && !s.open());

    let mut s = driver();
    open_login(&mut s);
    s.chatgpt_signed_in = true;
    s.choose(Some(0));
    assert_eq!(esc_hint(&s), "Back");
    let acts = s.cancel();
    assert_eq!(only_call(&acts).1, KEY_ROWS, "back is the login picker, read again");
    assert!(s.open() && matches!(s.panel(), Some(Panel::Loading(_))));
    let acts = answer(&mut s, &acts, serde_json::to_value(facts()).unwrap());
    answer(&mut s, &acts, json!([]));
    assert_eq!(esc_hint(&s), "Close");

    let mut s = driver();
    s.show(
        login::logout(vec![login::row("Anthropic", "remove this key", false)], None),
        Pick::Logout(vec!["a".into()]),
    );
    assert_eq!(esc_hint(&s), "Close");
    s.cancel();
    assert!(!s.open());
}

/// A wait has its Cancel on screen and in Esc; either leaves, and what answers late is dropped.
#[test]
fn a_wait_is_left_by_esc_and_by_its_button() {
    use crate::views::setup::Hit;
    for by_button in [false, true] {
        let mut s = driver();
        let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
        let (tag, _, _) = only_call(&acts);
        assert!(matches!(s.panel(), Some(Panel::Loading(_))));
        if by_button {
            s.press(Hit::Leading(0))
        } else {
            s.cancel()
        };
        assert!(!s.open(), "by_button={by_button}");
        assert!(s.reply(tag, Ok(serde_json::to_value(facts()).unwrap())).is_empty());
        assert!(!s.open(), "a late answer opens nothing");
    }
}

#[test]
fn esc_while_a_key_is_checked_ends_the_flow_and_the_late_verdict_is_dropped() {
    for by_button in [false, true] {
        let mut s = driver();
        open_login(&mut s);
        let row = picker_rows(&s).iter().position(|r| r == "API key: OpenAI").unwrap();
        let (tag, _, _) = only_call(&s.choose(Some(row)));
        s.reply(tag, Ok(openai()));
        s.choose(Some(0));
        s.type_text(Some("sk-test"));
        let (tag, name, _) = only_call(&s.choose(None));
        assert_eq!(name, CHECK_KEY);
        assert!(matches!(s.panel(), Some(Panel::Loading(_))), "checking");
        let acts = if by_button { s.press(crate::views::setup::Hit::Leading(0)) } else { s.cancel() };
        assert!(calls(&acts).is_empty());
        assert!(acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains("no key was saved"))), "{acts:?}");
        assert!(!s.open(), "the panel does not come back");
        let late = s.reply(tag, Ok(json!({"Valid": null})));
        assert!(calls(&late).is_empty() && !s.open(), "{late:?}");
    }
}

#[test]
fn dependencies_run_on_the_setup_host_and_use_the_dependency_picker() {
    use mu_front::host::dependencies::DEPENDENCIES;

    let mut s = driver();
    let acts = s.start(Start::Dependencies, Some("devbox".into()), Path::new("/w"));
    let (tag, name, _) = only_call(&acts);
    assert_eq!(name, DEPENDENCIES);
    assert_eq!(tag.note, "dependency:1:1");
    let acts = s.reply(
        tag,
        Ok(json!([{
            "id": "omp", "label": "omp", "purpose": "gateway", "source": "pinned", "state": "missing",
            "enabled": false, "actions": ["install"], "guidance": []
        }])),
    );
    assert!(acts.is_empty());
    assert!(
        matches!(s.panel(), Some(Panel::List(ref l)) if l.common.title == "Dependencies" && l.common.host.as_deref() == Some("devbox"))
    );
    s.choose(Some(0));
    assert!(matches!(s.panel(), Some(Panel::List(ref l)) if l.common.title == "omp"));
}
