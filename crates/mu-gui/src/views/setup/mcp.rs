//! MCP servers: the server list and a server's actions (the removal is confirmed in
//! the platform's alert), the add wizard's steps (a picker, a line of text, the summary before the confirmation) and
//! import, and the OAuth sign-in's link. Env, header and token answers are drawn as bullets; the summary masks the
//! literal values.
#[cfg(feature = "shots")]
use super::Facts;
use super::{Buttons, Common, Field, Link, List, Panel, Row};
use crate::ux::copy::mcp_server;
use crate::ux::secret::Entry;

/// The configured servers (kind, level and state beside each), then the add and import rows.
pub fn servers(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "MCP servers".into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Close")],
    })
}

/// One server's actions; its title carries its state.
pub fn actions(title: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// An OAuth sign-in waiting for the browser: the link, and the paste field as the fallback.
pub fn login(name: &str, url: &str, paste: &str, host: Option<String>) -> Panel {
    Panel::Link(Link {
        common: Common { title: login_title(name), host, status: None, notes: Vec::new() },
        url: url.into(),
        waiting: format!("Signing in to {}…", mcp_server(name)).into(),
        paste: paste.into(),
        ..Link::default()
    })
}

/// An OAuth sign-in's title.
pub fn login_title(name: &str) -> String {
    format!("Log in to {}", mcp_server(name))
}

/// A wizard picker: the source, a preset, a server to import, or "Save to".
pub fn pick(title: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// A wizard's line of text: its prompt is the field's label, and an empty answer takes `default`, shown as the
/// placeholder. Env, header and token lines (a hidden `typed`) are drawn as bullets.
pub fn text(title: &str, prompt: &str, typed: &Entry, default: &str, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        label: prompt.into(),
        value: typed.clone(),
        placeholder: default.into(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Next"), ..Buttons::default() },
    })
}

/// The summary before the confirmation: the literal env values are masked as `•••` by the caller.
#[cfg(feature = "shots")]
pub fn summary(rows: Vec<(&'static str, String)>, host: Option<String>) -> Panel {
    Panel::Facts(Facts {
        common: Common { title: "Add this server?".into(), host, status: None, notes: Vec::new() },
        blocks: Vec::new(),
        rows,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Add and Connect"), ..Buttons::default() },
    })
}
