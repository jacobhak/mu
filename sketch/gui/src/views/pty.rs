//! The `Pty` block: a terminal in use, drawn as the bash card with the terminal's screen as its body. The card takes
//! the ring while it has the keys, and the caret sits on the cursor's row. Esc kills the command and leaves the
//! terminal (the TUI's terminal context), so it is the hint while the card has the keys.
use super::{Icon, card, icon, meta, mono, separator, shortcut, small};
use crate::data::Pty;
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{Div, div, px};

pub fn block(t: &Theme, p: &Pty) -> Div {
    let status = meta(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(Icon::Loader, ty::CALLOUT, t.accent))
        .child(p.time);
    let mut head = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .child(icon(Icon::Terminal, ty::BODY, t.tertiary))
        .child(mono(t).flex_1().min_w_0().truncate().child(p.command))
        .child(status);
    if p.keys {
        head = head.child(shortcut(t, "Esc")).child(small(t).child("Kill and leave"));
    }
    let caret = || div().flex_none().w(px(metrics::DIVIDER)).h(px(ty::CODE.line)).bg(t.accent);
    let last = p.screen.len().saturating_sub(1);
    let mut screen = mono(t).flex().flex_col().px(px(metrics::PAD)).py(px(metrics::PAD)).text_color(t.secondary);
    for (n, l) in p.screen.iter().enumerate() {
        let text = if l.is_empty() { " " } else { *l };
        let row = div().flex_none().flex().items_center().whitespace_nowrap().child(text);
        let row = if p.keys && n == last { row.child(caret()) } else { row };
        screen = screen.child(row);
    }
    card(t)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .border_1()
        .border_color(if p.keys { t.focus_ring } else { gpui::transparent_black() })
        .child(head)
        .child(separator(t))
        .child(screen)
}
