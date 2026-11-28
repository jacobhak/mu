//! The sign-in screen shared by ChatGPT, MCP OAuth and gateway sign-in (gui-wireframes 7c, decisions "Setup and
//! settings"): the link and its instructions, waiting, the paste fallback, the risk warning, done, nothing stored,
//! the error; the ChatGPT account menu and the gateway's "Another provider" picker.
use super::{body, buttons, choice, field, hints, link, list, note, panel, status};
use crate::views::{Icon, ViewCtx};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

const LINK: &str = "https://auth.openai.com/oauth/authorize?client_id=app_mu&state=7Hc2";
const MCP_LINK: &str = "https://mcp.linear.app/authorize?client_id=mu&state=4Kp9";

/// The link, opened in the browser, with the paste field as the fallback while the sign-in waits.
pub fn link_step(c: &ViewCtx) -> AnyElement {
    link_panel(c, "Sign in with ChatGPT", "signing in with ChatGPT…", LINK)
}

/// MCP OAuth's sign-in: the same screen, for the server the flow is for.
pub fn mcp_link(c: &ViewCtx) -> AnyElement {
    link_panel(c, "Log in to mcp:linear", "waiting for the browser to finish signing in…", MCP_LINK)
}

fn link_panel(c: &ViewCtx, title: &'static str, waiting: &'static str, url: &'static str) -> AnyElement {
    let t = c.t;
    panel(
        c,
        title,
        body()
            .child(note(t, "A browser should open to sign in. If it does not, open this link:"))
            .child(link(t, url))
            .child(status(t, Icon::Loader, t.accent, waiting))
            .child(note(
                t,
                "If the browser can't reach this machine, paste the final redirect URL here and press Enter (Esc cancels).",
            ))
            .child(field(t, "Redirect URL", "", "Paste the redirect URL", true, false))
            .child(buttons(t, &["Cancel"], Some("Continue"))),
    )
}

/// A sign-in that is not one mu supports directly: the provider's own prompt, typed as `yes`.
pub fn risk(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Sign in with Anthropic (omp)",
        body()
            .child(status(t, Icon::TriangleAlert, t.warn, "This sign-in is not one mu supports directly."))
            .child(note(t, "Continuing runs the provider's own sign-in on this host, with its access."))
            .child(field(t, "Type \"yes\" to accept the risk and continue", "yes", "yes", true, false))
            .child(buttons(t, &["Cancel"], Some("Continue"))),
    )
}

/// Signed in: the account, and where usage is managed.
pub fn done(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Sign in with ChatGPT",
        body()
            .child(status(t, Icon::CircleCheck, t.ok, "signed in as me@example.com"))
            .child(note(t, "ChatGPT models now run on your ChatGPT plan. Manage usage in your ChatGPT settings."))
            .child(buttons(t, &[], Some("Done"))),
    )
}

/// The gateway's program ended without storing anything.
pub fn nothing_stored(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Sign in with Anthropic (omp)",
        body()
            .child(status(t, Icon::TriangleAlert, t.warn, "No credentials were stored for Anthropic."))
            .child(note(t, "Nothing was saved on this host."))
            .child(buttons(t, &[], Some("Done"))),
    )
}

/// The sign-in failed; the flow can start again.
pub fn error(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Sign in with ChatGPT",
        body().child(status(t, Icon::CircleX, t.err, "Login failed: the redirect URL has no code")).child(buttons(
            t,
            &["Cancel"],
            Some("Try Again"),
        )),
    )
}

/// A saved ChatGPT account: sign in again, sign out, or use another account.
pub fn account(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "ChatGPT sign-in",
        body()
            .child(note(t, "Signed in as me@example.com"))
            .child(list(vec![
                choice(t, true, false, "Sign in again", "reauthorize this mu's registration"),
                choice(t, false, false, "Sign out", "drop the tokens and revoke them"),
                choice(t, false, false, "Use a different ChatGPT account", "forget this registration, then sign in"),
                choice(t, false, false, "Cancel", "nothing changes"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// "Another provider": the gateway's providers, as a native picker of them.
pub fn another_provider(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let rows: Div = list(vec![
        choice(t, true, false, "Anthropic", ""),
        choice(t, false, false, "GitHub Copilot", ""),
        choice(t, false, false, "Google Gemini CLI", ""),
    ]);
    panel(
        c,
        "Another provider",
        body()
            .child(note(t, "Choose a provider. Its sign-in opens next, as for ChatGPT."))
            .child(rows)
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}
