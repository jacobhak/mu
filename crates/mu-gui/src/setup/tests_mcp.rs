//! The `/mcp` panel and the custom endpoint's form over a fake host.
use super::tests::{answer, calls, driver, only_call};
use super::*;
use crate::views::setup::{Control, Panel};
use mu_front::host::mcp::{MCP_APPLY, MCP_NAMES, MCP_RECONNECT, MCP_REMOVE, MCP_SERVERS, MCP_SET_ENABLED};
use mu_front::host::mcp_login::{MCP_AFTER_LOGIN, MCP_LOGIN_CANCEL, MCP_LOGIN_PASTE, MCP_LOGIN_START};
use serde_json::json;
use std::path::Path;

fn server(name: &str, state: &str, enabled: bool, needs_login: bool) -> Value {
    json!({
        "name": name, "kind_label": "http", "target": "https://h", "level": "user", "state": state,
        "enabled": enabled, "needs_login": needs_login, "wants_oauth": false,
    })
}

fn found(tool: &str, name: &str) -> Value {
    json!({"tool": tool, "name": name, "kind": "http", "target": "https://h", "secrets": 0})
}

fn start(s: &mut Setup, servers: Vec<Value>, found: Vec<Value>) -> Vec<Act> {
    let acts = s.start(Start::Mcp, Some("laptop".into()), Path::new("/w"));
    let (tag, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_SERVERS, json!(true)), "the list asks for the found rows too");
    s.reply(tag, Ok(json!({"servers": servers, "warnings": ["a warning"], "found": found})))
}

fn rows(s: &Setup) -> Vec<(String, String)> {
    match s.panel() {
        Some(Panel::List(l)) => l.rows.iter().map(|r| (r.label.clone(), r.detail.clone())).collect(),
        other => panic!("not a list: {other:?}"),
    }
}

/// The actions of the server at row 0, after the host re-read it.
fn open_actions(s: &mut Setup, entry: Value) {
    let acts = s.choose(Some(0));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_SERVERS, json!(false)));
    answer(s, &acts, json!({"servers": [entry], "warnings": [], "found": []}));
}

fn say(acts: &[Act], text: &str) -> bool {
    acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains(text)))
}

#[test]
fn the_list_shows_each_server_with_its_kind_level_and_state_then_add_and_import() {
    let mut s = driver();
    let acts = start(
        &mut s,
        vec![server("linear", "needs login", true, true)],
        vec![found("Codex", "a"), found("Cursor", "b")],
    );
    assert!(say(&acts, "warning: a warning"));
    assert_eq!(
        rows(&s),
        [
            ("linear".to_string(), "http · user · needs login".to_string()),
            ("Add a server…".to_string(), "guided: discovered, popular or custom".to_string()),
            ("Import from other tools…".to_string(), "2 found: Codex, Cursor".to_string()),
        ]
    );
}

#[test]
fn import_is_listed_only_when_other_tools_have_servers() {
    let mut s = driver();
    start(&mut s, vec![], vec![]);
    assert_eq!(rows(&s).len(), 1, "only Add");
}

#[test]
fn the_import_row_starts_the_import_with_the_found_rows_by_index() {
    let mut s = driver();
    start(&mut s, vec![], vec![found("Codex", "api")]);
    let acts = s.choose(Some(1));
    let (tag, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_SERVERS, json!(true)));
    let acts = s.reply(tag, Ok(json!({"servers": [], "warnings": [], "found": [found("Codex", "api")]})));
    let acts = answer(&mut s, &acts, json!([]));
    assert!(acts.is_empty());
    let Some(Panel::List(l)) = s.panel() else { panic!("the import list") };
    assert_eq!(l.common.title, "Import a server");
    assert!(s.choose(Some(0)).is_empty(), "the server");
    assert!(s.choose(Some(0)).is_empty(), "its source's name");
    let acts = s.choose(None);
    assert!(calls(&acts).is_empty(), "the name's line, empty: the default {acts:?} {:?}", s.panel());
    let acts = s.choose(Some(0));
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, mu_front::host::mcp::MCP_ADD);
    assert_eq!(args[2], json!({"Found": 0}), "the row's index goes, not its entry");
}

