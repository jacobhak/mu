//! The floating request panel: a session that is not in view, opened over the layout at its
//! waiting request, with its transcript and its request docked at the foot. Also the marks that show a request waits
//! (`⚑` on a tab and a tile), and the dock while a program the window runs holds the keys (`Editing in …`).
use super::{Glyph, Icon, ViewCtx, button, dock_frame, icon, separator, shortcut, small, text, ui};
use crate::child::Mode;
use crate::keys::{self, Prim};
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use std::rc::Rc;
use std::time::Instant;

/// A press on a control the window answers: Open in Tile, Close.
pub type Press = Rc<dyn Fn(&mut Window, &mut App)>;
/// A dock button of a running program: `true` for Cancel (kills it), `false` for Done.
pub type Act = Rc<dyn Fn(bool, &mut Window, &mut App)>;

/// What the panel shows: the session's title and host, and its body (the transcript, the request's dock and the
/// composer, drawn by the window from the session's state). `on_open` and `on_close` are its header's buttons.
pub struct FloatingPanel {
    pub title: String,
    pub host: String,
    pub body: AnyElement,
    pub on_open: Option<Press>,
    pub on_close: Option<Press>,
}

/// The panel, `FLOAT_W` by `FLOAT_H`: a header (title, host, the actions), a hairline, then the body.
pub fn view(c: &ViewCtx, panel: FloatingPanel) -> AnyElement {
    let t = c.t;
    let FloatingPanel { title, host, body, on_open, on_close } = panel;
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H))
        .px(pt(metrics::PAD))
        .child(press::truncated(
            "float-title",
            div().flex_1().font_weight(ty::BODY.emphasized).child(title.clone()),
            title,
        ))
        .child(div().flex_none().text_color(t.secondary).child(host))
        .child(actions(t, on_open, on_close));
    div()
        .debug_selector(|| "floating-panel".into())
        .w(pt(metrics::FLOAT_W))
        .h(pt(metrics::FLOAT_H))
        .bg(t.window)
        .rounded(pt(metrics::concentric(metrics::RADIUS, metrics::PAD)))
        .shadow(t.overlay_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(header)
        .child(separator(t))
        .child(div().flex_1().min_h_0().overflow_hidden().child(body))
        .into_any_element()
}

/// The panel over the window: the scrim, with `panel` centred on it.
pub fn layer(t: &Theme, panel: AnyElement) -> Div {
    div().absolute().inset_0().flex().justify_center().items_center().bg(t.scrim).child(panel)
}

/// The header's actions: the `⚑ Needs You` mark, then Open in Tile (`o`) and Close (Esc).
fn actions(t: &Theme, on_open: Option<Press>, on_close: Option<Press>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(flag(t))
                .child(small(t).text_color(t.warn).child("Needs You")),
        )
        .child(action(t, "Open in Tile", "o", on_open))
        .child(action(t, "Close", "Esc", on_close))
}

/// A dialog-style action: a button with its key inside. A button with no handler draws without one.
fn action(t: &Theme, label: &'static str, keys: &str, on: Option<Press>) -> AnyElement {
    // gate: allow(raw-button) floating strip action with explicit shortcut key glyph
    let b = button(t, label, false).gap(pt(metrics::GRID)).child(shortcut(t, keys));
    match on {
        Some(f) => {
            press::pressable_fill(label, b, None, press::KeyRoute::Nav("dialog shortcut"), move |_, w, cx| f(w, cx))
                .into_any_element()
        }
        None => b.into_any_element(),
    }
}

/// The `⚑` that marks a request waiting on the user: on a tab, a tile and a session's row.
pub fn flag(t: &Theme) -> Glyph {
    icon(Icon::Flag, ty::SUBHEADLINE, t.warn)
}

/// A tab's title; while sessions in it need the user, the `⚑` and their count follow it.
#[cfg(feature = "shots")]
pub fn tab_title(t: &Theme, title: &str, waiting: usize) -> Div {
    div().flex().items_center().gap(pt(metrics::GRID)).child(title.to_string()).when(waiting > 0, |d| {
        d.child(small(t).flex().items_center().text_color(t.warn).child(flag(t)).child(waiting.to_string()))
    })
}

