//! The TUI's keymap: mu-front's binds and `Keymap`, plus the process-wide value the configured
//! bindings are installed in and an extension trait so `BIND.hit(&event)` reads a terminal event.

use std::sync::{Arc, OnceLock};

use crossterm::event::KeyEvent;
use mu_base::config::MuKeys;
pub use mu_front::keymap::*;

use crate::term::input::key_of;

static MAP: OnceLock<Arc<Keymap>> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static TEST_MAP: std::cell::RefCell<Option<Arc<Keymap>>> = const { std::cell::RefCell::new(None) };
}

fn current() -> Arc<Keymap> {
    #[cfg(test)]
    if let Some(m) = TEST_MAP.with(|t| t.borrow().clone()) {
        return m;
    }
    MAP.get_or_init(|| Arc::new(Keymap::defaults())).clone()
}

/// Installs the configured bindings; returns warnings (an unknown action, a chord that does not
/// parse, two actions on one chord). A bad entry is skipped and keeps its default.
pub fn init(cfg: &MuKeys) -> Vec<String> {
    let (km, warnings) = Keymap::build(cfg);
    if MAP.set(Arc::new(km)).is_err() {
        let mut w = warnings;
        w.push("keys: they were read before they were configured, so the configured keys are ignored".into());
        return w;
    }
    warnings
}

pub trait BindExt {
    /// Whether `k` is one of this action's chords. A release is never a hit.
    fn hit(&self, k: &KeyEvent) -> bool;
    /// The first chord as shown to the user (`Ctrl+T`), or `unbound`.
    fn label(&self) -> String;
}

impl BindExt for Bind {
    fn hit(&self, k: &KeyEvent) -> bool {
        key_of(k).is_some_and(|k| current().hit(self, &k))
    }

    fn label(&self) -> String {
        current().label(self)
    }
}

/// Runs `f` with these bindings in place on this thread (tests only). Each entry is
/// `(context, action, chords)`.
#[cfg(test)]
pub fn with_keys<R>(entries: &[(&str, &str, &[&str])], f: impl FnOnce() -> R) -> R {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_MAP.with(|t| *t.borrow_mut() = None);
        }
    }
    TEST_MAP.with(|t| *t.borrow_mut() = Some(Arc::new(Keymap::with_overrides(entries))));
    let _reset = Reset;
    f()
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
    use mu_testutil::key_mods;

    #[test]
    fn every_default_chord_hits_as_a_press_and_a_repeat_but_not_a_release() {
        for b in all() {
            for c in Keymap::defaults().chords(b) {
                let k = c.key();
                let code = match k.code {
                    mu_front::keys::KeyCode::Char(ch) => KeyCode::Char(ch),
                    mu_front::keys::KeyCode::Enter => KeyCode::Enter,
                    mu_front::keys::KeyCode::Esc => KeyCode::Esc,
                    mu_front::keys::KeyCode::Tab => KeyCode::Tab,
                    mu_front::keys::KeyCode::BackTab => KeyCode::BackTab,
                    mu_front::keys::KeyCode::Backspace => KeyCode::Backspace,
                    mu_front::keys::KeyCode::Delete => KeyCode::Delete,
                    mu_front::keys::KeyCode::Insert => KeyCode::Insert,
                    mu_front::keys::KeyCode::Home => KeyCode::Home,
                    mu_front::keys::KeyCode::End => KeyCode::End,
                    mu_front::keys::KeyCode::PageUp => KeyCode::PageUp,
                    mu_front::keys::KeyCode::PageDown => KeyCode::PageDown,
                    mu_front::keys::KeyCode::Up => KeyCode::Up,
                    mu_front::keys::KeyCode::Down => KeyCode::Down,
                    mu_front::keys::KeyCode::Left => KeyCode::Left,
                    mu_front::keys::KeyCode::Right => KeyCode::Right,
                    mu_front::keys::KeyCode::F(n) => KeyCode::F(n),
                };
                let mut mods = KeyModifiers::NONE;
                for (m, n) in [
                    (mu_front::keys::Mods::CTRL, KeyModifiers::CONTROL),
                    (mu_front::keys::Mods::ALT, KeyModifiers::ALT),
                    (mu_front::keys::Mods::SHIFT, KeyModifiers::SHIFT),
                    (mu_front::keys::Mods::SUPER, KeyModifiers::SUPER),
                ] {
                    if k.mods.contains(m) {
                        mods |= n;
                    }
                }
                for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                    assert!(
                        b.hit(&KeyEvent::new_with_kind(code, mods, kind)),
                        "{}.{} misses {} as {kind:?}",
                        b.ctx,
                        b.name,
                        c.label()
                    );
                }
                let release = KeyEvent::new_with_kind(code, mods, KeyEventKind::Release);
                assert!(!b.hit(&release), "{}.{}: a release is not a hit", b.ctx, b.name);
            }
        }
    }

    #[test]
    fn modifiers_a_chord_cannot_name_are_ignored() {
        let meta = key_mods(KeyCode::Char('t'), KeyModifiers::CONTROL | KeyModifiers::META);
        assert!(TOGGLE_THINKING.hit(&meta));
    }

    #[test]
    fn a_rebinding_replaces_the_defaults_for_the_closure() {
        let ctrl_t = key_mods(KeyCode::Char('t'), KeyModifiers::CONTROL);
        let f5 = key_mods(KeyCode::F(5), KeyModifiers::NONE);
        assert!(TOGGLE_THINKING.hit(&ctrl_t));
        with_keys(&[("chat", "toggle_thinking", &["f5"])], || {
            assert!(!TOGGLE_THINKING.hit(&ctrl_t));
            assert!(TOGGLE_THINKING.hit(&f5));
        });
        assert!(TOGGLE_THINKING.hit(&ctrl_t), "the override ends with the closure");
    }
}