#[test]
fn a_servers_actions_depend_on_whether_it_is_on_and_needs_a_login() {
    let mut s = driver();
    start(&mut s, vec![server("a", "off", false, false)], vec![]);
    open_actions(&mut s, server("a", "off", false, false));
    let labels: Vec<String> = rows(&s).into_iter().map(|r| r.0).collect();
    assert_eq!(labels, ["Enable", "Remove…"]);
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!(l.common.title, "a · off");

    let mut s = driver();
    start(&mut s, vec![server("a", "needs login", true, true)], vec![]);
    open_actions(&mut s, server("a", "needs login", true, true));
    let labels: Vec<String> = rows(&s).into_iter().map(|r| r.0).collect();
    assert_eq!(labels, ["Log in", "Test", "Reconnect", "Disable", "Remove…"]);
}

#[test]
fn a_server_that_is_gone_when_its_actions_open_says_so() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    let acts = s.choose(Some(0));
    let acts = answer(&mut s, &acts, json!({"servers": [], "warnings": [], "found": []}));
    assert!(acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("not configured any more"))), "{acts:?}");
}

#[test]
fn disabling_switches_the_server_then_brings_the_running_ones_in_line() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    open_actions(&mut s, server("a", "ok", true, false));
    let acts = s.choose(Some(2));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_SET_ENABLED, json!(["a", false])));
    let acts = answer(&mut s, &acts, json!(true));
    assert!(say(&acts, "Disabled MCP server a"));
    let (_, name, _) = only_call(&acts);
    assert_eq!(name, MCP_APPLY);
    let acts = answer(&mut s, &acts, json!({"lines": ["mcp:a off"], "refresh": true}));
    assert!(say(&acts, "mcp:a off") && acts.iter().any(|a| matches!(a, Act::RefreshTools)), "{acts:?}");
    assert!(!s.open());
}

#[test]
fn enabling_a_server_that_is_on_already_says_so_and_changes_nothing() {
    let mut s = driver();
    start(&mut s, vec![server("a", "off", false, false)], vec![]);
    open_actions(&mut s, server("a", "off", false, false));
    let acts = s.choose(Some(0));
    let acts = answer(&mut s, &acts, json!(false));
    assert!(say(&acts, "MCP server a is already enabled") && calls(&acts).is_empty(), "{acts:?}");
}

#[test]
fn test_reconnects_after_checking_the_server_is_loaded_and_says_how_it_went() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    open_actions(&mut s, server("a", "ok", true, false));
    let acts = s.choose(Some(0));
    let (_, name, _) = only_call(&acts);
    assert_eq!(name, MCP_NAMES);
    let acts = answer(&mut s, &acts, json!(["a"]));
    assert!(say(&acts, "Connecting MCP server a"));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_RECONNECT, json!(["a", true])), "Test lists the tools");
    let acts = answer(&mut s, &acts, json!({"tools": 3, "changed": true, "ms": 12, "listing": ""}));
    assert!(
        say(&acts, "MCP server a: connected, 3 tools (12 ms)") && acts.iter().any(|a| matches!(a, Act::RefreshTools))
    );
}

#[test]
fn a_server_that_is_not_loaded_is_not_reconnected() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    open_actions(&mut s, server("a", "ok", true, false));
    let acts = s.choose(Some(1));
    let acts = answer(&mut s, &acts, json!([]));
    assert!(acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("no enabled MCP server"))), "{acts:?}");
    assert!(calls(&acts).is_empty());
}

