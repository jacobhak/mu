//! MCP servers (gui-wireframes 7c, "MCP servers"): the add wizard's steps (a picker, a line of text, the summary before
//! the confirmation) and import. The server list, a server's actions and the removal alert are not built yet. Env,
//! header and token answers are shown as typed; the summary masks the literal values.
use super::{Buttons, Common, Facts, Field, List, Panel, Row};

/// A wizard picker: the source, a preset, a server to import, or "Save to".
pub fn pick(title: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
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
