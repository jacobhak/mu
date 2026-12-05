//! `/logout` and `/theme` over a fake host.
use super::tests::{answer, calls, driver, only_call, openai};
use super::*;
use crate::views::setup::Panel;
use mu_front::host::chatgpt::CHATGPT_SIGN_OUT;
use mu_front::host::keys::{KEY_TARGET, LOGOUT_LIST, REMOVE_KEY};
use serde_json::json;
use std::path::Path;

fn say(acts: &[Act], text: &str) -> bool {
    acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains(text)))
}

fn logout(s: &mut Setup, rows: Value) -> Vec<Act> {
    let acts = s.start(Start::Logout, Some("laptop".into()), Path::new("/w"));
    assert_eq!(only_call(&acts).1, LOGOUT_LIST);
    answer(s, &acts, json!({"rows": rows, "error": null}))
}

fn labels(s: &Setup) -> Vec<(String, String)> {
    match s.panel() {
        Some(Panel::List(l)) => l.rows.iter().map(|r| (r.label.clone(), r.detail.clone())).collect(),
        other => panic!("not a list: {other:?}"),
    }
}

#[test]
fn logout_lists_the_stored_keys_and_the_sign_in() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai-chatgpt", "label": "ChatGPT"}, {"id": "openai", "label": "OpenAI"}]));
    assert_eq!(
        labels(&s),
        [
            ("ChatGPT sign-in".to_string(), "sign out and revoke".to_string()),
            ("OpenAI".to_string(), "remove this key".to_string())
        ]
    );
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!((l.common.title.as_str(), l.common.host.as_deref()), ("Remove a key or sign out", Some("laptop")));
}

#[test]
fn logout_with_nothing_stored_says_so_and_closes() {
    let mut s = driver();
    let acts = logout(&mut s, json!([]));
    assert!(say(&acts, "no API keys are stored; /login adds one"), "{acts:?}");
    assert!(!s.open());
}

/// The alert `acts` asks, answered yes: what it was confirmed to do.
fn yes(s: &mut Setup, acts: &[Act], ok: &str) -> Vec<Act> {
    assert!(matches!(acts, [Act::Confirm { ok: o, .. }] if *o == ok), "{acts:?}");
    s.confirmed(Some(Confirmed::yes()))
}

#[test]
fn the_sign_in_row_signs_out_once_the_alert_says_so() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai-chatgpt", "label": "ChatGPT"}]));
    let acts = s.choose(Some(0));
    let [Act::Confirm { title, .. }] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(title, "Sign out of ChatGPT?");
    assert!(s.confirmed(None).is_empty());

    let mut s = driver();
    logout(&mut s, json!([{"id": "openai-chatgpt", "label": "ChatGPT"}]));
    let acts = s.choose(Some(0));
    let acts = yes(&mut s, &acts, "Sign Out");
    assert_eq!(only_call(&acts).1, CHATGPT_SIGN_OUT);
}

#[test]
fn a_declined_key_removal_calls_nothing() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai", "label": "OpenAI"}]));
    let acts = s.choose(Some(0));
    let acts = answer(&mut s, &acts, openai());
    let [Act::Confirm { title, .. }] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(title, "Remove the OpenAI key?");
    assert!(s.confirmed(None).is_empty());
}

#[test]
fn a_key_row_looks_the_key_up_and_removes_it_then_says_what_it_was() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai", "label": "OpenAI"}]));
    let acts = s.choose(Some(0));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (KEY_TARGET, json!("openai")));
    let acts = answer(&mut s, &acts, openai());
    let acts = yes(&mut s, &acts, "Remove Key");
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (REMOVE_KEY, json!("openai")));
    let acts = answer(&mut s, &acts, json!(true));
    assert!(say(&acts, "Removed the OpenAI key"), "{acts:?}");
    assert!(!s.open());
}

#[test]
fn a_key_that_routed_chat_sends_the_models_back_to_the_gateway() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai", "label": "OpenAI"}]));
    let acts = s.choose(Some(0));
    let mut target = openai();
    target["stored_chat"] = json!(true);
    let acts = answer(&mut s, &acts, target);
    let acts = yes(&mut s, &acts, "Remove Key");
    let acts = answer(&mut s, &acts, json!(true));
    assert!(
        say(&acts, "go through the gateway again") && acts.iter().any(|a| matches!(a, Act::RefreshModel)),
        "{acts:?}"
    );
}