#[test]
fn removing_waits_for_the_alert_and_a_dismissed_alert_leaves_the_actions() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    open_actions(&mut s, server("a", "ok", true, false));
    let acts = s.choose(Some(3));
    assert!(
        matches!(acts.as_slice(), [Act::Confirm { title, ok: "Remove", .. }] if title == "Remove MCP server a?"),
        "{acts:?}"
    );
    assert!(s.panel().is_some(), "the actions stay behind the alert");
    assert!(s.confirmed(None).is_empty());
    let Some(Panel::List(l)) = s.panel() else { panic!("the actions") };
    assert_eq!(l.common.title, "a · ok");

    let acts = s.choose(Some(3));
    assert!(matches!(acts.as_slice(), [Act::Confirm { .. }]));
    let acts = s.confirmed(Some(Confirmed::yes()));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_REMOVE, json!("a")));
    let acts = answer(&mut s, &acts, json!(["/h/.mu/mcp.json"]));
    assert!(say(&acts, "Removed MCP server a from /h/.mu/mcp.json"));
    assert_eq!(only_call(&acts).1, MCP_APPLY);
    assert!(s.confirmed(Some(Confirmed::yes())).is_empty(), "an answer with no alert asked does nothing");
}

#[test]
fn esc_on_the_actions_goes_back_to_the_list() {
    let mut s = driver();
    start(&mut s, vec![server("a", "ok", true, false)], vec![]);
    open_actions(&mut s, server("a", "ok", true, false));
    let acts = s.cancel();
    assert_eq!(only_call(&acts).1, MCP_SERVERS);
}

/// The sign-in of server `a`, started from its actions, the host's id for it `flow`.
fn login(s: &mut Setup, flow: u64) {
    start(s, vec![server("a", "needs login", true, true)], vec![]);
    open_actions(s, server("a", "needs login", true, true));
    let acts = s.choose(Some(0));
    let acts = answer(s, &acts, json!(["a"]));
    let (tag, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_LOGIN_START, json!({"name": "a"})), "the host mints the id");
    let acts = s.reply(tag, Ok(json!({ "flow": flow })));
    assert!(say(&acts, "signing in to mcp:a"));
}

fn push(s: &mut Setup, name: &str, data: Value) -> Vec<Act> {
    s.pushed(Pushed { name: name.into(), data })
}

#[test]
fn an_oauth_sign_in_opens_the_link_takes_the_paste_and_loads_the_tools() {
    let mut s = driver();
    login(&mut s, 7);
    let acts = push(&mut s, "mcp_login_url", json!({"flow": 7, "url": "https://auth.example/a"}));
    assert!(acts.iter().any(|a| matches!(a, Act::Open { .. })), "{acts:?}");
    let Some(Panel::Link(l)) = s.panel() else { panic!("the sign-in's link") };
    assert_eq!((l.common.title.as_str(), l.url.as_str()), ("Log in to MCP server a", "https://auth.example/a"));
    assert_eq!(l.waiting.as_str(), "Signing in to MCP server a…");

    for c in "http://localhost/cb?code=c".chars() {
        s.type_text(Some(&c.to_string()));
    }
    let acts = s.choose(None);
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, MCP_LOGIN_PASTE);
    assert_eq!(args, json!({"flow": 7, "text": "http://localhost/cb?code=c"}));
    assert!(!format!("{acts:?}").contains("code=c"), "the redirect is not in Debug");
    let Some(Panel::Link(l)) = s.panel() else { panic!("the panel stays") };
    assert!(l.paste.is_empty(), "the field is emptied after the send");

    let acts = push(&mut s, "mcp_login_done", json!({"flow": 7, "error": null}));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_AFTER_LOGIN, json!("a")));
    let acts = answer(&mut s, &acts, json!([4, true]));
    assert!(say(&acts, "mcp:a: logged in, 4 tools") && acts.iter().any(|a| matches!(a, Act::RefreshTools)), "{acts:?}");
    assert!(!s.open());
}

#[test]
fn an_oauth_sign_in_that_fails_says_why_and_closes() {
    let mut s = driver();
    login(&mut s, 7);
    let acts = push(&mut s, "mcp_login_done", json!({"flow": 7, "error": "denied"}));
    assert!(acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("login did not finish: denied"))), "{acts:?}");
    assert!(!s.open());
}

