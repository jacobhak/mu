//! Models (gui-wireframes 7c, "Model roles, session model and model sets"): the roles editor's picker, a role's
//! grouped form (model, thinking, fallbacks, description, delegate, clear, delete), the model listing for a role, and
//! the model sets. The import offer is a startup offer (`offers.rs`). None of these flows is driven yet: the roles
//! and sets are the host's `models` calls, which the flow layer does not own.
use super::{Common, List, Panel, Row, body, buttons, group, panel, popup, section, value};
use crate::views::{ViewCtx, form_row, switch};
use gpui::AnyElement;
use gpui::prelude::*;

/// The roles of the active set: one row each, the role's model and thinking as its detail.
pub fn roles(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Model roles".into(),
            host,
            status: None,
            notes: vec!["Saved configuration · set main".into(), "~/.mu/models.toml".into()],
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↩", "Edit"), ("Esc", "Close")],
    })
}

/// The model a role uses: the models the set's provider lists, read when the picker opens.
pub fn model(role: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: format!("Model for {role}"),
            host,
            status: None,
            notes: vec!["Listed by the providers you have keys for.".into()],
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// `/modelset`: the sets, the active one ticked, each with its default model.
pub fn sets(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Model sets".into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↩", "Make active"), ("Esc", "Close")],
    })
}

/// A custom role's settings: its model and thinking, then its fallbacks, description and delegation, then the
/// destructive rows, then Cancel and Save. Drawn as the sketch's grouped form.
pub fn edit(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        &Common { title: "Edit @review".into(), host: None, status: None, notes: Vec::new() },
        body()
            .child(group(t, vec![popup(t, "Model", "opus-5"), popup(t, "Thinking", "high")]))
            .child(section(
                t,
                "Custom role",
                group(
                    t,
                    vec![
                        form_row(t, "Fallbacks", value(t, "@default then @scout", true)),
                        form_row(t, "Description", value(t, "Reviews a diff before a merge", true)),
                        form_row(t, "Delegate", switch(t, true)),
                    ],
                ),
            ))
            .child(group(
                t,
                vec![
                    form_row(t, "Clear assignment", value(t, "Save restores @default", false)),
                    form_row(t, "Delete role…", value(t, "from set main", false)),
                ],
            ))
            .child(buttons(t, &["Cancel"], Some("Save"))),
    )
}
