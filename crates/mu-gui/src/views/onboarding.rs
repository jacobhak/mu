//! The first-run checklist a draft shows where its transcript will be.

use super::{Icon, ViewCtx, button, form_group, form_row, icon, meta, text};
use crate::theme::{metrics, ty};
use crate::ux::press::{self, KeyRoute};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use std::rc::Rc;

/// What a press on a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Place,
    Permissions,
    Model,
    Import,
    Mcp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardRow {
    pub step: Step,
    pub done: bool,
    pub title: &'static str,
    pub detail: String,
    pub action: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub rows: Vec<CardRow>,
    /// The row the keys are on, while the card has them.
    pub selected: Option<usize>,
    pub note: &'static str,
}

pub type Press = Rc<dyn Fn(Step, &mut Window, &mut App)>;

pub fn card(c: &ViewCtx, data: &Card, press: Press) -> AnyElement {
    let t = c.t;
    let rows = data
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let mark =
                if r.done { icon(Icon::CircleCheck, ty::BODY, t.ok) } else { icon(Icon::Circle, ty::BODY, t.tertiary) };
            let label = div().flex().flex_col().min_w_0().child(r.title).child(meta(t).child(r.detail.clone()));
            let lead = div().flex().items_center().min_w_0().gap(pt(metrics::STACK)).child(mark).child(label);
            let (step, press) = (r.step, press.clone());
            let selector = format!("onboard-{i}");
            let action = press::pressable_fill(
                ("onboard", i),
                // gate: allow(raw-button) a lone button of a checklist row, which the arrows and Return reach
                button(t, r.action, data.selected == Some(i)),
                None,
                KeyRoute::Nav("Return on an empty message, then arrows + Return"),
                move |_, window, cx| press(step, window, cx),
            )
            .debug_selector(move || selector.clone());
            form_row(t, lead, action).into_any_element()
        })
        .collect();
    let card = div()
        .w_full()
        .max_w(pt(metrics::PALETTE_W))
        .flex()
        .flex_col()
        .gap(pt(metrics::PARA_GAP))
        .child(text(t, ty::TITLE2).font_weight(ty::TITLE2.emphasized).child("Set up mu"))
        .child(form_group(t, rows))
        .child(meta(t).child(data.note));
    div()
        .id("onboard-card")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .px(pt(metrics::PAD))
        .overflow_y_scroll()
        .child(card)
        .into_any_element()
}
