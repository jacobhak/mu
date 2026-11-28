//! The TUI's view of mu-front's keymap: its binds and `Keymap`, and `hit_event` to ask one about a
//! terminal event. `App` owns the value; key handlers and hint builders take `&Keymap`.

use crossterm::event::KeyEvent;
pub use mu_front::keymap::*;

use crate::term::input::key_of;

pub trait KeymapExt {
    /// Whether `k` is one of `b`'s chords. A release is never a hit.
    fn hit_event(&self, b: &Bind, k: &KeyEvent) -> bool;
}

impl KeymapExt for Keymap {
    fn hit_event(&self, b: &Bind, k: &KeyEvent) -> bool {
        key_of(k).is_some_and(|k| self.hit(b, &k))
    }
}

/// Every bind (`context.action`) with a default chord that `k` matches, whatever its kind: the
/// byte-level pin lists releases too.
#[cfg(test)]
pub(crate) fn default_hits(k: &KeyEvent) -> Vec<String> {
    let km = Keymap::defaults();
    let Some(key) = key_of(&KeyEvent::new(k.code, k.modifiers)) else { return Vec::new() };
    all().filter(|b| km.hit(b, &key)).map(|b| format!("{}.{}", b.ctx, b.name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    use mu_front::keys::{KeyCode as FrontCode, Mods};
    use mu_testutil::key_mods;

    fn event_of(k: mu_front::keys::Key, kind: KeyEventKind) -> KeyEvent {
        let code = match k.code {
            FrontCode::Char(c) => KeyCode::Char(c),
            FrontCode::Enter => KeyCode::Enter,
            FrontCode::Esc => KeyCode::Esc,
            FrontCode::Tab => KeyCode::Tab,
            FrontCode::BackTab => KeyCode::BackTab,
            FrontCode::Backspace => KeyCode::Backspace,
            FrontCode::Delete => KeyCode::Delete,
            FrontCode::Insert => KeyCode::Insert,
            FrontCode::Home => KeyCode::Home,
            FrontCode::End => KeyCode::End,
            FrontCode::PageUp => KeyCode::PageUp,
            FrontCode::PageDown => KeyCode::PageDown,
            FrontCode::Up => KeyCode::Up,
            FrontCode::Down => KeyCode::Down,
            FrontCode::Left => KeyCode::Left,
            FrontCode::Right => KeyCode::Right,
            FrontCode::F(n) => KeyCode::F(n),
        };
        let mut mods = KeyModifiers::NONE;
        for (m, n) in [
            (Mods::CTRL, KeyModifiers::CONTROL),
            (Mods::ALT, KeyModifiers::ALT),
            (Mods::SHIFT, KeyModifiers::SHIFT),
            (Mods::SUPER, KeyModifiers::SUPER),
        ] {
            if k.mods.contains(m) {
                mods |= n;
            }
        }
        KeyEvent::new_with_kind(code, mods, kind)
    }

    #[test]
    fn every_default_chord_hits_as_a_press_and_a_repeat_but_not_a_release() {
        let km = Keymap::defaults();
        for b in all() {
            for c in km.chords(b) {
                for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                    assert!(
                        km.hit_event(b, &event_of(c.key(), kind)),
                        "{}.{} misses {} as {kind:?}",
                        b.ctx,
                        b.name,
                        c.label()
                    );
                }
                let release = event_of(c.key(), KeyEventKind::Release);
                assert!(!km.hit_event(b, &release), "{}.{}: a release is not a hit", b.ctx, b.name);
            }
        }
    }

    #[test]
    fn modifiers_a_chord_cannot_name_are_ignored() {
        let meta = key_mods(KeyCode::Char('t'), KeyModifiers::CONTROL | KeyModifiers::META);
        assert!(Keymap::defaults().hit_event(&TOGGLE_THINKING, &meta));
    }
}
