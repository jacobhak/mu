//! The open picture: it looks like Quick Look, a title bar with the close button and the name and
//! size, then the picture edge to edge, the panel wrapping the picture.

use super::transcript::picture_file;
use super::{Icon, ViewCtx, icon, popover, separator, small, ui};
use crate::keys::Prim;
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, ObjectFit, Window, div, relative};
use mu_front::block::ImageRef;
use std::rc::Rc;

pub type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// The panel for image `n` (from 1), centred over the tile. A click outside it, or the close button, calls `close`.
pub fn view(c: &ViewCtx, img: &ImageRef, n: usize, close: &Close) -> AnyElement {
    let t = c.t;
    let out = close.clone();
    let x = close.clone();
    let picture = match picture_file(img) {
        Some(file) => div().flex_1().min_h_0().child(gpui::img(file).size_full().object_fit(ObjectFit::Contain)),
        None => div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_color(t.tertiary)
            .child(small(t).child("Loading the picture…")),
    };
    let esc = c.hint_prim(Prim::Cancel);
    let bar = ui(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H))
        .px(pt(metrics::GRID))
        .child(press::tip(
            press::pressable_fill(
                "quicklook-close",
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .gap(pt(metrics::GRID))
                    .h(pt(metrics::CONTROL_H_SM))
                    .min_w(pt(metrics::CONTROL_H_SM))
                    .when(esc.is_some(), |d| d.px(pt(metrics::GRID)))
                    .rounded(pt(metrics::RADIUS))
                    .debug_selector(|| "quicklook-close".to_string())
                    .child(icon(Icon::X, ty::BODY, t.secondary))
                    .children(esc),
                Some(t.fill),
                press::KeyRoute::Nav("Esc"),
                move |_, window, cx| x(window, cx),
            ),
            c.tip_prim("Close", Prim::Cancel),
        ))
        .child(press::truncated(
            "quicklook-title",
            div().flex_1().font_weight(ty::BODY.emphasized).child(format!("Image {n}")),
            format!("Image {n}"),
        ))
        .child(div().flex_none().text_color(t.secondary).child(img.label()));
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            popover(t)
                .p_0()
                .overflow_hidden()
                .w(relative(0.8))
                .h(relative(0.8))
                .debug_selector(|| "quicklook".to_string())
                .on_mouse_down_out(move |_, window, cx| out(window, cx))
                .child(bar)
                .child(separator(t))
                .child(picture),
        )
        .into_any_element()
}
