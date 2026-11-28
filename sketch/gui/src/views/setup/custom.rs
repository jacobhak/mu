//! The custom endpoint panel (gui-wireframes 7c, "Custom endpoint panel"): the form, the auth choice, the models
//! (the listing or a typed id), limits and reasoning, costs, and a field's text. Forms are grouped forms (owner).
use super::{body, buttons, choice, field, group, hints, list, note, panel, section, status, value};
use crate::theme::Theme;
use crate::views::{Icon, ViewCtx, form_row, popup_button, switch};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

/// A grouped form's row: the label leading, its value trailing with a chevron.
fn kv(t: &Theme, label: &'static str, v: &str) -> Div {
    form_row(t, label, value(t, v, true))
}

/// The endpoint's form: id, label, base URL, how the key is taken, and the models.
pub fn form(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add a custom endpoint",
        body()
            .child(note(t, "Chat Completions, at <base URL>/chat/completions; never through omp."))
            .child(note(t, "Writes ~/.mu/providers.toml, and ~/.mu/auth.json for a key chosen here."))
            .child(group(
                t,
                vec![
                    kv(t, "Provider id", "lab"),
                    kv(t, "Label", "Lab"),
                    kv(t, "Base URL", "https://lab.example.com/v1"),
                    kv(t, "Key", "Paste a key"),
                    kv(t, "Models", "2 models"),
                ],
            ))
            .child(buttons(t, &["Cancel"], Some("Save"))),
    )
}

/// How the endpoint takes its key: the ways, with a note on where the key is stored.
pub fn auth(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "How does the endpoint take its key?",
        body()
            .child(note(t, "Stored in ~/.mu/auth.json under this id, never in ~/.mu/providers.toml."))
            .child(list(vec![
                choice(t, true, false, "Paste a key (current)", "typed now, shown as bullets; the composer takes it"),
                choice(t, false, false, "Use an environment variable", "$LAB_API_KEY is not set"),
                choice(t, false, false, "Use a command", "a command that prints the key, run through sh"),
                choice(t, false, false, "No authentication", "requests carry no key, and nothing is stored"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Back")])),
    )
}

/// The models: the endpoint's listing, ticked when added, then a typed id and a fresh read.
pub fn models(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Choose a model for Lab",
        body()
            .child(note(t, "Listed by https://lab.example.com/v1/models: 3 models."))
            .child(list(vec![
                choice(t, true, true, "llama-4-70b", "128k context"),
                choice(t, false, true, "qwen-3-32b", "32k context"),
                choice(t, false, false, "mistral-large", "128k context"),
                choice(t, false, false, "Type a model id…", "one the listing does not show"),
                choice(t, false, false, "Ask the endpoint again", "read https://lab.example.com/v1/models now"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Back")])),
    )
}

/// The limits and the reasoning levels of one model.
pub fn limits(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Limits and reasoning",
        body()
            .child(group(t, vec![kv(t, "Context window", "128,000 tokens"), kv(t, "Output limit", "8,192 tokens")]))
            .child(section(t, "Reasoning", group(t, vec![popup_row(t, "Mode", "Effort levels")])))
            .child(section(
                t,
                "Effort levels",
                group(
                    t,
                    vec![
                        form_row(t, "low", switch(t, false)),
                        form_row(t, "medium", switch(t, true)),
                        form_row(t, "high", switch(t, true)),
                    ],
                ),
            ))
            .child(buttons(t, &["Cancel"], Some("Save"))),
    )
}

fn popup_row(t: &Theme, label: &'static str, v: &str) -> Div {
    form_row(t, label, popup_button(t, v))
}

/// The four rates of the model, in dollars per million tokens.
pub fn costs(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Costs",
        body()
            .child(note(t, "Dollars per million tokens. Empty leaves the model unpriced."))
            .child(group(
                t,
                vec![
                    kv(t, "Input", "1.10"),
                    kv(t, "Output", "4.40"),
                    kv(t, "Cache read", "0.11"),
                    kv(t, "Cache write", "1.38"),
                ],
            ))
            .child(buttons(t, &["Cancel"], Some("Save"))),
    )
}

/// One field's text, edited on its own screen. Esc goes back and writes nothing.
pub fn field_text(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Edit custom endpoint: Lab",
        body()
            .child(field(t, "Base URL", "https://lab.example.com/v1", "https://host/v1", true, false))
            .child(note(t, "Nothing is written until Save."))
            .child(buttons(t, &["Cancel"], Some("Done"))),
    )
}

/// A status line for a listing that failed, above the form's rows: the form stays as it was.
pub fn listing_failed(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Choose a model for Lab",
        body()
            .child(status(t, Icon::TriangleAlert, t.warn, "No answer from https://lab.example.com/v1/models."))
            .child(list(vec![
                choice(t, true, false, "Type a model id…", "one the listing does not show"),
                choice(t, false, false, "Ask the endpoint again", "read https://lab.example.com/v1/models now"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Back")])),
    )
}
