//! Scenes of the PR panel (`mu-gui --shots`): the real column over the fixture PR, at the top and scrolled down,
//! and for a draft and a merged PR. The merge and close confirms are native alerts, so they have no scene.
use super::{Build, Scene};
use crate::pr_panel::tests_kit as kit;
use crate::theme::{Theme, metrics};
use crate::views::pr_panel::{Model, Status, body, head};
use crate::views::{meta, prose, separator};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_github::PrDetail;

const AREA: &str = "PR panel";

pub fn scenes() -> Vec<Scene> {
    let s = |name: &'static str, height: f32, light: bool, build: Build| Scene {
        area: AREA,
        name,
        width: 1100.0,
        height,
        light,
        build,
    };
    vec![
        s("PR panel", 1340.0, true, top),
        s("PR panel, draft", 420.0, false, draft),
        s("PR panel, merged", 420.0, true, merged),
    ]
}

/// What the tile beside the panel shows: the end of the session's transcript.
fn tile(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(pt(metrics::PARA_GAP))
        .p(pt(metrics::PAD_WIDE))
        .bg(t.window)
        .child(prose(t).child("Opened mu#214 on top of mu#212. The macOS job fails in the reconnect test; I'll look."))
        .child(meta(t).child("$ gh pr checks 214 · 1 failing"))
}

/// The right bar with the panel's whole column (it scrolls in the app).
fn bar(t: &Theme, detail: &PrDetail, stack: &[crate::views::pr_panel::StackRow]) -> AnyElement {
    let m = Model { status: Status::Ready, detail: Some(detail), stack, passing_open: false, busy: None };
    div()
        .size_full()
        .flex()
        .bg(t.window)
        .child(tile(t))
        .child(div().flex_none().w(pt(metrics::DIVIDER)).h_full().bg(t.separator))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(pt(metrics::PR_BAR_W))
                .h_full()
                .overflow_hidden()
                .child(head(t))
                .child(separator(t))
                .child(div().flex_1().min_h_0().overflow_hidden().child(body(t, &m, None))),
        )
        .into_any_element()
}

fn top(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, &kit::open(), &kit::stack())
}

fn draft(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, &kit::draft(), &[])
}

fn merged(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, &kit::merged(), &[])
}
