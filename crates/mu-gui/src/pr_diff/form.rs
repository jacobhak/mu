use super::{
    PrDiff,
    write::{Draft, DraftKind},
};
use crate::theme::{metrics, ty};
use crate::ux::{buttons, press};
use crate::views::{Icon, card, icon, meta, row, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{App, Context, Div, Global, KeyBinding, Window, div};
use mu_front::keymap::Action;
use mu_github::ReviewEvent;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, gpui::Action)]
#[action(namespace = pr_diff_form, no_json)]
struct FormKey(Command);

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Step(isize),
    Activate,
}

struct KeysInstalled;
impl Global for KeysInstalled {}

pub(super) fn install_keys(cx: &mut App) {
    if cx.has_global::<KeysInstalled>() {
        return;
    }
    cx.set_global(KeysInstalled);
    // Match at the textarea's depth; its stock Tab indents instead of moving focus.
    let mut keys = Vec::new();
    for scope in ["PrDiffEditor", "PrDiffEditor > Input"] {
        keys.extend([
            KeyBinding::new("tab", FormKey(Command::Step(1)), Some(scope)),
            KeyBinding::new("shift-tab", FormKey(Command::Step(-1)), Some(scope)),
        ]);
    }
    for (key, command) in [
        ("enter", Command::Activate),
        ("space", Command::Activate),
        ("left", Command::Step(-1)),
        ("right", Command::Step(1)),
    ] {
        keys.push(KeyBinding::new(key, FormKey(command), Some("PrDiffEditorControls")));
    }
    cx.bind_keys(keys);
}

const EVENTS: [(ReviewEvent, Action, &str); 3] = [
    (ReviewEvent::Approve, Action::PrDiffApprove, "Approve"),
    (ReviewEvent::RequestChanges, Action::PrDiffRequestChanges, "Request changes"),
    (ReviewEvent::Comment, Action::PrDiffReviewComment, "Comment"),
];

fn decisions(own_pr: bool, draft: &Draft) -> &'static [(ReviewEvent, Action, &'static str)] {
    if !matches!(draft.kind, DraftKind::Submit(_)) {
        &[]
    } else if own_pr {
        &EVENTS[2..]
    } else {
        &EVENTS
    }
}

impl PrDiff {
    fn form_key(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        let events = decisions(self.detail.viewer_is_author, draft);
        let count = events.len() + 2;
        let focused = draft.controls.is_focused(window);
        match command {
            Command::Step(step) => {
                let at = if focused { draft.control_at as isize } else { count as isize };
                let next = (at + step).rem_euclid(count as isize + 1) as usize;
                if next == count {
                    draft.body.focus(window, cx);
                } else {
                    draft.control_at = next;
                    draft.controls.focus(window, cx);
                }
                cx.notify();
            }
            Command::Activate if focused => {
                let action = events.get(draft.control_at).map_or(
                    if draft.control_at == events.len() { Action::PrDiffCancelWrite } else { Action::PrDiffWrite },
                    |(_, action, _)| *action,
                );
                self.action(action, window, cx);
            }
            Command::Activate => cx.propagate(),
        }
    }

