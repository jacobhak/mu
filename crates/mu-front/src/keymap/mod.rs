//! Customizable key bindings. Every key the UI reacts to is a [`Bind`]: a context, an action name
//! and default chords. `[keys.<context>]` in config.toml replaces an action's chords (see
//! docs/keys.md). Code asks `keymap.hit(&BIND, &key)`; it never matches a `KeyCode` for a bound action.
//!
//! A context is a screen or widget (`chat`, `editor`, `jobs`, ...); each lives in its own file
//! and declares its binds with [`binds!`]. Binds in different contexts may share a chord, since
//! only one context reads a key at a time; `chat`, `editor` and `app` all see the composer's keys,
//! so a rebinding that makes two of them collide is warned about.

use std::collections::{BTreeMap, HashMap};

use mu_base::config::MuKeys;

use crate::keys::Key;

/// One bindable action. Declared with [`binds!`], never built by hand.
#[derive(Debug, PartialEq, Eq)]
pub struct Bind {
    pub ctx: &'static str,
    pub name: &'static str,
    /// Chord syntax: `ctrl+t`, `alt+enter`, `shift+tab`, `f5`, `up`, `?` (see docs/keys.md).
    pub keys: &'static [&'static str],
}

/// Declares a context's binds as statics, plus `ALL` listing them. Syntax:
/// `NAME = "context", "action", ["chord", ...];`
macro_rules! binds {
    ($( $(#[$m:meta])* $id:ident = $ctx:literal, $name:literal, [$($k:literal),* $(,)?]; )*) => {
        $( $(#[$m])* pub static $id: $crate::keymap::Bind =
            $crate::keymap::Bind { ctx: $ctx, name: $name, keys: &[$($k),*] }; )*
        pub(super) static ALL: &[&$crate::keymap::Bind] = &[$(&$id),*];
    };
}
mod app;
mod chat;
mod chord;
mod editor;
mod jobs;
mod misc;
mod reply;
mod review;
mod select;

pub use chord::Chord;

pub use app::*;
pub use chat::*;
pub use editor::*;
pub use jobs::*;
pub use misc::*;
pub use reply::*;
pub use review::*;
pub use select::*;

/// Every declared bind, in declaration order.
pub fn all() -> impl Iterator<Item = &'static Bind> {
    [app::ALL, chat::ALL, editor::ALL, jobs::ALL, misc::ALL, reply::ALL, review::ALL, select::ALL]
        .into_iter()
        .flat_map(|l| l.iter().copied())
}

/// Resolved chords per (context, action).
#[derive(Clone)]
pub struct Keymap {
    map: HashMap<(&'static str, &'static str), Vec<Chord>>,
}

impl Keymap {
    pub fn defaults() -> Self {
        Self { map: all().map(|b| ((b.ctx, b.name), default_chords(b))).collect() }
    }

    /// The configured bindings, and warnings (an unknown action, a chord that does not parse, two
    /// actions on one chord). A bad entry is skipped and keeps its default.
    pub fn build(cfg: &MuKeys) -> (Self, Vec<String>) {
        build(cfg)
    }

    /// The chords now bound, for hints.
    pub fn chords(&self, b: &Bind) -> Vec<Chord> {
        self.map.get(&(b.ctx, b.name)).cloned().unwrap_or_else(|| default_chords(b))
    }

    /// The first chord as shown to the user (`Ctrl+T`), or `unbound`.
    pub fn label(&self, b: &Bind) -> String {
        self.chords(b).first().map_or_else(|| "unbound".to_string(), Chord::label)
    }

    /// Whether `k` is one of the action's chords.
    pub fn hit(&self, b: &Bind, k: &Key) -> bool {
        let c = Chord::of_key(k);
        match self.map.get(&(b.ctx, b.name)) {
            Some(v) => v.contains(&c),
            None => default_chords(b).contains(&c),
        }
    }

    /// The defaults with these replaced; each entry is `(context, action, chords)`. For tests: it
    /// panics on a warning.
    pub fn with_overrides(entries: &[(&str, &str, &[&str])]) -> Self {
        let mut cfg = MuKeys::default();
        for (ctx, name, chords) in entries {
            cfg.0.entry((*ctx).to_string()).or_default().insert(
                (*name).to_string(),
                mu_base::config::KeySpec::Many(chords.iter().map(|s| (*s).to_string()).collect()),
            );
        }
        let (km, warnings) = build(&cfg);
        assert!(warnings.is_empty(), "{warnings:?}");
        km
    }
}

fn default_chords(b: &Bind) -> Vec<Chord> {
    b.keys.iter().filter_map(|s| Chord::parse(s).ok()).collect()
}

fn build(cfg: &MuKeys) -> (Keymap, Vec<String>) {
    let mut km = Keymap::defaults();
    let mut warnings = Vec::new();
    let mut overridden: Vec<&'static Bind> = Vec::new();
    for (ctx, table) in &cfg.0 {
        for (name, spec) in table {
            let Some(bind) = all().find(|b| b.ctx == ctx && b.name == name) else {
                warnings.push(format!("config.toml: [keys.{ctx}] {name}: no such action; ignored"));
                continue;
            };
            let mut chords = Vec::new();
            let mut ok = true;
            for s in spec.chords() {
                if s.eq_ignore_ascii_case("none") {
                    continue;
                }
                match Chord::parse(s) {
                    Ok(c) => chords.push(c),
                    Err(e) => {
                        warnings.push(format!("config.toml: [keys.{ctx}] {name}: {e}; keeping the default"));
                        ok = false;
                    }
                }
            }
            if ok {
                km.map.insert((bind.ctx, bind.name), chords);
                overridden.push(bind);
            }
        }
    }
    warnings.extend(conflicts(&km, &overridden));
    (km, warnings)
}

/// Contexts whose binds all see the same key: the composer's.
fn group(ctx: &str) -> &str {
    match ctx {
        "app" | "chat" | "editor" => "composer",
        c => c,
    }
}

/// Binds that now share a chord with another in their group, where the user moved at least one.
fn conflicts(km: &Keymap, overridden: &[&'static Bind]) -> Vec<String> {
    let mut by_chord: BTreeMap<(String, String), Vec<&'static Bind>> = BTreeMap::new();
    for b in all() {
        for c in km.chords(b) {
            by_chord.entry((group(b.ctx).to_string(), c.label())).or_default().push(b);
        }
    }
    let mut out = Vec::new();
    for ((_, chord), binds) in by_chord {
        if binds.len() > 1 && binds.iter().any(|b| overridden.iter().any(|o| std::ptr::eq(*o, *b))) {
            let names: Vec<String> = binds.iter().map(|b| format!("{}.{}", b.ctx, b.name)).collect();
            out.push(format!("config.toml: [keys] {chord} is bound to {}; the first one wins", names.join(", ")));
        }
    }
    out
}

#[cfg(test)]
mod pinned;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{KeyCode, Mods};

    fn ctrl(c: char) -> Key {
        Key::new(KeyCode::Char(c), Mods::CTRL)
    }

    #[test]
    fn every_default_parses_and_every_bind_is_unique() {
        let mut seen = std::collections::HashSet::new();
        for b in all() {
            assert!(seen.insert((b.ctx, b.name)), "{}.{} is declared twice", b.ctx, b.name);
            for k in b.keys {
                Chord::parse(k).unwrap_or_else(|e| panic!("{}.{} default {k:?}: {e}", b.ctx, b.name));
            }
        }
    }

    #[test]
    fn every_bind_is_documented() {
        let docs = include_str!("../../../../docs/keys.md");
        for b in all() {
            assert!(docs.contains(&format!("`{}`", b.name)), "docs/keys.md does not mention {}.{}", b.ctx, b.name);
        }
    }

    #[test]
    fn a_rebinding_replaces_the_defaults() {
        let f5 = Key::plain(KeyCode::F(5));
        let defaults = Keymap::defaults();
        assert!(defaults.hit(&TOGGLE_THINKING, &ctrl('t')));
        let km = Keymap::with_overrides(&[("chat", "toggle_thinking", &["f5"])]);
        assert!(!km.hit(&TOGGLE_THINKING, &ctrl('t')));
        assert!(km.hit(&TOGGLE_THINKING, &f5));
        assert!(defaults.hit(&TOGGLE_THINKING, &ctrl('t')), "the override is another value");
    }

    #[test]
    fn bad_config_warns_and_keeps_defaults() {
        let mut cfg = MuKeys::default();
        let t = cfg.0.entry("chat".into()).or_default();
        t.insert("nope".into(), mu_base::config::KeySpec::One("ctrl+x".into()));
        t.insert("reply".into(), mu_base::config::KeySpec::One("ctrl+bogus".into()));
        t.insert("jobs".into(), mu_base::config::KeySpec::One("ctrl+a".into()));
        let (km, w) = build(&cfg);
        assert!(w.iter().any(|w| w.contains("no such action")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("ctrl+bogus") || w.contains("bogus")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("Ctrl+A")), "ctrl+a is the editor's home: {w:?}");
        assert!(km.hit(&REPLY, &ctrl('r')), "a bad chord keeps the default");
    }

    #[test]
    fn none_unbinds() {
        let km = Keymap::with_overrides(&[("chat", "toggle_expanded", &[])]);
        assert!(!km.hit(&TOGGLE_EXPANDED, &ctrl('o')));
    }
}
