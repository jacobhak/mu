//! What the flows that own input do, pinned from outside: `App` over a host that records its calls
//! (the gateway login tests' `Fake` is the template). The flows' own state machines have tests beside
//! them; these are the guarantees that cross the flow, the composer, the transcript and the host.

use super::keys::tests::{in_local, press, test_app_with_commands, transcript_text};
use super::*;
use crate::custom::panel::{Destinations, Fetch, Probe};
use crate::host::chatgpt as hchat;
use crate::host::custom::{CUSTOM_FETCH, CUSTOM_OPEN, Open};
use crate::host::keys::{self as hkeys, KeyInfo};
use crate::host::mcp::{self as hmcp, McpServers};
use crate::host::mcp_login as hlogin;
use crate::host::web::{WEB_STATE, WebState};
use crate::host::{Answer as HostAnswer, Host, HostInfo, Pushed, encode};
use crate::text::line::line_text;
use crate::widgets::overlay::KeyOption;
use crate::widgets::select::SelectView;
use crossterm::event::{KeyCode, KeyModifiers};
use mu_front::host::credential::KeyChoice;
use mu_provider::auth::check::Check;
use serde::Serialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

type Calls = Rc<RefCell<Vec<(String, Value)>>>;
type Reply = Result<Value, String>;

fn ok<T: Serialize>(v: T) -> Reply {
    Ok(serde_json::to_value(v).unwrap())
}

/// Answers each call at once from a table and records the calls.
struct Fake {
    info: HostInfo,
    calls: Calls,
    replies: HashMap<&'static str, Reply>,
}

impl Host for Fake {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, name: &str, args: Value) -> HostAnswer {
        self.calls.borrow_mut().push((name.to_string(), args));
        HostAnswer::Ready(self.replies.get(name).cloned().unwrap_or_else(|| Err(format!("unexpected call {name}"))))
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        None
    }
}

/// Answers each call when the test says so, as a remote host does.
struct Gated {
    info: HostInfo,
    calls: Calls,
    waiting: RefCell<Vec<(String, oneshot::Sender<Reply>)>>,
}

impl Gated {
    fn answer(&self, name: &str, r: Reply) {
        let at = self.waiting.borrow().iter().position(|(n, _)| n == name).expect("no such call waits");
        let _ = self.waiting.borrow_mut().remove(at).1.send(r);
    }
}

impl Host for Gated {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn call(&self, name: &str, args: Value) -> HostAnswer {
        self.calls.borrow_mut().push((name.to_string(), args));
        let (tx, rx) = oneshot::channel();
        self.waiting.borrow_mut().push((name.to_string(), tx));
        HostAnswer::Pending(Box::pin(async move { rx.await.unwrap_or_else(|_| Err("dropped".into())) }))
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        None
    }
}

fn history() -> PathBuf {
    std::env::temp_dir().join(format!("mu-flow-pins-{}", uuid::Uuid::new_v4())).join("history.jsonl")
}