    pub(super) fn editor(&self, draft: &Draft, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = &self.t;
        let (heading, label, send) = match &draft.kind {
            DraftKind::Line { anchor, single, .. } => {
                let line = anchor.start.as_ref().map_or_else(
                    || format!("line {}", anchor.line),
                    |(start, _)| format!("lines {start}–{}", anchor.line),
                );
                (format!("New comment · {line}"), "", if *single { "Post single comment" } else { "Add to review" })
            }
            DraftKind::File { path, single } => {
                let name = path.rsplit('/').next().unwrap_or(path);
                (format!("File comment · {name}"), "", if *single { "Post single comment" } else { "Add to review" })
            }
            DraftKind::EditPending { .. } => ("Edit pending comment".into(), "", "Save"),
            DraftKind::Reply { author, .. } => {
                let label = if author.is_empty() { "Reply".into() } else { format!("Reply to @{author}") };
                (label, "", "Send reply")
            }
            DraftKind::Submit(_) => ("Submit review".into(), "Review summary", "Submit review"),
        };
        let is_line = matches!(draft.kind, DraftKind::Line { .. });
        let single_mode = match draft.kind {
            DraftKind::Line { single, .. } | DraftKind::File { single, .. } => Some(single),
            _ => None,
        };
        let submit = matches!(draft.kind, DraftKind::Submit(_));
        let events = decisions(self.detail.viewer_is_author, draft);
        let focus = draft.controls.is_focused(window);
        let event_items = events.iter().enumerate().map(|(i, (event, action, label))| {
            let selected = matches!(&draft.kind, DraftKind::Submit(current) if current == event);
            let d = row(t, false, false)
                .border_1()
                .border_color(if focus && i == draft.control_at { t.focus_ring } else { gpui::transparent_black() })
                .child(icon(
                    if selected { Icon::CircleDot } else { Icon::Circle },
                    ty::BODY,
                    if selected { t.accent } else { t.secondary },
                ))
                .child(ui(t).child(*label));
            let action = *action;
            if let Some(reason) = self.event_reason(event) {
                press::tip(press::disabled(t, ("review-event", i), d), reason).into_any_element()
            } else {
                press::pressable_fill(
                    ("review-event", i),
                    d,
                    Some(t.fill_faint),
                    press::KeyRoute::Bind(action.bind()),
                    cx.listener(move |tile, _, window, cx| {
                        if let Some(draft) = &mut tile.draft {
                            draft.control_at = i;
                            draft.controls.focus(window, cx);
                        }
                        tile.action(action, window, cx);
                    }),
                )
                .into_any_element()
            }
        });
        let send_action = cx.entity().downgrade();
        let on_press: buttons::OnPress<Action> = Rc::new(move |action, window, cx| {
            crate::ux::gone::update(&send_action, cx, |tile, cx| tile.action(action, window, cx));
        });
        let buttons = buttons::row(
            t,
            self.writing_focused(window, cx) && (!focus || draft.control_at >= events.len()),
            if focus {
                buttons::ButtonFocus::at(draft.control_at.saturating_sub(events.len()))
            } else {
                Default::default()
            },
            [(Action::PrDiffCancelWrite, "Cancel"), (Action::PrDiffWrite, send)]
                .into_iter()
                .enumerate()
                .map(|(i, (action, label))| buttons::ButtonItem {
                    action,
                    label: label.into(),
                    id: ("review-editor-button", i),
                    selector: None,
                    key: press::KeyRoute::Bind(action.bind()),
                })
                .collect(),
            Some(&on_press),
        );
        let field = div()
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .border_1()
            .border_color(if draft.body.focused(window, cx) { t.focus_ring } else { gpui::transparent_black() })
            .h(pt(metrics::CONTROL_H * if submit { 3. } else { 2. }))
            .child(draft.body.element(true, |_| div(), |_, _, _| false));
        card(t)
            .flex()
            .flex_col()
            .p(pt(metrics::STACK))
            .gap(pt(metrics::GRID))
            .key_context("PrDiffEditor pr_diff_write")
            .on_action(cx.listener(|tile, key: &FormKey, window, cx| tile.form_key(key.0, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .child(ui(t).flex_1().child(heading))
                    .children(single_mode.map(|single| {
                        buttons::list_control(
                            t,
                            if single { "Single comment" } else { "Pending review" },
                            single,
                            |d| d.flex_none(),
                            |el| {
                                press::pressable_fill(
                                    "review-toggle-single",
                                    el,
                                    None,
                                    press::KeyRoute::Bind(Action::PrDiffWrite.bind()),
                                    cx.listener(|tile, _, _, cx| tile.toggle_draft_single(cx)),
                                )
                                .into_any_element()
                            },
                        )
                    }))
                    .children(is_line.then(|| {
                        buttons::list_control(
                            t,
                            "Suggest",
                            false,
                            |d| d.flex_none(),
                            |el| {
                                press::pressable_fill(
                                    "review-insert-suggestion",
                                    el,
                                    None,
                                    press::KeyRoute::Bind(Action::PrDiffComment.bind()),
                                    cx.listener(|tile, _, window, cx| tile.insert_suggestion(window, cx)),
                                )
                                .into_any_element()
                            },
                        )
                    })),
            )
            .children(submit.then(|| meta(t).child(format!("{} · Visible after you submit", self.pending_label()))))
            .children(submit.then(|| meta(t).child(label)))
            .child(field)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(pt(metrics::GRID))
                    .track_focus(&draft.controls)
                    .key_context("PrDiffEditorControls")
                    .children(event_items)
                    .child(buttons),
            )
    }

    pub(super) fn pending_label(&self) -> String {
        let count = self.pending_comments().len();
        if count == 1 { "1 pending comment".into() } else { format!("{count} pending comments") }
    }
}
