//! Mock OS notification banners, as macOS draws them top-right: the session's title, its host, and what happened
//! (the owner's decision: the session leads). The scene draws them over the window (`Place::Free`).
use super::{Icon, ViewCtx, icon, meta, small, text, ui};
use crate::data::SessionId;
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

/// One banner: the session it is about and the event's text.
pub struct Banner {
    pub session: SessionId,
    pub body: &'static str,
}

/// The banner's width: the nearest size the metrics give to a macOS banner.
const WIDTH: f32 = metrics::RIGHT_BAR_W;

/// The banners stacked top-right under the title bar, the first on top.
pub fn stack(c: &ViewCtx, banners: &[Banner]) -> AnyElement {
    let mut col = div()
        .absolute()
        .top(px(metrics::TITLE_BAR_H + metrics::PAD))
        .right(px(metrics::PAD))
        .w(px(WIDTH))
        .flex()
        .flex_col()
        .gap(px(metrics::GRID));
    for b in banners {
        col = col.child(banner(c, b));
    }
    col.into_any_element()
}

fn banner(c: &ViewCtx, b: &Banner) -> Div {
    let (t, s) = (c.t, c.data.session(b.session));
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::PAD)))
        .bg(t.raised)
        .shadow(t.overlay_shadow())
        .child(mark(t))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(metrics::GRID))
                        .child(text(t, ty::HEADLINE).flex_1().min_w_0().truncate().child(s.title))
                        .child(small(t).flex_none().child("now")),
                )
                .child(meta(t).truncate().child(s.host))
                .child(ui(t).child(b.body)),
        )
}

/// The app's mark: the app has no icon asset yet, so a Lucide icon in a `fill` box stands in.
fn mark(t: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(metrics::CONTROL_H + metrics::STACK))
        .rounded(px(metrics::RADIUS))
        .bg(t.fill)
        .child(icon(Icon::Bot, ty::TITLE2, t.label))
}
