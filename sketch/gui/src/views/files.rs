//! The files view: the files the session it follows touched or mentioned, over an outline of the working directory.
//! Its header is the review view's.
use super::plan::heading;
use super::{Icon, ViewCtx, dim, icon, mono, row, separator, small, ui};
use crate::data::{FileRow, FileState, OutlineRow};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

pub fn view(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let header = div().flex().flex_col().gap(px(metrics::GRID)).p(px(metrics::PAD)).child(heading(c, "Files"));
    let recent: &[FileRow] = c.data.files.iter().find(|f| f.session == c.session).map_or(&[], |f| f.recent.as_slice());
    let mut body = div()
        .id(("files-scroll", c.session))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD));
    if !recent.is_empty() {
        body = body.child(group_label(t, "Recent"));
        for r in recent {
            body = body.child(recent_row(c, r));
        }
    }
    body = body.child(group_label(t, "Outline"));
    for o in &c.data.outline {
        body = body.child(outline_row(c, o));
    }
    dim(c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
}

fn group_label(t: &Theme, text: &'static str) -> Div {
    small(t)
        .font_weight(ty::SUBHEADLINE.emphasized)
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .child(text)
}

/// A touched or mentioned file: its state's icon, the path in mono, and the age of the last touch trailing.
fn recent_row(c: &ViewCtx, r: &FileRow) -> Div {
    let t = c.t;
    let i = match r.state {
        FileState::Read => Icon::Eye,
        FileState::Edited => Icon::Pencil,
        FileState::Mentioned => Icon::AtSign,
    };
    row(t, false, false)
        .child(icon(i, ty::BODY, t.secondary))
        .child(mono(t).flex_1().min_w_0().truncate().child(r.path))
        .child(small(t).flex_none().text_color(t.secondary).child(r.age))
}

/// One outline line: a folder or a file, indented by its depth.
fn outline_row(c: &ViewCtx, o: &OutlineRow) -> Div {
    let t = c.t;
    let (i, color) = if o.dir { (Icon::Folder, t.secondary) } else { (Icon::File, t.secondary) };
    row(t, false, false)
        .pl(px(metrics::GRID + metrics::INDENT * o.depth as f32))
        .child(icon(i, ty::BODY, color))
        .child(ui(t).flex_1().min_w_0().truncate().child(o.name))
}
