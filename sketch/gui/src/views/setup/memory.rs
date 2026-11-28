//! Memory (gui-wireframes 7c, "Memory"): the picker of entry files, notes and History; a commit's diff with revert;
//! the editor view that opens in a tile beside a session (header like the review view's); and the waiting state of
//! an external editor.
use super::{body, buttons, choice, hints, list, note, panel, status};
use crate::data::{DiffKind, DiffLine};
use crate::theme::{Theme, metrics, ty};
use crate::views::{Icon, ViewCtx, card, diff, meta, prose, separator, ui};
use gpui::prelude::*;
use gpui::{AnyElement, Div, px};

/// `/memory`: the entry files, the notes, and History, with the review state as the line above.
pub fn picker(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Memory",
        body()
            .child(note(t, "review on · 2 queued"))
            .child(list(vec![
                choice(t, true, false, "User memory", "1204/8000"),
                choice(t, false, false, "This repository", "3390/8000"),
                choice(t, false, false, "gui-design-decisions", "How to work on the mu desktop app design"),
                choice(t, false, false, "History", "last 50 commits"),
            ]))
            .child(hints(t, &[("↑↓", "Move"), ("↩", "Open"), ("Esc", "Close")])),
    )
}

/// History: the last commits, newest first.
pub fn history(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "Memory history (7 commits)",
        body()
            .child(list(vec![
                choice(t, true, false, "a3f9c1e  Record the setup decisions", "2h"),
                choice(t, false, false, "77be0d2  Note the model sets", "1d"),
                choice(t, false, false, "5c10aa9  Add the scout role", "3d"),
            ]))
            .child(hints(t, &[("↑↓", "Move"), ("↩", "Show diff"), ("r", "Revert"), ("Esc", "Close")])),
    )
}

/// A commit's diff, its stat above, and the revert and done buttons.
pub fn commit_diff(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let lines = [
        DiffLine { no: Some(1), kind: DiffKind::Context, text: "# Setup decisions", changed: None },
        DiffLine { no: Some(2), kind: DiffKind::Context, text: "", changed: None },
        DiffLine {
            no: Some(3),
            kind: DiffKind::Del,
            text: "Log in: the picker opens a dialog.",
            changed: Some((27, 33)),
        },
        DiffLine {
            no: Some(3),
            kind: DiffKind::Add,
            text: "Log in: the picker opens a floating panel over the layout.",
            changed: Some((27, 57)),
        },
        DiffLine { no: Some(4), kind: DiffKind::Add, text: "Settings: a second window, Cmd+,.", changed: None },
        DiffLine { no: Some(5), kind: DiffKind::Context, text: "Forms are grouped forms.", changed: None },
    ];
    panel(
        c,
        "a3f9c1e Record the setup decisions",
        body()
            .child(note(t, "1 file changed, 2 insertions, 1 deletion"))
            .child(
                card(t)
                    .id("memory-diff")
                    .max_h(px(metrics::ROW_H * 10.0))
                    .overflow_y_scroll()
                    .py(px(metrics::PAD))
                    .child(diff::lines(t, &lines)),
            )
            .child(buttons(t, &["Revert"], Some("Done"))),
    )
}

/// The memory file open in the app. It takes the keys in its tile, so the ring is the tile's.
pub fn editor(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let heading = div_row()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Memory"))
        .child(ui(t).min_w_0().truncate().child("gui-design-decisions.md"));
    let header = div_col().p(px(metrics::PAD)).child(heading).child(meta(t).child("~/.mu/memory · 1204/8000"));
    let page = card(t)
        .id("memory-editor")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .m(px(metrics::PAD))
        .p(px(metrics::PAD))
        .gap(px(metrics::STACK))
        .child(prose(t).child("The desktop app is designed before it is built; every screen is sketched first."))
        .child(
            prose(t).child("Visuals are the owner's call. Apple's HIG is the reference; the TUI only for behaviour."),
        )
        .child(prose(t).child("Settings that belong to no session live in the Settings window, Cmd+,."))
        .child(div_row().child(prose(t).child("Keep one line per decision.")).child(div_caret(t)));
    let footer = div_row()
        .justify_end()
        .gap(px(metrics::STACK))
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD))
        .child(crate::views::button(t, "Open in External Editor", false))
        .child(crate::views::button(t, "Save", true));
    div_col().size_full().child(header).child(separator(t)).child(page).child(footer).into_any_element()
}

/// The external editor is open on the file: the panel waits until the program quits.
pub fn external(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        "gui-design-decisions.md",
        body()
            .child(status(t, Icon::Loader, t.accent, "Editing in TextEdit…"))
            .child(note(t, "mu reads the file back when TextEdit quits."))
            .child(buttons(t, &["Cancel"], None)),
    )
}

fn div_row() -> Div {
    gpui::div().flex().items_center().gap(px(metrics::GRID))
}

fn div_col() -> Div {
    gpui::div().flex().flex_col()
}

/// The text caret after the last line, in the accent.
fn div_caret(t: &Theme) -> Div {
    gpui::div().flex_none().w(px(1.)).h(px(ty::BODY.line)).bg(t.accent)
}
