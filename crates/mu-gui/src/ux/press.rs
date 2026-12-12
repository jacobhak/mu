//! The one way to make an element clickable. `pressable_fill` takes the handler (an element with a pointer cursor and no
//! handler cannot be written), draws the pointer cursor and the hover fill from the theme, and `disabled` draws the
//! disabled look and takes none. `tip` is the tooltip every icon-only control and every truncated text carries.
//! The gates (`gates/`) reject `.on_click`, `.on_mouse_down`, `.cursor_pointer` and `.hover` anywhere else.

use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, ElementId, Hsla, InteractiveText, MouseButton, MouseDownEvent, MouseUpEvent, SharedString,
    Stateful, StyledText, Window,
};
use std::ops::Range;
use std::sync::Arc;

/// How a clickable control is reached from the keyboard: every `pressable_fill` and `pressable_down` requires one.
#[derive(Clone, Copy, Debug)]
pub enum KeyRoute {
    /// A keymap binding (`&mu_front::keymap::...`).
    Bind(&'static mu_front::keymap::Bind),
    /// Keyboard navigation inside a list, menu, dock, cursor mode, or settings window.
    Nav(&'static str),
    /// A slash command or palette action.
    Command(&'static str),
}

impl KeyRoute {
    fn assert_valid(self) {
        match self {
            KeyRoute::Bind(b) => debug_assert!(!b.name.is_empty(), "empty keymap bind"),
            KeyRoute::Nav(how) => debug_assert!(!how.is_empty(), "empty keyboard nav description"),
            KeyRoute::Command(cmd) => debug_assert!(cmd.starts_with('/'), "command must start with '/': {cmd}"),
        }
    }
}

/// `el` as a control: the pointer cursor, `hover` under the pointer if any, `key` naming its keyboard equivalent,
/// and `on_press` on a click.
pub fn pressable_fill(
    id: impl Into<ElementId>,
    el: Div,
    hover: Option<Hsla>,
    key: KeyRoute,
    on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    key.assert_valid();
    el.id(id).cursor_pointer().when_some(hover, |d, c| d.hover(move |s| s.bg(c))).on_click(on_press)
}

/// `el` as a link drawn in running text: the pointer cursor, an underline under the pointer, `key` naming its keyboard
/// equivalent, and `on_press` on a click. It has no fill, so it sits in a line of text like a word.
pub fn pressable_link(
    id: impl Into<ElementId>,
    el: Div,
    key: KeyRoute,
    on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    key.assert_valid();
    el.id(id).cursor_pointer().hover(|s| s.underline()).on_click(on_press)
}

/// A control that acts when the left button goes down: the pointer cursor, `hover` under the pointer if any, `key`
/// naming its keyboard equivalent, and `on_down`.
pub fn pressable_down<E: InteractiveElement + Styled>(
    el: E,
    hover: Option<Hsla>,
    key: KeyRoute,
    on_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> E {
    key.assert_valid();
    let el = el.cursor_pointer();
    let el = match hover {
        Some(c) => el.hover(move |s| s.bg(c)),
        None => el,
    };
    el.on_mouse_down(MouseButton::Left, on_down)
}

/// A surface (not a control) that reacts to the left button going down: it takes focus, dismisses, or starts a drag.
pub fn surface_down<E: InteractiveElement>(
    el: E,
    on_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> E {
    el.on_mouse_down(MouseButton::Left, on_down)
}

/// `surface_down` for the left button coming up.
pub fn surface_up<E: InteractiveElement>(el: E, on_up: impl Fn(&MouseUpEvent, &mut Window, &mut App) + 'static) -> E {
    el.on_mouse_up(MouseButton::Left, on_up)
}

/// A right press (the context menu).
pub fn secondary_down<E: InteractiveElement>(
    el: E,
    on_down: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> E {
    el.on_mouse_down(MouseButton::Right, on_down)
}

/// `el` keeps the left press from reaching what is behind it (a control in a pressable row, a popover on a scrim).
pub fn swallow_down<E: InteractiveElement>(el: E) -> E {
    el.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// `text` with `ranges` as links: a click on range `i` calls `on_link(i)`.
pub fn link_text(
    id: impl Into<ElementId>,
    text: StyledText,
    ranges: Vec<Range<usize>>,
    on_link: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> InteractiveText {
    InteractiveText::new(id, text).on_click(ranges, on_link)
}

/// `el` as a control that cannot be used now: tertiary text, no pointer, no hover, no handler. Pair it with `tip`
/// to say why.
pub fn disabled(t: &Theme, id: impl Into<ElementId>, el: Div) -> Stateful<Div> {
    el.id(id).text_color(t.tertiary)
}

/// A tooltip on `el`.
pub fn tip<E: StatefulInteractiveElement>(el: E, text: impl Into<SharedString>) -> E {
    let text: SharedString = text.into();
    #[cfg(test)]
    tests::TIPS.with(|t| t.borrow_mut().push(text.to_string()));
    el.tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx))
}

/// `el` cut to one line at the width its parent gives it, with `full` as its tooltip and `min_w_0` so it cannot push
/// its siblings out. The only way to truncate text.
pub fn truncated(id: impl Into<ElementId>, el: Div, full: impl Into<SharedString>) -> Stateful<Div> {
    // gate: allow(truncate-needs-full-text) tooltip carries the full text
    tip(el.id(id).min_w_0().truncate(), full)
}

/// `parent`'s child `name`: ids compose, they are not computed (`(base + i, ..)` collides).
pub fn child_id(parent: impl Into<ElementId>, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(Arc::new(parent.into()), name.into())
}

/// The `i`th of a list named `name`.
pub fn item_id(name: &'static str, i: usize) -> ElementId {
    ElementId::named_usize(name, i)
}

/// The `j`th element of the `i`th of a list named `name` (rows of rows).
pub fn item_id2(name: &'static str, i: usize, j: usize) -> ElementId {
    child_id(item_id(name, i), j.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;

    thread_local! {
        pub(crate) static TIPS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    /// The tooltip texts set while `build` runs.
    pub(crate) fn tips_of(build: impl FnOnce()) -> Vec<String> {
        TIPS.with(|t| t.borrow_mut().clear());
        build();
        TIPS.with(|t| t.take())
    }

    #[test]
    fn composed_ids_differ_where_arithmetic_would_collide() {
        assert_ne!(item_id2("cell", 1, 20), item_id2("cell", 12, 0));
        assert_ne!(item_id("a", 1), item_id("b", 1));
        assert_eq!(child_id("row", "x"), child_id("row", "x"));
    }

    #[test]
    fn ids_are_unique_for_a_thousand_items_in_a_block() {
        let ids: HashSet<ElementId> =
            (0..3).flat_map(|block| (0..1000).map(move |i| item_id2("thumb", block, i))).collect();
        assert_eq!(ids.len(), 3000);
        let folded: HashSet<ElementId> = (0..1000).map(|b| item_id("fold", b)).collect();
        assert_eq!(folded.len(), 1000);
    }
}
