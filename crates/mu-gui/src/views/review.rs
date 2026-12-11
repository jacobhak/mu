//! The review view: the branch's diff by file. It follows the focused session, or is pinned to one
//! (the header then names it and shows a pin). A file row folds its diff; an expanded diff is drawn by `diff::view`,
//! which carries the file's own header.
use super::plan::{Scope, heading};
use super::{Icon, ViewCtx, diff, dim, icon, meta, mono, row, separator, small};
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, Window, div};
use std::path::Path;
use std::rc::Rc;

/// What a click on a file's row asks: its path, to fold or unfold.
pub type Toggle = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// The branch's changes: the scope it is taken over (e.g. "Branch since main"), the totals and the files.
pub struct Branch {
    pub scope: String,
    pub plus: usize,
    pub minus: usize,
    pub files: Vec<FileDiff>,
}

/// One file's change: its counts, and its diff in the terminal's diff form (`text::diffview`).
pub struct FileDiff {
    pub path: String,
    pub plus: usize,
    pub minus: usize,
    pub diff: String,
    pub expanded: bool,
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, scope: &Scope, branch: &Branch, toggle: Option<&Toggle>) -> AnyElement {
    view_with(c, scope, branch, toggle, None, None)
}

pub fn view_with(
    c: &ViewCtx,
    scope: &Scope,
    branch: &Branch,
    toggle: Option<&Toggle>,
    selected: Option<usize>,
    scroll: Option<&ScrollHandle>,
) -> AnyElement {
    let t = c.t;
    let header = div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(heading(t, "Review", scope))
        .child(counts(t, &branch.scope, branch.plus, branch.minus));
    let mut body = div()
        .id("review-scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .when_some(scroll, |d, h| d.track_scroll(h))
        .px(pt(metrics::PAD))
        .pb(pt(metrics::PAD));
    for (n, f) in branch.files.iter().enumerate() {
        body = body.child(file(c, f, n, selected == Some(n), toggle).flex_none());
    }
    let root = div().flex().flex_col().size_full().child(header).child(separator(t)).child(body);
    dim(c, root).into_any_element()
}

/// The scope's name and the totals, the `+` in `ok` and the `−` in `err`.
fn counts(t: &crate::theme::Theme, scope: &str, plus: usize, minus: usize) -> Div {
    meta(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(press::truncated("review-scope", div().child(scope.to_string()), scope.to_string()))
        .child(div().flex_none().text_color(t.ok).child(format!("+{plus}")))
        .child(div().flex_none().text_color(t.err).child(format!("−{minus}")))
}

/// A file row: a disclosure chevron, the path in mono and the counts trailing. Expanded, its diff replaces the row.
fn file(c: &ViewCtx, f: &FileDiff, n: usize, selected: bool, toggle: Option<&Toggle>) -> Div {
    let t = c.t;
    let click = |el: Div, hover: Option<gpui::Hsla>| match toggle {
        Some(toggle) => {
            let (toggle, path) = (toggle.clone(), f.path.clone());
            press::pressable_fill(
                ("review-file", n),
                el,
                hover,
                press::KeyRoute::Nav("arrows + Enter"),
                move |_, window, cx| toggle(path.clone(), window, cx),
            )
        }
        None => el.id(("review-file", n)),
    };
    if f.expanded {
        // gate: allow(swallowed-error) a file without an extension has no language: plain text
        let lang = Path::new(&f.path).extension().and_then(|e| e.to_str()).unwrap_or_default();
        return div().flex().flex_col().pb(pt(metrics::GRID)).child(click(
            div()
                .debug_selector(|| "review-file-open".to_string())
                .when(selected && c.focused, |d| d.rounded(pt(metrics::RADIUS)).border_1().border_color(t.accent))
                .child(diff::view(t, ("review-diff", n).into(), &f.path, lang, &f.diff, true)),
            None,
        ));
    }
    let head = click(row(t, selected, c.focused).debug_selector(|| "review-file".to_string()), Some(t.fill))
        .child(icon(Icon::ChevronRight, ty::BODY, t.tertiary))
        .child(press::truncated("review-path", mono(t).flex_1().child(f.path.clone()), f.path.clone()))
        .child(
            small(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .flex_none()
                .child(div().text_color(t.ok).child(format!("+{}", f.plus)))
                .child(div().text_color(t.err).child(format!("−{}", f.minus))),
        );
    div().flex().flex_col().child(head)
}
