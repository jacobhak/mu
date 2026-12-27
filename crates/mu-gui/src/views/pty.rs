//! A live bash call's terminal as a card: the bash card's head, the command, how long it has run
//! and, while the card takes the keys, the Esc hint; under a hairline, the screen's rows with the caret on the
//! cursor's row. Keys are a later slice's; this only draws.
use super::{Icon, ViewCtx, icon, meta, mono, separator, shortcut, small};
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Window, canvas, div};
use std::rc::Rc;

/// Told the width of the card's screen as each frame lays it out: the terminal is sized to the card, not to the window.
pub type Fit = Rc<dyn Fn(Pixels, &mut Window, &mut App)>;

/// The card of a terminal running `command`: `rows` are the screen's text rows (`Screen::text_rows`) and `cursor`
/// its `(row, col)`. Focused, it takes the ring, the caret and the Esc hint.
pub fn card(
    c: &ViewCtx,
    command: &str,
    elapsed: u64,
    waiting: bool,
    rows: &[String],
    cursor: (usize, usize),
    fit: Option<&Fit>,
) -> AnyElement {
    let t = c.t;
    let mut status = meta(t).flex().flex_none().items_center().gap(pt(metrics::GRID));
    if waiting {
        status = status.child("waiting for input");
    }
    status = status.child(icon(Icon::Loader, ty::CALLOUT, t.accent)).child(format!("{elapsed}s"));
    let mut head = div()
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(8.0))
        .child(icon(Icon::Terminal, ty::BODY, t.tertiary))
        .child(press::truncated("pty-command", mono(t).flex_1().child(command.to_string()), command.to_string()))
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
        let line = div().flex_none().flex().items_center().whitespace_nowrap();
        let line = if c.focused && n == cursor.0 {
            let (before, after) = split_at_col(row, cursor.1);
            let caret = div().flex_none().w(pt(metrics::DIVIDER)).h(pt(ty::CODE.line)).bg(t.accent);
            line.child(before).child(caret).child(after)
        } else {
            line.child(if row.is_empty() { " ".to_string() } else { row.clone() })
        };
        screen = screen.child(line);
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

/// The row cut at column `col`: the text before the caret, padded to its column, and the text after it.
fn split_at_col(row: &str, col: usize) -> (String, String) {
    let mut before: String = row.chars().take(col).collect();
    let have = before.chars().count();
    before.push_str(&" ".repeat(col - have));
    (before, row.chars().skip(col).collect())
}

#[cfg(test)]
mod tests {
    use super::split_at_col;

    #[test]
    fn the_caret_splits_a_row_at_its_column_and_pads_a_short_one() {
        assert_eq!(split_at_col("abc", 1), ("a".to_string(), "bc".to_string()));
        assert_eq!(split_at_col("ab", 4), ("ab  ".to_string(), String::new()));
        assert_eq!(split_at_col("", 0), (String::new(), String::new()));
    }
}
