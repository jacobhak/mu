//! Models (gui-wireframes 7c, "Model roles, session model and model sets"): the roles editor's picker, a role's
//! grouped form (model, thinking, fallbacks, description, delegate, clear, delete), the model listing for a role, and
//! the model sets. The import offer is a startup offer (`offers.rs`).
use super::{body, buttons, choice, group, hints, list, note, panel, popup, section, value};
use crate::theme::{Theme, ty};
use crate::views::{Icon, ViewCtx, form_row, icon, switch};
use gpui::prelude::*;
use gpui::{AnyElement, Div};

/// The roles of the active set: one row each, the role's model and thinking as its detail.
pub fn roles(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Model roles",
        body()
            .child(note(t, "Saved configuration · set main"))
            .child(note(t, "~/.mu/models.toml"))
            .child(list(vec![
                choice(t, true, false, "@default", "opus-5 · high"),
                choice(t, false, false, "@task", "sonnet-5 · medium"),
                choice(t, false, false, "@scout", "haiku-5 · off"),
                choice(t, false, false, "@review", "opus-5 · high · fallback @default"),
                row_with_icon(t, "New role…"),
            ]))
            .child(hints(t, &[("↩", "Edit"), ("Esc", "Close")])),
    )
}

fn row_with_icon(t: &Theme, label: &'static str) -> Div {
    choice(t, false, false, label, "").child(icon(Icon::Plus, ty::BODY, t.secondary))
}

/// A custom role's settings: its model and thinking, then its fallbacks, description and delegation, then the
/// destructive rows, then Cancel and Save.
pub fn edit(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Edit @review",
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

/// The model a role uses: the models the set's provider lists, read when the picker opens.
pub fn model(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Model for @task",
        body()
            .child(note(t, "Listed by the providers you have keys for."))
            .child(list(vec![
                choice(t, true, true, "sonnet-5", "200k context · reasoning"),
                choice(t, false, false, "opus-5", "1M context · reasoning"),
                choice(t, false, false, "haiku-5", "200k context"),
            ]))
            .child(hints(t, &[("↩", "Choose"), ("Esc", "Back")])),
    )
}

/// `/modelset`: the sets, the active one ticked, each with its default model.
pub fn sets(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Model sets",
        body()
            .child(list(vec![
                choice(t, true, true, "main", "@default: opus-5 · active"),
                choice(t, false, false, "review", "@default: sonnet-5"),
                choice(t, false, false, "cheap", "@default: haiku-5"),
                row_with_icon(t, "New set…"),
            ]))
            .child(hints(t, &[("↩", "Make active"), ("Esc", "Cancel")])),
    )
}
