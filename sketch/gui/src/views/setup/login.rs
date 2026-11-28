//! Log in and log out (gui-wireframes 7c): the login picker, a stored key's menu, the key flow's steps (where to get a
//! key, paste masked, `$VAR` or a command, checking, no answer, chat use) and the removal picker.
use super::{body, buttons, choice, field, hints, link, list, note, panel, status};
use crate::theme::Theme;
use crate::views::{Icon, ViewCtx};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

const KEY_URL: &str = "https://console.anthropic.com/settings/keys";

/// The login picker's rows; `selected` is the highlighted one.
fn login_rows(t: &Theme, selected: usize) -> Div {
    list(vec![
        choice(t, selected == 0, false, "Continue with ChatGPT", "not signed in"),
        choice(t, selected == 1, false, "Anthropic (omp)", "sign in with the gateway"),
        choice(t, selected == 2, false, "Another provider (omp)", "the gateway's other providers"),
        choice(t, selected == 3, false, "API key: Anthropic", "key saved · chat"),
        choice(t, selected == 4, false, "API key: OpenAI", "$OPENAI_API_KEY is set"),
        choice(t, selected == 5, false, "API key: Exa (web search)", "not set"),
        choice(t, selected == 6, false, "Edit custom endpoint: Lab", "address, key, models, reasoning"),
        choice(t, selected == 7, false, "+ Add a custom endpoint…", "guided: address, key, models"),
    ])
}

/// `/login`: the rows of every key, ChatGPT first.
pub fn picker(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(c, "Log in", body().child(login_rows(t, 0)).child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])))
}

/// The same picker after a key was rejected: nothing saved, the error says so above the rows.
pub fn rejected(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Log in",
        body()
            .child(status(t, Icon::CircleX, t.err, "401 Unauthorized. Nothing was saved. Try another key."))
            .child(login_rows(t, 3))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// A stored key for anthropic or openai: whether chat uses it, replace it, or cancel.
pub fn menu(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic API key",
        body()
            .child(list(vec![
                choice(t, true, true, "Yes: anthropic/* chat models use this key", "current"),
                choice(
                    t,
                    false,
                    false,
                    "No: web search and other chosen uses only",
                    "anthropic/* chat keeps going through the gateway",
                ),
                choice(t, false, false, "Replace the key", "paste, use a variable or a command"),
                choice(t, false, false, "Cancel", "nothing changes"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// Where to get a key, then the ways to give one.
pub fn choose(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic API key",
        body()
            .child(note(t, "Anthropic API keys: create one at"))
            .child(link(t, KEY_URL))
            .child(list(vec![
                choice(t, true, false, "Paste a key", "shown as bullets"),
                choice(t, false, false, "Use $ANTHROPIC_API_KEY", "already set"),
                choice(t, false, false, "Use a command", "a command that prints the key"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// A pasted key: masked, the field takes the keys.
pub fn paste(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic API key",
        body()
            .child(note(t, "paste the Anthropic key and press Enter (Esc cancels)"))
            .child(field(t, "Key", "sk-ant-api03-k7Qp2x", "sk-ant-…", true, true))
            .child(buttons(t, &["Cancel"], Some("Continue"))),
    )
}

/// A command that prints the key: typed as shown, not masked, kept out of history.
pub fn command(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic API key",
        body()
            .child(note(t, "type the command that prints the key and press Enter (Esc cancels)"))
            .child(field(t, "Command", "op read op://Private/Anthropic/key", "a command", true, false))
            .child(buttons(t, &["Cancel"], Some("Continue"))),
    )
}

/// The key is being checked with the provider; nothing is saved yet.
pub fn checking(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic API key",
        body().child(status(t, Icon::Loader, t.accent, "checking the key with Anthropic…")).child(buttons(
            t,
            &["Cancel"],
            None,
        )),
    )
}

/// The provider did not answer: the key is not confirmed, and the user decides.
pub fn no_answer(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Anthropic did not answer",
        body()
            .child(status(t, Icon::TriangleAlert, t.warn, "no answer from Anthropic; the key is not confirmed"))
            .child(list(vec![
                choice(t, true, false, "Save anyway", "use the key without checking it"),
                choice(t, false, false, "Cancel", "nothing is saved"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// A key that works, for a provider where chat may or may not use it.
pub fn chat_use(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Use this Anthropic key for chat models?",
        body()
            .child(list(vec![
                choice(
                    t,
                    true,
                    false,
                    "Yes: anthropic/* chat models use this key",
                    "billed per token instead of your gateway login",
                ),
                choice(
                    t,
                    false,
                    false,
                    "No: web search and other chosen uses only",
                    "anthropic/* chat keeps going through the gateway",
                ),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// `/logout`: the stored keys and the ChatGPT sign-in. A picked row is removed at once.
pub fn logout(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Remove a key or sign out",
        body()
            .child(list(vec![
                choice(t, true, false, "ChatGPT sign-in", "sign out and revoke"),
                choice(t, false, false, "Anthropic", "remove this key"),
                choice(t, false, false, "Exa (web search)", "remove this key"),
            ]))
            .child(hints(t, &[("↩", "Remove"), ("Esc", "Cancel")])),
    )
}
