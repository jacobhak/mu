//! MCP servers (gui-wireframes 7c, "MCP servers"): the server list and a server's actions (the removal is confirmed in
//! the platform's alert), the add wizard's steps (a picker, a line of text, the summary before the confirmation) and
//! import, and the OAuth sign-in's link. Env, header and token answers are shown as typed; the summary masks the
//! literal values.
use super::{Buttons, Common, Facts, Field, Link, List, Panel, Row};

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
        common: Common { title: format!("Log in to mcp:{name}"), host, status: None, notes: Vec::new() },
        url: url.into(),
        waiting: format!("signing in to mcp:{name}…"),
        paste: paste.into(),
    })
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
/// placeholder. Env, header and token lines are shown as typed (gui-wireframes 7b).
pub fn text(title: &str, prompt: &str, typed: &str, default: &str, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        label: prompt.into(),
        value: typed.into(),
        placeholder: default.into(),
        masked: false,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Next") },
    })
}

/// The summary before the confirmation: the literal env values are masked as `•••` by the caller.
pub fn summary(rows: Vec<(&'static str, String)>, host: Option<String>) -> Panel {
    Panel::Facts(Facts {
        common: Common { title: "Add this server?".into(), host, status: None, notes: Vec::new() },
        blocks: Vec::new(),
        rows,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Add and Connect") },
    })
}
