//! Startup offers (gui-wireframes 7c, "Startup offers"): importing omp's or pi's setup, and trusting a project's MCP
//! servers. Each shows once per app start, per host that reports it.
use super::{body, choice, code, hints, list, note, panel};
use crate::views::ViewCtx;
use gpui::AnyElement;
use gpui::prelude::*;

/// The import offer: what each tool has, the choice, and "Not now", which asks again at the next start.
pub fn import(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Import setup from omp or pi?",
        body()
            .child(note(t, "mu now keeps model roles in ~/.mu/models.toml."))
            .child(code(t, &["Found in omp:", "  @default = opus-5 · high", "  @task = sonnet-5 · medium"]))
            .child(code(t, &["Found in pi:", "  @default = opus-5"]))
            .child(list(vec![
                choice(t, true, false, "Import from omp", "copy it into models.toml"),
                choice(t, false, false, "Import from pi", "copy what is listed above"),
                choice(t, false, false, "Not now", "ask again next start; /modelset import copies it later"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Not now")])),
    )
}

/// The trust offer: the project's file and its servers as written. "Not now" leaves them off.
pub fn trust(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Trust this project's MCP servers?",
        body()
            .child(code(t, &[".omp/mcp.json", "  filesystem: npx -y @modelcontextprotocol/server-filesystem ."]))
            .child(list(vec![
                choice(t, true, false, "Trust", "start them; asked again if the file's servers change"),
                choice(t, false, false, "Not now", "they stay off; /mcp trust starts them later"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Not now")])),
    )
}