/// The dock while a program the window started runs: its line, then the button that ends the wait. `Visual` is
/// killed by Cancel; `Default` is completed by Done (the window cannot see the default app close); `Terminal` shows
/// its own screen, so the dock is only the line. `act` is what the buttons do.
pub fn editing(c: &ViewCtx, line: &str, mode: Mode, act: Option<Act>) -> AnyElement {
    let t = c.t;
    let (cancel, done) = (act.clone(), act);
    let (cancel_key, submit_key) = (keys::hint(&Prim::Cancel.key()), keys::hint(&Prim::Submit.key()));
    let footer = div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(pt(metrics::STACK))
        .when(mode == Mode::Visual, |d| {
            d.child(match cancel {
                Some(f) => press::pressable_fill(
                    "program-cancel",
                    // gate: allow(raw-button) lone button in Visual editing dock (only Cancel or Done shows)
                    button(t, "Cancel", false).gap(pt(metrics::GRID)).child(shortcut(t, &cancel_key)),
                    None,
                    press::KeyRoute::Nav("Esc"),
                    move |_, w, cx| f(true, w, cx),
                )
                .into_any_element(),
                None => {
                    // gate: allow(raw-button) lone button in Visual editing dock (only Cancel or Done shows)
                    button(t, "Cancel", false).gap(pt(metrics::GRID)).child(shortcut(t, &cancel_key)).into_any_element()
                }
            })
        })
        .when(mode == Mode::Default, |d| {
            d.child(match done {
                Some(f) => press::pressable_fill(
                    "program-done",
                    // gate: allow(raw-button) lone button in Default editing dock (only Cancel or Done shows)
                    button(t, "Done", c.focused)
                        .gap(pt(metrics::GRID))
                        .child(shortcut(t, &submit_key).when(c.focused, |d| d.text_color(t.on_selection))),
                    None,
                    press::KeyRoute::Nav("Enter"),
                    move |_, w, cx| f(false, w, cx),
                )
                .into_any_element(),
                // gate: allow(raw-button) lone button in Default editing dock (only Cancel or Done shows)
                None => button(t, "Done", c.focused)
                    .gap(pt(metrics::GRID))
                    .child(shortcut(t, &submit_key).when(c.focused, |d| d.text_color(t.on_selection)))
                    .into_any_element(),
            })
        });
    let head = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(icon(Icon::Loader, ty::BODY, t.accent))
        .child(press::truncated("dock-line", ui(t).flex_1().child(line.to_string()), line.to_string()));
    dock_frame(t, c.focused).child(head).child(footer).into_any_element()
}

/// A session with a request waiting on the user, and when that request came.
#[derive(Clone, Copy, Debug)]
pub struct WaitingRef<T> {
    pub session: T,
    pub since: Instant,
}

/// The position of the request that has waited longest; ties keep the earlier position. `C-x a` jumps here first.
pub fn oldest_waiting<T>(waiting: &[WaitingRef<T>]) -> Option<usize> {
    waiting.iter().enumerate().min_by_key(|(i, w)| (w.since, *i)).map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(session: u32, secs: u64) -> WaitingRef<u32> {
        WaitingRef { session, since: Instant::now() + Duration::from_secs(secs) }
    }

    #[test]
    fn the_jump_goes_to_the_request_that_waited_longest() {
        assert_eq!(oldest_waiting::<u32>(&[]), None);
        let waiting = [at(1, 30), at(2, 5), at(3, 60)];
        assert_eq!(oldest_waiting(&waiting), Some(1));
        assert_eq!(waiting[1].session, 2);
    }

    #[test]
    fn equal_times_keep_the_earlier_position() {
        let now = Instant::now();
        let waiting = [WaitingRef { session: 'a', since: now }, WaitingRef { session: 'b', since: now }];
        assert_eq!(oldest_waiting(&waiting), Some(0));
    }
}
