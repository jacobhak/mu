//! Memory (gui-wireframes 7c, "Memory"): the picker of entry files, notes and History; a commit's diff with revert;
//! the editor view that opens in a tile beside a session (header like the review view's); and the waiting state of
//! an external editor. The picker and History are lists; the diff and the editor are drawn here. Not driven yet: the
//! memory host calls are a plugin's, and the editor and external editor need the program runner (Phase 4 step 6).
use super::{Common, List, Panel, Row, body, buttons, note, panel, status};
use crate::theme::{Theme, metrics, ty};
use crate::views::{Icon, ViewCtx, card, diff, meta, prose, separator, ui};
use gpui::prelude::*;
use gpui::{AnyElement, Div, px};

/// `/memory`: the entry files, the notes, and History, with the review state as the line above.
pub fn picker(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Memory".into(), host, status: None, notes: vec!["review on · 2 queued".into()] },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↑↓", "Move"), ("↩", "Open"), ("Esc", "Close")],
    })
}

/// History: the last commits, newest first.
pub fn history(rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Memory history (7 commits)".into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↑↓", "Move"), ("↩", "Show diff"), ("r", "Revert"), ("Esc", "Close")],
    })
}

/// The commit the sample diff shows: the decisions file, one line changed and one added.
const DIFF: &str = concat!(
    "--- a/gui-design-decisions.md\n",
    "+++ b/gui-design-decisions.md\n",
    "@@ -1,4 +1,5 @@\n",
    " # Setup decisions\n",
    " \n",
    "-Log in: the picker opens a dialog.\n",
    "+Log in: the picker opens a floating panel over the layout.\n",
    "+Settings: a second window, Cmd+,.\n",
    " Forms are grouped forms.\n",
);

/// A commit's diff, its stat above, and the revert and done buttons.
pub fn commit_diff(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    panel(
        c,
        &Common { title: "a3f9c1e Record the setup decisions".into(), host: None, status: None, notes: Vec::new() },
        body()
            .child(note(t, "1 file changed, 2 insertions, 1 deletion"))
            .child(
                card(t)
                    .id("memory-diff")
                    .max_h(px(metrics::ROW_H * 10.0))
                    .overflow_y_scroll()
                    .py(px(metrics::PAD))
                    .child(diff::view(t, "gui-design-decisions.md", "md", DIFF, true)),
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
        &Common {
            title: "gui-design-decisions.md".into(),
            host: None,
            status: None,
            notes: vec!["mu reads the file back when TextEdit quits.".into()],
        },
        body().child(status(t, Icon::Loader, t.accent, "Editing in TextEdit…")).child(buttons(t, &["Cancel"], None)),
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
