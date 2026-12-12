//! Scenes of the floating request panel and the docks of programs the window runs (`mu-gui --shots`): an approval and
//! a question waiting in a session the panel shows over the window, the `⚑` marks on a tab and a tile, and the dock
//! while `$VISUAL` or the default app holds the keys. The dialogs are mu-front's states, as the session holds them.
use super::{Build, Scene, fixtures};
use crate::child::Mode;
use crate::theme::{Theme, metrics, ty};
use crate::views::dock::Dock;
use crate::views::floating::{self, FloatingPanel};
use crate::views::request;
use crate::views::transcript::{self, Toggle, TranscriptState};
use crate::views::{ViewCtx, text, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::{AgentEvent, AskOption, AskQuestion};
use mu_base::permissions::ApprovalRequest;
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::block::BlockId;
use mu_front::dialogs::Dialogs;
use mu_front::keymap::Keymap;
use std::rc::Rc;
use tokio::sync::oneshot;

const AREA: &str = "Floating";

pub fn scenes() -> Vec<Scene> {
    let s = |name: &'static str, width: f32, height: f32, light: bool, build: Build| Scene {
        area: AREA,
        name,
        width,
        height,
        light,
        build,
    };
    vec![
        s("Quick Look", 800., 590., true, quick_look),
        s("approval waiting", 960.0, 720.0, true, approval),
        s("question waiting", 960.0, 720.0, false, question),
        s("tab and tile marks", 560.0, 120.0, false, marks),
        s("editing in $VISUAL", 560.0, 300.0, false, editing_visual),
        s("editing in the default app", 560.0, 300.0, false, editing_default),
    ]
}

fn quick_look(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(t.well)
        .child(crate::views::quicklook::scene_header(&c, window, cx))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .justify_center()
                .child(div().bg(t.window).p(pt(metrics::PAD)).child(body(t, None))),
        )
        .into_any_element()
}

/// The session's transcript in a tile, with `dock` (if any) at its foot.
fn body(t: &Theme, dock: Option<AnyElement>) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    let agent = fixtures::view(turn());
    let toggle: Toggle = Rc::new(|_: BlockId, _: &mut Window, _: &mut App| {});
    let units = transcript::content(&c, &agent, &TranscriptState::default(), &toggle);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(div().flex_1().min_h_0().overflow_hidden().child(units))
        .children(dock)
        .into_any_element()
}

fn turn() -> Vec<AgentEvent> {
    vec![
        AgentEvent::UserPrompt {
            text: "the release check failed on the Mac job, can you look at it?".into(),
            images: Vec::new(),
            command: None,
        },
        AgentEvent::Text("The check runs `git push` for the release branch; I need your go-ahead to push it.".into()),
        AgentEvent::BlockEnd,
    ]
}

/// The floating panel over the window, with the dialogs' request docked in the panel.
fn over_window(t: &Theme, title: &str, dialogs: &Dialogs<Dock>) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    let dock = request::dock(&c, dialogs, &Keymap::defaults(), None);
    let panel = floating::view(
        &c,
        FloatingPanel {
            title: title.into(),
            host: "test-cluster".into(),
            body: body(t, dock),
            on_open: None,
            on_close: None,
        },
    );
    div().size_full().relative().child(body(t, None)).child(floating::layer(t, panel)).into_any_element()
}

fn approval(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let request = ApprovalRequest {
        tool: "bash".into(),
        call_id: "c1".into(),
        title: "bash: git push origin HEAD:refs/heads/fix/attach-reconnect".into(),
        reason: "not covered by your rules (mode: ask)".into(),
        body: "git push origin HEAD:refs/heads/fix/attach-reconnect".into(),
        from: None,
        grant: None,
        models: Vec::new(),
    };
    let (tx, _rx) = oneshot::channel();
    let mut dialogs = Dialogs::default();
    dialogs.open(Dock::Approve(Box::new(ApproveState::new(request, tx))));
    over_window(t, "Deploy pod adapter", &dialogs)
}

fn question(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let q = AskQuestion {
        question: "Which runner should the release check use?".into(),
        context: Some("The Mac job failed last time; the Linux one passed.".into()),
        header: Some("Runner".into()),
        options: vec![
            option("Mac mini", Some("the self-hosted Mac, as the release does")),
            option("Linux", Some("the Linux runner, faster")),
        ],
        multi: false,
        recommended: None,
        confirm: false,
        skippable: false,
    };
    let (tx, _rx) = oneshot::channel();
    let mut dialogs = Dialogs::default();
    dialogs.open(Dock::Ask(Box::new(AskState::new(vec![q], tx))));
    over_window(t, "Fix flaky attach test", &dialogs)
}

fn option(label: &str, description: Option<&str>) -> AskOption {
    AskOption {
        label: label.into(),
        description: description.map(Into::into),
        preview: None,
        kind: None,
        artifact: None,
    }
}

/// A tab with a request waiting, beside one without; a tile whose title carries the `⚑`.
fn marks(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let tabs = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::PAD))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .child(floating::tab_title(t, "Design", 2))
        .child(floating::tab_title(t, "Release", 0));
    let tile = text(t, ty::BODY)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H))
        .px(pt(metrics::PAD))
        .child(floating::flag(t))
        .child(div().font_weight(ty::BODY.emphasized).child("Deploy pod adapter"))
        .child(div().text_color(t.secondary).child("test-cluster"));
    div().size_full().bg(t.chrome).flex().flex_col().child(tabs).child(tile).into_any_element()
}

fn editing_visual(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    body(t, Some(floating::editing(&c, "Editing in vim…", Mode::Visual, None)))
}

fn editing_default(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    body(t, Some(floating::editing(&c, "Editing in the default app", Mode::Default, None)))
}
