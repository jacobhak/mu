//! Memory: the picker of entry files, notes and History; a commit's diff with revert;
//! the editor view that opens in a tile beside a session (header like the review view's); and the waiting state of
//! an external editor. The picker, History and the commit's diff are panels (the driver builds them); the editor is
//! the tile's content (`views/memory.rs`, with the same drawing for the scene), and the external editor's wait is
//! the program runner's (the dock).
use super::{Buttons, Common, Diff, List, Panel, Row};
#[cfg(feature = "shots")]
use super::{body, buttons, panel, status};
#[cfg(feature = "shots")]
use crate::theme::{Theme, metrics, ty};
#[cfg(feature = "shots")]
use crate::views::{Icon, ViewCtx, card, meta, prose, separator, ui};
#[cfg(feature = "shots")]
use crate::zoom::pt;
#[cfg(feature = "shots")]
use gpui::prelude::*;
#[cfg(feature = "shots")]
use gpui::{AnyElement, Div};

/// `/memory`: the entry files, the notes, and History, with the review state as the line above.
pub fn picker(rows: Vec<Row>, review: &str, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Memory".into(), host, status: None, notes: vec![review.into()] },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↑↓", "Move"), ("↩", "Open"), ("Esc", "Close")],
    })
}

/// History: the last commits, newest first.
pub fn history(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: format!("Memory history ({})", crate::ux::copy::count(rows.len(), "commit", "commits")),
            host,
            status: None,
            notes: Vec::new(),
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↑↓", "Move"), ("↩", "Show diff"), ("r", "Revert"), ("Esc", "Close")],
    })
}

/// A commit's diff, its stat above, and the revert and done buttons.
pub fn commit(title: &str, stat: &str, name: &str, diff: &str, host: Option<String>) -> Panel {
    Panel::Diff(Diff {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        stat: stat.into(),
        name: name.into(),
        diff: diff.into(),
        buttons: Buttons { leading: vec!["Revert"], primary: Some("Done"), ..Buttons::default() },
    })
}

/// The memory file open in the app. It takes the keys in its tile, so the ring is the tile's.
#[cfg(feature = "shots")]
pub fn editor(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let heading = div_row()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Memory"))
        .child(ui(t).min_w_0().truncate().child("gui-design-decisions.md"));
    let header = div_col().p(pt(metrics::PAD)).child(heading).child(meta(t).child("~/.mu/memory · 1204/8000"));
    let page = card(t)
        .id("memory-editor")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .m(pt(metrics::PAD))
        .p(pt(metrics::PAD))
        .gap(pt(metrics::STACK))
        .child(prose(t).child("The desktop app is designed before it is built; every screen is sketched first."))
        .child(
            prose(t).child("Visuals are the owner's call. Apple's HIG is the reference; the TUI only for behaviour."),
        )
        .child(prose(t).child("Settings that belong to no session live in the Settings window, Cmd+,."))
        .child(div_row().child(prose(t).child("Keep one line per decision.")).child(div_caret(t)));
    let footer = div_row()
        .justify_end()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .pb(pt(metrics::PAD))
        .child(crate::views::button(t, "Open in External Editor", false))
        .child(crate::views::button(t, "Save", true));
    div_col().size_full().child(header).child(separator(t)).child(page).child(footer).into_any_element()
}

/// The external editor is open on the file: the panel waits until the program quits.
#[cfg(feature = "shots")]
pub fn external(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        &Common {
            title: "gui-design-decisions.md".into(),
            host: None,
            status: None,
            notes: vec!["mu reads the file back when TextEdit quits.".into()],
        },
        body().child(status(t, Icon::Loader, t.accent, &"Editing in TextEdit…".into())).child(buttons(
            t,
            &["Cancel"],
            None,
            crate::ux::buttons::ButtonFocus::default(),
            None,
        )),
    )
}

#[cfg(feature = "shots")]
fn div_row() -> Div {
    gpui::div().flex().items_center().gap(pt(metrics::GRID))
}

#[cfg(feature = "shots")]
fn div_col() -> Div {
    gpui::div().flex().flex_col()
}

/// The text caret after the last line, in the accent.
#[cfg(feature = "shots")]
fn div_caret(t: &Theme) -> Div {
    gpui::div().flex_none().w(pt(1.)).h(pt(ty::BODY.line)).bg(t.accent)
}
