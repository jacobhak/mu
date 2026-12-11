//! Models (model roles, session model and model sets): the roles editor's picker, a role's
//! grouped form (model, thinking, fallbacks, description, delegate, clear, delete), the model listing for a role, and
//! the model sets. The import offer is a startup offer (`offers.rs`).
use super::{Buttons, Common, Form, Group, List, Panel, Row, Status};

/// The roles of the active set: one row each, the role's model and thinking as its detail.
pub fn roles(set: &str, path: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Model roles".into(),
            host,
            status: None,
            notes: vec![format!("Saved configuration · set {set}"), path.into()],
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Edit"), ("Esc", "Close")],
    })
}

/// The model a role uses: the models the providers list, with `note` (the providers' error, when one did not read)
/// above them.
pub fn model(role: &str, rows: Vec<Row>, selected: usize, note: &str, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: format!("Model for {role}"), host, status: None, notes: vec![note.into()] },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// A role's thinking level: no override, then the levels.
pub fn thinking(role: &str, rows: Vec<Row>, selected: usize, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: format!("Thinking for {role}"), host, status: None, notes: Vec::new() },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// The roles a custom role falls back to, in order: choosing one adds it at the end or removes it.
pub fn fallbacks(role: &str, note: &str, rows: Vec<Row>, selected: usize, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: format!("Fallbacks for {role}"), host, status: None, notes: vec![note.into()] },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Add or remove"), ("Esc", "Back")],
    })
}

/// `/modelset`: the sets, the active one ticked, each with its default model.
pub fn sets(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Model sets".into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Make active"), ("Esc", "Close")],
    })
}

/// A role's settings: its model and thinking, then (a custom role's) fallbacks, description and delegation, then the
/// destructive rows, then Cancel and Save. Drawn as the sketch's grouped form.
pub fn edit(role: &str, groups: Vec<Group>, selected: usize, status: Option<Status>, host: Option<String>) -> Panel {
    Panel::Form(Form {
        common: Common { title: format!("Edit {role}"), host, status, notes: Vec::new() },
        groups,
        selected,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Save"), ..Buttons::default() },
    })
}
