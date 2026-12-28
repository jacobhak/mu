//! A live bash call's terminal screen and command.
use super::{Icon, ViewCtx, icon, markdown, meta, mono, separator, shortcut, small};
use crate::theme::{metrics, ty};
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Window, canvas, div};
use std::rc::Rc;

/// Told the width of the card's screen as each frame lays it out: the terminal is sized to the card, not to the window.
pub type Fit = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

/// The card of a terminal running `command`: `rows` are the screen's text rows (`Screen::text_rows`) and `cursor`
/// its `(row, col)`. Focused, it takes the ring, the caret and the Esc hint.
#[allow(clippy::too_many_arguments)]
pub fn card(
    c: &ViewCtx,
    command: &str,
    elapsed: u64,
    waiting: bool,
    rows: &[String],
    cursor: (usize, usize),
    fit: Option<&Fit>,
    select: Option<&markdown::TextSelect>,
) -> AnyElement {
    let t = c.t;
    let mut status = meta(t).flex().flex_none().items_center().gap(pt(metrics::GRID));
    if waiting {
        status = status.child("waiting for input");
    }
    status = status.child(icon(Icon::Loader, ty::CALLOUT, t.accent)).child(format!("{elapsed}s"));
    let mut command_lines = div().flex().flex_col().flex_1().min_w_0();
    let mut span = 1;
    for line in command.lines() {
        command_lines = command_lines.child(markdown::selectable_mono(t, span, line, t.text, select));
        span += 1;
    }
    let mut head = div()
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(8.0))
        .child(icon(Icon::Terminal, ty::BODY, t.tertiary))
        .child(command_lines)
        .child(status);
    if c.focused {
        head = head.child(shortcut(t, "Esc")).child(small(t).child("Kill and leave"));
    }
    let mut screen = mono(t)
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .bg(t.well)
        .px(pt(metrics::PAD))
        .py(pt(10.0))
        .text_color(t.secondary);
    if let Some(fit) = fit {
        let fit = fit.clone();
        let inner = 2.0 * metrics::PAD;
        let measure = canvas(
            move |bounds, window, cx| fit(bounds.size.width - zoom::px_in(window, inner), window, cx),
            |_, (), _, _| {},
        );
        screen = screen.child(measure.absolute().size_full());
    }
    for (n, row) in rows.iter().enumerate() {
        let mut line =
            markdown::selectable_mono(t, span, row, t.secondary, select).flex_none().relative().whitespace_nowrap();
        if c.focused && n == cursor.0 {
            // Terminal columns count cells, not Unicode scalar values.
            let caret = div().flex_none().w(pt(metrics::DIVIDER)).h(pt(ty::CODE.line)).bg(t.accent);
            line = line.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .flex()
                    .items_center()
                    .child(mono(t).child(" ".repeat(cursor.1)))
                    .child(caret),
            );
        }
        screen = screen.child(line);
        span += 1;
    }
    super::card(t)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .border_color(if c.focused { t.focus_ring } else { t.border })
        .debug_selector(|| "pty-card".into())
        .child(head)
        .child(separator(t))
        .child(screen)
        .into_any_element()
}
