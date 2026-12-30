//! Scenes of the PR panel (`mu-gui --shots`): the real column over the fixture PR, at the top and scrolled down,
//! and for a draft and a merged PR. The merge and close confirms are native alerts, so they have no scene.
use super::{Build, Scene};
use crate::pr_panel::tests_kit as kit;
use crate::theme::{Theme, metrics};
use crate::views::pr_panel::{Item, Model, Status, body, head};
use crate::views::{meta, prose, separator};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_github::PrDetail;
use std::time::{Duration, UNIX_EPOCH};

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
        s("PR panel", 2420.0, true, top),
        s("PR panel, focused description", 2170.0, false, focused_description),
        s("PR merge options", 810.0, true, merge_options),
        crate::pr_panel::edit_scene(),
        s("PR panel, draft", 510.0, false, draft),
        s("PR panel, merged", 560.0, true, merged),
        Scene {
            area: "Pull requests list",
            name: "Pull requests list: B",
            width: metrics::FLOAT_W,
            height: metrics::FLOAT_H,
            light: true,
            build: pull_requests,
        },
        Scene {
            area: "PR diff",
            name: "PR diff",
            width: metrics::FLOAT_W + metrics::PR_BAR_W,
            height: 630.0,
            light: true,
            build: diff,
        },
    ]
}

fn pull_requests(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    use crate::views::pr::pulls::{Row, scene};
    use mu_github::{ChecksRollup as C, PrState, ReviewDecision as R};
    let row = |repo: &str, number, title: &str, owner: &str, state, checks, review| {
        let mut pr = kit::open().summary;
        pr.repo.name = repo.into();
        pr.number = number;
        pr.title = title.into();
        pr.state = state;
        pr.checks = checks;
        pr.review = review;
        pr.updated_at = "2026-12-13T10:00:00Z".into();
        Row { pr, owner: Some(owner.into()) }
    };
    let open = PrState::Open;
    let groups = [
        vec![
            row(
                "mu",
                214,
                "Keep queued messages across reconnects",
                "Reconnect outbox",
                open,
                C::Passing,
                R::ReviewRequired,
            ),
            row("relay", 67, "Rotate relay logs by size", "Relay maintenance", open, C::Pending, R::ReviewRequired),
        ],
        vec![
            row("mu", 212, "Back off after a disconnect", "Reconnect backoff", open, C::Passing, R::Approved),
            row("mu", 217, "Count replayed messages", "Replay metrics", PrState::Draft, C::Failing, R::None),
            row("site", 39, "Explain offline mode", "Offline docs", open, C::Passing, R::ChangesRequested),
        ],
    ];
    scene(t, &groups, UNIX_EPOCH + Duration::from_secs(1_797_163_200))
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

enum BarMode {
    Normal,
    MergeOptions,
    FocusedDescription,
}

/// The right bar with the panel's whole column (it scrolls in the app).
fn bar(
    t: &Theme,
    main: impl IntoElement,
    detail: &PrDetail,
    stack: &[crate::views::pr_panel::StackRow],
    mode: BarMode,
) -> AnyElement {
    let open_threads =
        detail.threads.iter().filter(|thread| !thread.is_resolved).map(|thread| thread.id.clone()).collect();
    let focused = matches!(mode, BarMode::FocusedDescription);
    let m = Model {
        pinned: false,
        status: Status::Ready,
        detail: Some(detail),
        stack,
        has_stack: stack.iter().any(|r| r.depth > 0),
        passing_open: false,
        description_open: focused,
        open_threads: &open_threads,
        open_logs: &std::collections::HashSet::new(),
        check_logs: &std::collections::HashMap::new(),
        now: UNIX_EPOCH + Duration::from_secs(1_796_817_600),
        busy: None,
        selected: focused.then_some(&Item::Description),
        focused,
        reveal: None,
        review: None,
        merge: Some(crate::views::pr_panel::MergeView {
            method: detail.default_merge_method(),
            menu: matches!(mode, BarMode::MergeOptions),
            delete: detail.merge_options.delete_branch_on_merge,
            fields: None,
        }),
    };
    div()
        .size_full()
        .flex()
        .bg(t.window)
        .child(main)
        .child(div().flex_none().w(pt(metrics::DIVIDER)).h_full().bg(t.separator))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(pt(metrics::PR_BAR_W))
                .h_full()
                .overflow_hidden()
                .child(head(t, |_, _, _| {}))
                .child(separator(t))
                .child(div().flex_1().min_h_0().overflow_hidden().child(body(t, &m, None))),
        )
        .into_any_element()
}

fn top(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut detail = kit::open();
    detail.body = concat!(
        "Keep messages queued until the receiver acknowledges them, including after a disconnect during replay.",
        "\n\nTested with a disconnect between send and ACK."
    )
    .into();
    bar(t, tile(t), &detail, &kit::stack(), BarMode::Normal)
}

fn focused_description(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, tile(t), &kit::open(), &[], BarMode::FocusedDescription)
}

fn merge_options(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut detail = kit::open();
    detail.merge_options.delete_branch_on_merge = true;
    bar(t, tile(t), &detail, &[], BarMode::MergeOptions)
}

fn draft(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, tile(t), &kit::draft(), &[], BarMode::Normal)
}

fn diff(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    bar(
        t,
        div().flex_1().min_w_0().h_full().child(crate::pr_diff::sample(t, window, cx)),
        &crate::pr_diff::sample_detail(),
        &kit::stack(),
        BarMode::Normal,
    )
}

fn merged(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    bar(t, tile(t), &kit::merged(), &[], BarMode::Normal)
}
