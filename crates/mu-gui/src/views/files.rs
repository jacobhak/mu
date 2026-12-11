//! The files view: the files the session it follows touched or mentioned, over an outline of its working directory.
//! Its header is the review view's. The outline is shown only when the caller has one: the host lists no directory
//! yet, so the recent files are what a session carries.
use super::plan::{Scope, heading};
use super::{Icon, ViewCtx, dim, icon, mono, row, separator, small, ui};
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, div};
use mu_front::agent_view::AgentView;

/// What the files view lists: the recent paths, newest first, and the outline of the working directory.
pub struct Files {
    pub recent: Vec<String>,
    pub outline: Vec<Outline>,
}

/// One outline line: a folder or a file, `depth` levels under the root.
pub struct Outline {
    pub name: String,
    pub depth: usize,
    pub dir: bool,
}

impl Files {
    /// The recent files of a session, as its view keeps them.
    pub fn of(v: &AgentView, outline: Vec<Outline>) -> Files {
        Files { recent: v.recent_files.iter().cloned().collect(), outline }
    }
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, scope: &Scope, files: &Files) -> AnyElement {
    view_with(c, scope, files, None)
}

pub fn view_with(c: &ViewCtx, scope: &Scope, files: &Files, scroll: Option<&ScrollHandle>) -> AnyElement {
    let t = c.t;
    let header = div().flex().flex_col().gap(pt(metrics::GRID)).p(pt(metrics::PAD)).child(heading(t, "Files", scope));
    let mut body = div()
        .id("files-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .when_some(scroll, |d, h| d.track_scroll(h))
        .flex()
        .flex_col()
        .px(pt(metrics::PAD))
        .pb(pt(metrics::PAD));
    if !files.recent.is_empty() {
        body = body.child(group_label(t, "Recent"));
        for p in &files.recent {
            body = body.child(recent_row(t, p));
        }
    }
    if !files.outline.is_empty() {
        body = body.child(group_label(t, "Outline"));
        for o in &files.outline {
            body = body.child(outline_row(t, o));
        }
    }
    dim(c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
}

fn group_label(t: &Theme, text: &'static str) -> Div {
    small(t)
        .font_weight(ty::SUBHEADLINE.emphasized)
        .px(pt(metrics::GRID))
        .pt(pt(metrics::STACK))
        .pb(pt(metrics::GRID))
        .child(text)
}

/// A touched or mentioned file: its icon and its path in mono.
fn recent_row(t: &Theme, path: &str) -> Div {
    row(t, false, false).child(icon(Icon::File, ty::BODY, t.secondary)).child(press::truncated(
        "recent-path",
        mono(t).flex_1().child(path.to_string()),
        path.to_string(),
    ))
}

/// One outline line, indented by its depth.
fn outline_row(t: &Theme, o: &Outline) -> Div {
    let i = if o.dir { Icon::Folder } else { Icon::File };
    row(t, false, false)
        .pl(pt(metrics::GRID + metrics::INDENT * o.depth as f32))
        .child(icon(i, ty::BODY, t.secondary))
        .child(press::truncated("outline-name", ui(t).flex_1().child(o.name.clone()), o.name.clone()))
}