fn app_with(replies: Vec<(&'static str, Reply)>) -> (App, Calls, PathBuf) {
    let hist = history();
    let (mut app, _cmds) = test_app_with_commands(hist.clone());
    let calls = Calls::default();
    app.host =
        Rc::new(Fake { info: HostInfo::default(), calls: calls.clone(), replies: replies.into_iter().collect() });
    (app, calls, hist)
}

fn names(calls: &Calls) -> Vec<String> {
    calls.borrow().iter().map(|(n, _)| n.clone()).collect()
}

/// The calls whose arguments hold `secret`, with how many times each does.
fn mentioning(calls: &Calls, secret: &str) -> Vec<(String, usize)> {
    let hits = |args: &Value| args.to_string().matches(secret).count();
    calls.borrow().iter().filter(|(_, a)| hits(a) > 0).map(|(n, a)| (n.clone(), hits(a))).collect()
}

fn type_text(app: &mut App, s: &str) {
    for c in s.chars() {
        app.on_terminal(press(KeyCode::Char(c), KeyModifiers::NONE));
    }
}

fn enter(app: &mut App) {
    app.on_terminal(press(KeyCode::Enter, KeyModifiers::NONE));
}

fn esc(app: &mut App) {
    app.on_terminal(press(KeyCode::Esc, KeyModifiers::NONE));
}

fn screen(app: &App) -> String {
    let Some(sel) = app.dialogs.shown.as_ref().and_then(|o| o.select()) else { return String::new() };
    sel.render(120, 60, &app.keys).0.iter().map(line_text).collect::<Vec<_>>().join("\n")
}

fn exa() -> KeyInfo {
    crate::host::keys::builtin_info("exa").unwrap()
}

async fn pump(app: &mut App, ui: &mut UnboundedReceiver<UiMsg>) {
    let m = tokio::time::timeout(Duration::from_secs(5), ui.recv()).await.expect("no reply came").expect("closed");
    app.on_ui(m);
}

const KEY: &str = "sk-PINNED-SECRET-0123456789";

#[test]
fn a_typed_key_is_in_the_check_and_save_arguments_and_nowhere_else() {
    let saved = vec![hkeys::CHECK_KEY, hkeys::SAVE_KEY];
    let cases = [
        (ok(Check::Valid), saved.clone()),
        (ok(Check::Unchecked), saved.clone()),
        (ok(Check::Unreachable("down".into())), saved),
        (ok(Check::Rejected("refused".into())), vec![hkeys::CHECK_KEY]),
    ];
    for (check, expected) in cases {
        let unreachable = check.as_ref().is_ok_and(|v| v.to_string().contains("Unreachable"));
        let replies =
            vec![(hkeys::KEY_TARGET, ok(Some(exa()))), (hkeys::CHECK_KEY, check.clone()), (hkeys::SAVE_KEY, ok(()))];
        let (mut app, calls, hist) = app_with(replies);
        in_local(async {
            app.start_key_flow(exa(), None, None);
            app.on_key_choice("exa", KeyOption::Paste);
            app.dialogs.shown = None;
            type_text(&mut app, KEY);
            enter(&mut app);
            assert!(app.prompt.composer.is_empty() && app.prompt.composer.secret_text().is_empty());
            if unreachable {
                let held = screen(&app);
                assert!(held.contains("Save anyway") && !held.contains("PINNED"), "{held}");
                assert_eq!(mentioning(&calls, KEY).len(), 1, "only the check has it so far");
                app.on_key_choice("exa", KeyOption::SaveAnyway);
            }
        });
        let hits = mentioning(&calls, KEY);
        let got: Vec<&str> = hits.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(got, expected, "{check:?}");
        assert!(hits.iter().all(|(_, n)| *n == 1), "one copy per call: {hits:?}");
        assert_eq!(names(&calls).iter().filter(|n| *n == hkeys::CHECK_KEY).count(), 1);

        let checked = calls.borrow().iter().find(|(n, _)| n == hkeys::CHECK_KEY).unwrap().1.clone();
        let (id, choice): (String, KeyChoice) = serde_json::from_value(checked).unwrap();
        assert!(!format!("{choice:?}").contains("PINNED"), "Debug does not show the key");
        assert_eq!((id.as_str(), choice), ("exa", KeyChoice::literal(KEY)));

        let shown = transcript_text(&app);
        assert!(!shown.contains("PINNED"), "{shown}");
        assert!(!screen(&app).contains("PINNED"));
        assert!(app.flows.key().is_none_or(|f| !f.has_pending()), "no copy is held once the flow is done");
        assert!(!hist.exists(), "nothing typed is written to history");
    }
}

/// A sign-in that waits for a redirect URL: the paste is cleared before the host hears of it.
fn assert_redirect_goes_only_to(app: &mut App, calls: &Calls, hist: &Path, paste: &'static str, flow: u64) {
    const REDIRECT: &str = "http://localhost:1455/auth/callback?code=REDIRECT-SECRET-CODE&state=s";
    assert!(app.typing(), "the composer is locked to the redirect URL");
    type_text(app, REDIRECT);
    assert_eq!(app.prompt.composer.text(), REDIRECT);
    enter(app);
    assert!(app.prompt.composer.is_empty() && app.prompt.composer.secret_text().is_empty());
    assert!(app.typing(), "the composer stays locked until the sign-in ends");
    let hits = mentioning(calls, "REDIRECT-SECRET-CODE");
    assert_eq!(hits, [(paste.to_string(), 1)]);
    let sent = calls.borrow().iter().find(|(n, _)| n == paste).unwrap().1.clone();
    assert_eq!(sent, json!({"flow": flow, "text": REDIRECT}));
    let shown = transcript_text(app);
    assert!(shown.contains("checking the redirect URL…") && !shown.contains("REDIRECT-SECRET"), "{shown}");
    assert!(!hist.exists(), "nothing typed is written to history");
}

#[test]
fn a_pasted_chatgpt_redirect_is_cleared_from_the_composer_and_never_printed() {
    let replies = vec![(hchat::CHATGPT_START, ok(serde_json::json!({ "flow": 1 }))), (hchat::CHATGPT_PASTE, ok(()))];
    let (mut app, calls, hist) = app_with(replies);
    in_local(async {
        app.start_chatgpt();
        let flow = app.flows.chatgpt().unwrap().id;
        assert_redirect_goes_only_to(&mut app, &calls, &hist, hchat::CHATGPT_PASTE, flow);
    });
}

#[test]
fn a_pasted_mcp_login_redirect_is_cleared_from_the_composer_and_never_printed() {
    let replies = vec![
        (hmcp::MCP_NAMES, ok(vec!["srv"])),
        (hlogin::MCP_LOGIN_START, ok(serde_json::json!({ "flow": 1 }))),
        (hlogin::MCP_LOGIN_PASTE, ok(())),
    ];
    let (mut app, calls, hist) = app_with(replies);
    in_local(async {
        app.run_mcp_login("srv");
        let flow = app.flows.mcp_login().unwrap().id;
        assert_redirect_goes_only_to(&mut app, &calls, &hist, hlogin::MCP_LOGIN_PASTE, flow);
    });
}

fn no_servers() -> McpServers {
    McpServers::default()
}

fn dests() -> Destinations {
    Destinations { providers: "/p/providers.toml".into(), auth: "/p/auth.json".into() }
}

fn start_replies() -> Vec<(&'static str, Reply)> {
    vec![
        (WEB_STATE, ok(WebState::default())),
        (hkeys::KEY_TARGET, ok(Some(exa()))),
        (hchat::CHATGPT_START, ok(serde_json::json!({ "flow": 1 }))),
        (hchat::CHATGPT_CANCEL, ok(())),
        (hmcp::MCP_NAMES, ok(vec!["srv"])),
        (hlogin::MCP_LOGIN_START, ok(serde_json::json!({ "flow": 1 }))),
        (hmcp::MCP_SERVERS, ok(no_servers())),
        (hmcp::MCP_ENV_SET, ok(Vec::<String>::new())),
        (CUSTOM_OPEN, ok(Open { names: vec![], keys: vec![], dests: dests() })),
    ]
}

#[test]
fn starting_a_flow_releases_a_waiting_web_setup_with_false() {
    type Start = (&'static str, fn(&mut App));
    let starters: [Start; 6] = [
        ("a key flow", |a| a.start_key_flow(exa(), None, None)),
        ("a ChatGPT sign-in", |a| a.start_chatgpt()),
        ("an MCP sign-in", |a| a.run_mcp_login("srv")),
        ("the MCP wizard", |a| a.mcp_cmd("add")),
        ("the custom panel", |a| a.start_custom_wizard()),
        ("another web setup", |a| a.start_web_wizard(None)),
    ];
    for (name, start) in starters {
        let (mut app, _calls, _) = app_with(start_replies());
        let (tx, mut waiting) = oneshot::channel();
        app.start_web_wizard(Some(tx));
        assert!(app.flows.web().is_some(), "{name}");
        assert!(waiting.try_recv().is_err(), "{name}: the call still waits");
        in_local(async { start(&mut app) });
        assert_eq!(waiting.try_recv(), Ok(false), "{name} releases the waiting setup");
    }

    // The same when the setup waits inside the key flow it started.
    let (mut app, _calls, _) = app_with(start_replies());
    let (tx, mut waiting) = oneshot::channel();
    app.start_web_wizard(Some(tx));
    app.on_web_pick(Some(2));
    app.on_web_pick(Some(1));
    app.on_web_pick(Some(3));
    assert!(app.flows.key().is_some_and(|f| f.holds_web()), "the setup waits inside the key flow");
    assert!(waiting.try_recv().is_err());
    in_local(async { app.start_chatgpt() });
    assert_eq!(waiting.try_recv(), Ok(false), "a flow that displaces the key flow releases it too");
}

#[test]
fn displacing_the_custom_panel_gives_the_composer_back() {
    type Start = (&'static str, fn(&mut App));
    let starters: [Start; 3] = [
        ("a key flow", |a| a.start_key_flow(exa(), None, None)),
        ("the web setup", |a| a.start_web_wizard(None)),
        ("the MCP wizard", |a| a.mcp_cmd("add")),
    ];
    for (name, start) in starters {
        let (mut app, _calls, _) = app_with(start_replies());
        in_local(async {
            app.prompt.composer.set_text("kept");
            app.start_custom_wizard();
            assert!(app.custom_wizard_active(), "{name}");
            assert_eq!(app.prompt.composer.text(), "", "{name}: the draft is taken aside");
            start(&mut app);
            assert!(!app.custom_wizard_active(), "{name}");
            assert!(!matches!(app.dialogs.shown, Some(Overlay::Custom { .. })), "{name}: its screen is gone");
            assert_eq!(app.prompt.composer.text(), "kept", "{name}: the draft is back");
            app.restore_queued(vec![UserInput::from("queued")]);
            assert!(app.prompt.held_back.is_empty(), "{name}: the composer takes text again");
            assert!(app.prompt.composer.text().contains("queued"), "{name}");
        });
    }
}

#[test]
fn a_late_result_of_an_old_sign_in_is_dropped_whatever_it_carries() {
    // ChatGPT: flow 1 is cancelled and flow 2 waits when flow 1's url, notice and end arrive.
    let replies = vec![(hchat::CHATGPT_START, ok(serde_json::json!({ "flow": 1 }))), (hchat::CHATGPT_CANCEL, ok(()))];
    let (mut app, _calls, _) = app_with(replies);
    in_local(async {
        app.start_chatgpt();
        esc(&mut app);
        app.start_chatgpt();
        // The host's answer for this start (the fake answers each call once): its own id.
        let _ = app.flows.active.reply(mu_front::flow::Tag::owned(2, 1), Ok(serde_json::json!({ "flow": 2 })));
        let current = app.flows.chatgpt().unwrap().id;
        assert_eq!(current, 2);
        let push = |app: &mut App, name: &str, data: Value| app.on_pushed(Pushed { name: name.into(), data });
        push(&mut app, hchat::URL, encode(&hchat::Url { flow: 1, url: "https://auth.openai.com/old-link".into() }));
        push(&mut app, hchat::NOTICE, encode(&hchat::Notice { flow: 1, text: "old notice".into() }));
        push(&mut app, hchat::DONE, encode(&hchat::Done { flow: 1, error: Some("old failure".into()) }));
        let shown = transcript_text(&app);
        assert!(
            !shown.contains("old-link") && !shown.contains("old notice") && !shown.contains("old failure"),
            "{shown}"
        );
        assert_eq!(app.flows.chatgpt().map(|f| f.id), Some(current), "the waiting sign-in survives");
        assert!(app.typing());
        push(&mut app, hchat::URL, encode(&hchat::Url { flow: 2, url: "https://auth.openai.com/new-link".into() }));
        assert!(transcript_text(&app).contains("new-link"), "the current flow's url is shown");
    });

    // MCP: the same for a server's sign-in.
    let replies = vec![
        (hmcp::MCP_NAMES, ok(vec!["srv"])),
        (hlogin::MCP_LOGIN_START, ok(serde_json::json!({ "flow": 1 }))),
        (hlogin::MCP_LOGIN_CANCEL, ok(())),
    ];
    let (mut app, _calls, _) = app_with(replies);
    in_local(async {
        app.run_mcp_login("srv");
        esc(&mut app);
        app.run_mcp_login("srv");
        let _ = app.flows.active.reply(mu_front::flow::Tag::owned(2, 1), Ok(serde_json::json!({ "flow": 2 })));
        let current = app.flows.mcp_login().unwrap().id;
        assert_eq!(current, 2);
        let push = |app: &mut App, name: &str, data: Value| app.on_pushed(Pushed { name: name.into(), data });
        push(&mut app, hlogin::URL, encode(&hlogin::Url { flow: 1, url: "https://auth.example/old-link".into() }));
        push(&mut app, hlogin::NOTICE, encode(&hlogin::Notice { flow: 1, text: "old notice".into() }));
        push(&mut app, hlogin::DONE, encode(&hlogin::Done { flow: 1, error: Some("old failure".into()) }));
        let shown = transcript_text(&app);
        assert!(
            !shown.contains("old-link") && !shown.contains("old notice") && !shown.contains("old failure"),
            "{shown}"
        );
        assert_eq!(app.flows.mcp_login().map(|f| f.id), Some(current));
        assert!(app.typing());
    });
}

/// The replies of `/mcp add` belong to the flow that asked: once another flow has started they are
/// dropped, and the wizard does not begin over it. (Until 9j they went on and replaced the newer flow.)
#[test]
fn late_mcp_replies_are_dropped_once_another_flow_started() {
    let calls = Calls::default();
    let gated = Rc::new(Gated { info: HostInfo::default(), calls: calls.clone(), waiting: RefCell::default() });
    let (mut app, _cmds) = test_app_with_commands(history());
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
    app.ui_tx = ui_tx;
    app.host = gated.clone();
    in_local(async {
        app.mcp_cmd("add");
        assert!(app.flows.mcp().is_none(), "the wizard waits for the host");
        app.start_key_flow(exa(), None, None);
        app.dialogs.shown = None;

        gated.answer(hmcp::MCP_SERVERS, ok(no_servers()));
        pump(&mut app, &mut ui_rx).await;
        assert_eq!(names(&calls), [hmcp::MCP_SERVERS], "no next question goes out");
        assert!(app.flows.key().is_some() && app.flows.mcp().is_none());

        app.mcp_cmd("add");
        gated.answer(hmcp::MCP_SERVERS, ok(no_servers()));
        pump(&mut app, &mut ui_rx).await;
        assert_eq!(names(&calls), [hmcp::MCP_SERVERS, hmcp::MCP_SERVERS, hmcp::MCP_ENV_SET]);
        app.start_key_flow(exa(), None, None);
        app.dialogs.shown = None;
        gated.answer(hmcp::MCP_ENV_SET, ok(Vec::<String>::new()));
        pump(&mut app, &mut ui_rx).await;
        assert!(app.flows.key().is_some() && app.flows.mcp().is_none(), "the newer flow stays");
        assert!(app.dialogs.shown.is_none(), "no picker opened");
    });
}

fn mcp_replies() -> Vec<(&'static str, Reply)> {
    vec![(hmcp::MCP_SERVERS, ok(no_servers())), (hmcp::MCP_ENV_SET, ok(Vec::<String>::new()))]
}

/// `/mcp add`, past the choice of source to "Custom command (stdio)".
fn wizard_at_the_command_line(app: &mut App) {
    app.mcp_cmd("add");
    assert!(matches!(app.dialogs.shown, Some(Overlay::Mcp { .. })));
    app.dialogs.shown = None;
    app.on_mcp_pick(crate::widgets::overlay::McpPick::Wizard, Some(1));
}

#[test]
fn escape_in_the_mcp_wizard_clears_the_composer_and_says_nothing_was_added() {
    let (mut app, calls, hist) = app_with(mcp_replies());
    in_local(async {
        wizard_at_the_command_line(&mut app);
        assert!(app.flows.mcp().is_some());
        type_text(&mut app, "npx -y half-typed");
        assert_eq!(app.prompt.composer.text(), "npx -y half-typed");
        esc(&mut app);
        assert!(app.flows.mcp().is_none());
        assert_eq!(app.prompt.composer.text(), "", "the half-typed line is cleared");
        assert!(transcript_text(&app).contains("cancelled; nothing was added"));
        assert!(!names(&calls).contains(&hmcp::MCP_ADD.to_string()), "nothing was written");
        assert!(!hist.exists());
    });
}

#[test]
fn an_empty_enter_in_the_mcp_wizard_takes_the_steps_default_and_the_composer_stays_private() {
    use mu_front::mcp::wizard::Step;
    let (mut app, _calls, hist) = app_with(mcp_replies());
    in_local(async {
        wizard_at_the_command_line(&mut app);
        let line = "npx -y srv --token LINE-SECRET-TOKEN";
        type_text(&mut app, line);
        enter(&mut app);
        let Step::Text { default, .. } = app.flows.mcp().unwrap().step() else { panic!("no environment step") };
        assert_eq!(default, Some(String::new()), "the environment is optional");
        assert!(app.prompt.composer.is_empty(), "the line went to the wizard");

        enter(&mut app);
        let Step::Pick { title, .. } = app.flows.mcp().unwrap().step() else { panic!("no level step") };
        assert_eq!(title, "Save to", "an empty Enter took the default and moved on");
        assert!(!hist.exists(), "answers are kept out of the history while the wizard runs");
        assert!(!transcript_text(&app).contains("LINE-SECRET-TOKEN"));
    });
}

#[test]
fn the_host_registers_a_checked_key_for_redaction_without_the_client() {
    let (app, _cmds) = test_app_with_commands(history());
    let key = format!("host-redacted-{}", uuid::Uuid::new_v4().simple());
    in_local(async {
        let probe = Probe {
            id: "modal".into(),
            base_url: "http://127.0.0.1:9".into(),
            credential: Some(KeyChoice::literal(&key)),
        };
        assert!(mu_base::secrets::redact_keys(&key).contains(&key), "not registered yet");
        let _: Fetch = crate::host::call(&*app.host, CUSTOM_FETCH, &probe).await.unwrap();
        assert!(!mu_base::secrets::redact_keys(&key).contains(&key), "the host registered it");
    });
}