#[test]
fn a_key_that_is_gone_or_a_keyless_endpoint_changes_nothing() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "openai", "label": "OpenAI"}]));
    let acts = s.choose(Some(0));
    let acts = answer(&mut s, &acts, openai());
    let acts = yes(&mut s, &acts, "Remove Key");
    let acts = answer(&mut s, &acts, json!(false));
    assert!(say(&acts, "No OpenAI key is stored"));

    logout(&mut s, json!([{"id": "openai", "label": "OpenAI"}]));
    let acts = s.choose(Some(0));
    let mut target = openai();
    target["keyless"] = json!(true);
    let acts = answer(&mut s, &acts, target);
    assert!(
        acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("takes no key"))) && calls(&acts).is_empty(),
        "{acts:?}"
    );
}

#[test]
fn a_key_the_host_does_not_know_is_refused() {
    let mut s = driver();
    logout(&mut s, json!([{"id": "nope", "label": "Nope"}]));
    let acts = s.choose(Some(0));
    let acts = answer(&mut s, &acts, Value::Null);
    assert!(acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("No API key support for `nope`"))), "{acts:?}");
}

#[test]
fn a_late_logout_list_is_dropped_once_the_panel_is_cancelled() {
    let mut s = driver();
    let acts = s.start(Start::Logout, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    s.cancel();
    assert!(s.reply(tag, Ok(json!({"rows": [{"id": "openai", "label": "OpenAI"}], "error": null}))).is_empty());
    assert!(!s.open());
}

// ------------------------------------------------------------------------------------------------ the theme

fn theme(s: &mut Setup, now: &'static str) {
    s.theme_is(now);
    assert!(s.start(Start::Theme, Some("laptop".into()), Path::new("/w")).is_empty(), "no host call: client only");
}

fn themes(acts: &[Act]) -> Vec<&'static str> {
    acts.iter()
        .filter_map(|a| match a {
            Act::Theme(n) => Some(*n),
            _ => None,
        })
        .collect()
}

#[test]
fn the_theme_picker_lists_the_bundled_themes_marks_the_current_one_and_names_no_host() {
    let mut s = driver();
    theme(&mut s, "tokyo-night");
    let rows = labels(&s);
    assert_eq!(rows[0], ("noir".to_string(), "dark · bundled".to_string()));
    assert_eq!(rows[1], ("catppuccin".to_string(), "dark · bundled".to_string()));
    assert_eq!(rows[2], ("tokyo-night".to_string(), "dark · bundled · current".to_string()));
    assert_eq!(rows[3].1, "light · bundled");
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!((l.selected, l.common.host.clone(), l.rows[2].check), (2, None, true), "it opens on the current one");
    assert!(!s.scrim(), "the preview behind it must be true");
}

#[test]
fn moving_the_highlight_previews_the_theme_under_it() {
    let mut s = driver();
    theme(&mut s, "noir");
    assert_eq!(themes(&s.step(1)), ["catppuccin"]);
    assert_eq!(themes(&s.step(-1)), ["noir"]);
    assert_eq!(themes(&s.step(-1)), ["flexoki-light"], "up from the first wraps");
}

#[test]
fn enter_keeps_the_highlighted_theme_and_saves_it() {
    let mut s = driver();
    theme(&mut s, "noir");
    s.step(1);
    let acts = s.choose(None);
    assert!(matches!(acts.as_slice(), [Act::Theme("catppuccin"), Act::SaveTheme("catppuccin")]), "{acts:?}");
    assert!(!s.open() && s.scrim());
}

#[test]
fn esc_puts_the_theme_the_window_had_back_and_saves_nothing() {
    let mut s = driver();
    theme(&mut s, "noir");
    s.step(2);
    let acts = s.cancel();
    assert!(matches!(acts.as_slice(), [Act::Theme("noir")]), "{acts:?}");
    assert!(!s.open());
    assert!(s.cancel().is_empty(), "a second Esc has nothing to restore");
}