#[test]
fn esc_cancels_an_oauth_sign_in_and_a_late_push_of_another_is_dropped() {
    let mut s = driver();
    login(&mut s, 7);
    assert!(push(&mut s, "mcp_login_url", json!({"flow": 3, "url": "https://auth.example/old"})).is_empty());
    let acts = s.cancel();
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_LOGIN_CANCEL, json!({"flow": 7})));
    assert!(!s.open());
    assert!(push(&mut s, "mcp_login_done", json!({"flow": 7, "error": "late"})).is_empty());
}

// ------------------------------------------------------------------------------------------ the custom form

fn custom_form(s: &mut Setup) {
    let facts = json!({"rows": [], "chatgpt": null, "customs": [], "error": null});
    let acts = s.start(Start::Login, Some("laptop".into()), Path::new("/w"));
    let acts = answer(s, &acts, facts);
    let acts = answer(s, &acts, json!([]));
    assert!(acts.is_empty());
    let last = match s.panel() {
        Some(Panel::List(l)) => l.rows.len() - 1,
        _ => panic!("the login list"),
    };
    let acts = s.choose(Some(last));
    let open = json!({"names": [], "keys": [], "dests": {"providers": "/p/providers.toml", "auth": "/p/auth.json"}});
    assert!(answer(s, &acts, open).is_empty());
}

#[test]
fn the_custom_endpoint_is_the_sketchs_grouped_form_with_cancel_and_save() {
    let mut s = driver();
    custom_form(&mut s);
    let Some(Panel::Form(f)) = s.panel() else { panic!("the form: {:?}", s.panel()) };
    assert_eq!(f.common.title, "Add a custom endpoint");
    let labels: Vec<&str> = f.groups[0].rows.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["Provider id", "Label", "Base URL", "Key", "Models"]);
    assert!(matches!(&f.groups[0].rows[0].control, Control::Value { chevron: true, .. }));
    assert_eq!((f.buttons.leading.clone(), f.buttons.primary), (vec!["Cancel"], Some("Save")));
    assert_eq!(f.stops(), 7, "five fields, Cancel and Save");
    assert!(f.common.host.as_deref() == Some("laptop") && f.common.notes.len() == 2);
}

#[test]
fn a_form_row_opens_its_field_and_the_cancel_stop_ends_the_panel() {
    let mut s = driver();
    custom_form(&mut s);
    assert!(s.choose(Some(0)).is_empty());
    let Some(Panel::Field(f)) = s.panel() else { panic!("the id's field") };
    assert!(f.label.contains("id") || f.label.contains("Provider"), "{}", f.label);
    s.cancel();
    assert!(matches!(s.panel(), Some(Panel::Form(_))), "Esc in a field is back to the form");
    s.step(-1);
    let Some(Panel::Form(f)) = s.panel() else { panic!() };
    assert_eq!(f.selected, 6, "up from the first row wraps to Save");
    s.step(-1);
    s.choose(None);
    assert!(!s.open(), "Cancel closes and writes nothing");
}

#[test]
fn a_settings_row_opens_its_server_rather_than_the_list() {
    let mut s = driver();
    let acts = s.start_at(Start::Mcp, Some("laptop".into()), Path::new("/w"), Some("beta".into()));
    let (tag, _, _) = only_call(&acts);
    let list = json!({"servers": [server("alpha", "ok", true, false), server("beta", "ok", true, false)],
        "warnings": [], "found": []});
    let acts = s.reply(tag, Ok(list.clone()));
    let (tag, name, args) = only_call(&acts);
    assert_eq!((name, args), (MCP_SERVERS, json!(false)), "the second row's actions are asked for, not the first's");
    s.reply(tag, Ok(json!({"servers": [server("beta", "ok", true, false)], "warnings": [], "found": []})));
    match s.panel() {
        Some(Panel::List(l)) => assert!(l.common.title.starts_with("beta"), "{}", l.common.title),
        other => panic!("not the server's actions: {other:?}"),
    }
}
