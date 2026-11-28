//! The state key (gui-wireframes 7c, "State key: unlock and setup"): the passphrase panel shown at attach, before the
//! UI (the app asks in its own panel), and the set-up offer for an agent with no state key yet. The passphrase is
//! not echoed, and no masked field is drawn: only a pasted key is masked (7b).
use super::{body, buttons, code, field, note, panel, status};
use crate::theme::Theme;
use crate::views::{Icon, ViewCtx};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

/// The first try: the prompt, an empty field with its caret, and the two ways out.
pub fn passphrase(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "The agent's state is locked",
        body().child(note(t, "passphrase for ~/.ssh/id_ed25519:")).child(passphrase_field(t, true)).child(buttons(
            t,
            &["Leave Locked"],
            Some("Unlock"),
        )),
    )
}

/// A wrong passphrase: the tries left (three in all, as the TUI takes them).
pub fn retry(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "The agent's state is locked",
        body()
            .child(status(t, Icon::TriangleAlert, t.warn, "wrong passphrase · 2 tries left"))
            .child(note(t, "passphrase for ~/.ssh/id_ed25519:"))
            .child(passphrase_field(t, true))
            .child(buttons(t, &["Leave Locked"], Some("Unlock"))),
    )
}

/// The host refused further passphrases after too many wrong keys.
pub fn refused(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "The agent's state is locked",
        body()
            .child(status(t, Icon::CircleX, t.err, "The host refused: too many wrong keys. Wait a minute."))
            .child(note(t, "passphrase for ~/.ssh/id_ed25519:"))
            .child(passphrase_field(t, false))
            .child(buttons(t, &["Leave Locked"], Some("Unlock"))),
    )
}

/// An agent with no state key: its public key, and whether to encrypt its credentials to it.
pub fn offer(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "The agent has no state key yet",
        body()
            .child(note(t, "The agent's credentials are not encrypted. Its public key:"))
            .child(code(t, &["ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIK3vQ8wZ mu@laptop"]))
            .child(note(t, "Encrypt the agent's credentials so only that key unlocks them?"))
            .child(buttons(t, &["Leave Unencrypted"], Some("Encrypt"))),
    )
}

/// A passphrase field with no echo: the caret alone, while it takes the keys.
fn passphrase_field(t: &Theme, focused: bool) -> Div {
    field(t, "Passphrase", "", "", focused, false)
}
