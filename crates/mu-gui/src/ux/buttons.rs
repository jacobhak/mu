//! A row of push buttons with one active at a time. The active button takes the accent fill (in a focused surface);
//! Tab, Shift+Tab and (outside a text field) the arrows move it, Return (and Space outside a text field) presses it,
//! Esc cancels. A row of buttons is drawn only by `row`: the gate `raw-button` rejects `views::button` elsewhere.

use super::press::{KeyRoute, pressable_fill};
use crate::keys::{self, Prim};
use crate::theme::{Theme, metrics};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, Window, div};
use mu_front::keys::Key;
use std::rc::Rc;

/// Which button of a row is active. The default is the last one (the primary).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonFocus {
    at: Option<usize>,
}

/// What a key did to a row of buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKey {
    /// The active button changed.
    Moved,
    /// The button at this index is pressed.
    Activate(usize),
    /// Esc: the way out.
    Cancel,
}

impl ButtonFocus {
    pub fn at(index: usize) -> Self {
        Self { at: Some(index) }
    }

    /// The active button of a row of `count`, `None` for an empty row.
    pub fn active(self, count: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        Some(self.at.map_or(last, |i| i.min(last)))
    }

    /// Moves the active button by `delta`, wrapping. A row of one button has nowhere to go.
    pub fn step(&mut self, delta: isize, count: usize) -> bool {
        let Some(cur) = self.active(count).filter(|_| count > 1) else { return false };
        let next = (cur as isize + delta).rem_euclid(count as isize);
        self.at = Some(next as usize);
        true
    }

    /// Back to the default: the last button.
    pub fn reset(&mut self) {
        self.at = None;
    }

    /// What `key` does to a row of `count` buttons. `typing`: a text field has the keys, so the arrows and Space
    /// are its own.
    pub fn key(&mut self, key: &Key, count: usize, typing: bool) -> Option<ButtonKey> {
        let moved = |ok: bool| ok.then_some(ButtonKey::Moved);
        if keys::is(key, Prim::Tab) || (!typing && keys::is(key, Prim::Right)) {
            moved(self.step(1, count))
        } else if keys::is_back_tab(key) || (!typing && keys::is(key, Prim::Left)) {
            moved(self.step(-1, count))
        } else if (!typing && keys::is(key, Prim::Space)) || keys::is(key, Prim::Submit) {
            self.active(count).map(ButtonKey::Activate)
        } else if keys::is(key, Prim::Cancel) {
            Some(ButtonKey::Cancel)
        } else {
            None
        }
    }
}

