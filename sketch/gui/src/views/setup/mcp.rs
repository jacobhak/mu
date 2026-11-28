//! MCP servers (gui-wireframes 7c, "MCP servers"): the server list, a server's actions (the removal is confirmed in
//! the platform's alert, which `C-x m` shows over the panel), the add wizard's steps (source, a preset's parameter,
//! environment, save-to, name, summary), and import. Env, header and token answers are shown as typed, the summary
//! masks the literal values.
use super::{body, buttons, choice, field, group, hints, list, note, panel, value};
use crate::theme::Theme;
use crate::views::{ViewCtx, form_row};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

/// The servers with their kind, level and state, then the add and import rows.
pub fn list_servers(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "MCP servers",
        body()
            .child(list(vec![
                choice(t, true, false, "github", "command · user · connected"),
                choice(t, false, false, "filesystem", "command · project · off"),
                choice(t, false, false, "linear", "http · user · needs login"),
                choice(t, false, false, "Add a server…", "guided: discovered, popular or custom"),
                choice(t, false, false, "Import from other tools…", "2 found: Claude Code, Cursor"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// A server's actions. Remove is the highlighted row; `C-x m` shows the removal alert over the panel.
pub fn actions(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "mcp:github · connected",
        body()
            .child(list(vec![
                choice(t, false, false, "Test", "reconnect and list its tools"),
                choice(t, false, false, "Reconnect", "restart the server and refresh its tools"),
                choice(t, false, false, "Disable", "turn it off; keeps the config"),
                choice(t, true, false, "Remove…", "delete it from the config"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("C-x m", "Show the removal prompt"), ("Esc", "Cancel")])),
    )
}

/// The wizard's first step: where the server comes from.
pub fn source(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(list(vec![
                choice(t, true, false, "Discovered on this machine (2)", "Claude Code, Cursor"),
                choice(t, false, false, "Popular servers", "filesystem, github, fetch"),
                choice(t, false, false, "Custom command", "a command line and its environment"),
                choice(t, false, false, "Custom URL", "a url and its headers"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// The popular servers, each with what it reaches.
pub fn presets(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Popular servers",
        body()
            .child(list(vec![
                choice(t, true, false, "filesystem", "files in a directory you choose"),
                choice(t, false, false, "github", "issues, pull requests, repositories"),
                choice(t, false, false, "fetch", "pages from the web"),
                choice(t, false, false, "postgres", "read-only queries"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// A custom command server: its command line, then the environment.
pub fn command_line(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(field(
                t,
                "Command line",
                "npx -y @modelcontextprotocol/server-filesystem .",
                "npx -y …",
                true,
                false,
            ))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// A custom URL server: its address.
pub fn url(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(field(t, "Server url", "https://mcp.linear.app/mcp", "https://example.com/mcp", true, false))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// A URL server's headers, as quoted words; a `${VAR}` reference stays as written.
pub fn headers(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(field(
                t,
                "Headers as quoted words (optional)",
                "\"Authorization: Bearer ${LINEAR_TOKEN}\"",
                "\"Name: value\"",
                true,
                false,
            ))
            .child(note(t, "A secret value is written to the file as typed."))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// A preset's parameter: the directory the filesystem server may read.
pub fn parameter(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Popular servers: filesystem",
        body()
            .child(field(t, "Directory the server can read", "~/code/private", "a directory", true, false))
            .child(note(t, "Empty takes the default: the working directory."))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// The environment line: `K=V` pairs, `${VAR}` references kept as written.
pub fn environment(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(field(
                t,
                "Environment as K=V K2=V2 (optional; ${VAR} references work)",
                "GITHUB_TOKEN=ghp_9xQ4Lr ${GITHUB_HOST}",
                "K=V",
                true,
                false,
            ))
            .child(note(t, "A secret value is written to the file as typed."))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// Where the server is saved: the user's file or the project's.
pub fn save_to(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Save to",
        body()
            .child(list(vec![
                choice(t, true, false, "User", "all your projects"),
                choice(t, false, false, "Project", "this directory only (.omp/mcp.json)"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Cancel")])),
    )
}

/// The server's name, with the default from the preset.
pub fn name(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add an MCP server",
        body()
            .child(field(t, "Server name (letters, digits, _ and -)", "github", "github", true, false))
            .child(buttons(t, &["Cancel"], Some("Next"))),
    )
}

/// The summary before the confirmation: literal env values are masked, references are shown.
pub fn summary(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Add this server?",
        body()
            .child(group(
                t,
                vec![
                    row_value(t, "Name", "github", false),
                    row_value(t, "Command", "npx -y @modelcontextprotocol/server-github", false),
                    row_value(t, "Environment", "GITHUB_TOKEN=•••", false),
                    row_value(t, "Save to", "User (all your projects)", false),
                ],
            ))
            .child(buttons(t, &["Cancel"], Some("Add and Connect"))),
    )
}

/// Import: the servers other tools have, each with its file.
pub fn import(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Import a server",
        body()
            .child(list(vec![
                choice(t, true, false, "github", "Claude Code · user"),
                choice(t, false, false, "filesystem", "Cursor · project"),
                choice(t, false, false, "postgres", "VS Code · user"),
            ]))
            .child(hints(t, &[("↩", "Import"), ("Esc", "Cancel")])),
    )
}

fn row_value(t: &Theme, label: &'static str, v: &str, chevron: bool) -> Div {
    form_row(t, label, value(t, v, chevron))
}
