//! Web search setup (gui-wireframes 7c, "Web search setup"): the seven backends in fixed order, the approval of a
//! keyless one, and the done state. Opened by `/web`, or as the agent's request, in the same panel.
use super::{body, buttons, choice, hints, list, note, panel, status};
use crate::theme::Theme;
use crate::views::{Icon, ViewCtx};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

const BACKENDS: [(&str, &str); 7] = [
    ("Parallel (no key)", "approve next"),
    ("Parallel (API key)", "add a key next"),
    ("Exa (no key)", "approve next"),
    ("Exa (API key)", "key saved"),
    ("Anthropic web search (API key)", "add a key next"),
    ("OpenAI web search (API key)", "add a key next"),
    ("Off", "nothing is contacted"),
];

const CONTEXT: &str = "mu sends the query the model writes, never your files or conversation, to the backend you choose. Nothing is contacted until you choose. Change this any time with /web.";

fn backend_rows(t: &Theme) -> Div {
    list(BACKENDS.iter().enumerate().map(|(i, &(label, detail))| choice(t, i == 0, false, label, detail)).collect())
}

/// The backend picker: the first row highlighted, its note under the list.
fn backends(c: &ViewCtx, lead: Option<&'static str>) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Web search: choose where searches go",
        body()
            .children(lead.map(|l| status(t, Icon::Globe, t.accent, l)))
            .child(note(t, CONTEXT))
            .child(backend_rows(t))
            .child(note(t, "Parallel's free endpoint: queries go to it without a key, after you approve it."))
            // Esc answers the agent's request (Cancel) or only leaves the list (Close).
            .child(hints(t, &[("↩", "Choose"), ("Esc", if lead.is_some() { "Cancel" } else { "Close" })])),
    )
}

/// `/web`: the backend picker.
pub fn picker(c: &ViewCtx) -> AnyElement {
    backends(c, None)
}

/// The agent asked to search with no backend set up: the same picker, led by the agent's request.
pub fn agent_request(c: &ViewCtx) -> AnyElement {
    backends(c, Some("The agent asked to search the web, and no backend is set up."))
}

/// Parallel's keyless endpoint, approved before it is used.
pub fn approve(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Approve Parallel's free endpoint?",
        body()
            .child(note(
                t,
                "Queries go to Parallel's free endpoint, which needs no key. The approval is saved on this host.",
            ))
            .child(list(vec![
                choice(t, true, false, "Approve", ""),
                choice(t, false, false, "Back", ""),
                choice(t, false, false, "Cancel", ""),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// Done: the backend is written on the host.
pub fn done(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Web search",
        body()
            .child(status(t, Icon::CircleCheck, t.ok, "Web search uses Parallel (no key), approved 2026-11-28."))
            .child(buttons(t, &[], Some("Done"))),
    )
}