/// One button of a row: its label, what pressing it means, the id and test selector of its element, and how the
/// keyboard reaches it.
pub struct ButtonItem<A> {
    pub label: SharedString,
    pub action: A,
    pub id: (&'static str, usize),
    pub selector: Option<String>,
    pub key: KeyRoute,
}

/// What a click on a button calls; a row drawn with none is not clickable (a scene).
pub type OnPress<A> = Rc<dyn Fn(A, &mut Window, &mut App)>;

/// A push button in a mixed list whose cursor is owned by the list, not by `ButtonFocus`.
pub fn list_control(
    t: &Theme,
    label: &'static str,
    primary: bool,
    decorate: impl FnOnce(Div) -> Div,
    press: impl FnOnce(Div) -> AnyElement,
) -> AnyElement {
    press(decorate(crate::views::button(t, label, primary)))
}

/// The buttons, trailing. In a focused surface the active one is the accent-filled button; in an unfocused one all
/// are plain, as macOS draws the default button of an inactive window.
pub fn row<A: Clone + 'static>(
    t: &Theme,
    focused: bool,
    focus: ButtonFocus,
    items: Vec<ButtonItem<A>>,
    on_press: Option<&OnPress<A>>,
) -> Div {
    let active = focus.active(items.len());
    div().flex().flex_none().justify_end().gap(pt(metrics::STACK)).children(items.into_iter().enumerate().map(
        |(i, item)| {
            let b = crate::views::button(t, item.label, focused && active == Some(i));
            let Some(on_press) = on_press else { return b.into_any_element() };
            let on_press = on_press.clone();
            let action = item.action;
            let selector = item.selector;
            pressable_fill(item.id, b, None, item.key, move |_, window, cx| on_press(action.clone(), window, cx))
                .when_some(selector, |d, s| d.debug_selector(move || s.clone()))
                .into_any_element()
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::keys::{KeyCode, Mods};

    fn key(code: KeyCode) -> Key {
        Key::plain(code)
    }

    #[test]
    fn the_last_button_is_active_by_default() {
        let f = ButtonFocus::default();
        assert_eq!(f.active(0), None);
        assert_eq!(f.active(1), Some(0));
        assert_eq!(f.active(3), Some(2));
        assert_eq!(ButtonFocus::at(7).active(3), Some(2), "an index past the end clamps");
        assert_eq!(ButtonFocus::at(0).active(3), Some(0));
    }

    #[test]
    fn stepping_wraps_and_a_single_button_stays() {
        let mut f = ButtonFocus::default();
        assert!(!f.step(1, 0));
        assert!(!f.step(1, 1));
        assert_eq!(f, ButtonFocus::default());
        assert!(f.step(1, 3));
        assert_eq!(f.active(3), Some(0));
        assert!(f.step(-1, 3));
        assert_eq!(f.active(3), Some(2));
        assert!(f.step(-1, 2));
        assert_eq!(f.active(2), Some(0));
        f.reset();
        assert_eq!(f.active(2), Some(1));
    }

    #[test]
    fn tab_and_shift_tab_move_in_text_fields_too() {
        for typing in [false, true] {
            let mut f = ButtonFocus::default();
            assert_eq!(f.key(&key(KeyCode::Tab), 2, typing), Some(ButtonKey::Moved));
            assert_eq!(f.active(2), Some(0));
            assert_eq!(f.key(&Key::new(KeyCode::Tab, Mods::SHIFT), 2, typing), Some(ButtonKey::Moved));
            assert_eq!(f.active(2), Some(1));
            assert_eq!(f.key(&key(KeyCode::BackTab), 2, typing), Some(ButtonKey::Moved));
            assert_eq!(f.active(2), Some(0));
            assert_eq!(f.key(&key(KeyCode::Tab), 1, typing), None, "one button has nowhere to go");
        }
    }

    #[test]
    fn arrows_and_space_belong_to_a_text_field_while_typing() {
        let mut f = ButtonFocus::default();
        assert_eq!(f.key(&key(KeyCode::Left), 2, false), Some(ButtonKey::Moved));
        assert_eq!(f.active(2), Some(0));
        assert_eq!(f.key(&key(KeyCode::Right), 2, false), Some(ButtonKey::Moved));
        assert_eq!(f.active(2), Some(1));
        assert_eq!(f.key(&key(KeyCode::Char(' ')), 2, false), Some(ButtonKey::Activate(1)));
        assert_eq!(f.key(&key(KeyCode::Left), 2, true), None);
        assert_eq!(f.key(&key(KeyCode::Right), 2, true), None);
        assert_eq!(f.key(&key(KeyCode::Char(' ')), 2, true), None);
        assert_eq!(f.active(2), Some(1));
    }

    #[test]
    fn return_presses_the_active_button_and_esc_cancels() {
        let mut f = ButtonFocus::default();
        for typing in [false, true] {
            assert_eq!(f.key(&key(KeyCode::Enter), 2, typing), Some(ButtonKey::Activate(1)));
            assert_eq!(f.key(&key(KeyCode::Esc), 2, typing), Some(ButtonKey::Cancel));
        }
        f.step(1, 2);
        assert_eq!(f.key(&key(KeyCode::Enter), 2, false), Some(ButtonKey::Activate(0)));
        assert_eq!(f.key(&key(KeyCode::Enter), 0, false), None);
        assert_eq!(f.key(&key(KeyCode::Char('x')), 2, false), None);
    }
}
