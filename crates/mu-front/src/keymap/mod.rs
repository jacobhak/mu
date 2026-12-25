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
    /// Chord syntax: `ctrl+t`, `alt+enter`, `shift+tab`, `f5`, `up`, `?` (see docs/keys.md). A default that starts
    /// `macos:` or `linux:` is bound on that platform alone: a chord one platform leaves free can type a character
    /// on the other (Option+digit types `@` or `[` on many macOS layouts).
    pub keys: &'static [&'static str],
}

/// The platform a default chord's prefix names, and the chord without it.
fn platform_of(default: &str) -> (Option<&'static str>, &str) {
    for os in ["macos", "linux"] {
        if let Some(rest) = default.strip_prefix(os).and_then(|r| r.strip_prefix(':')) {
            return (Some(os), rest);
        }
    }
    (None, default)
}

/// The default chords bound on the platform `os` (`"macos"` or `"linux"`), in their order.
fn on_platform(b: &Bind, os: &'static str) -> impl Iterator<Item = &'static str> {
    b.keys.iter().filter_map(move |k| match platform_of(k) {
        (Some(p), rest) => (p == os).then_some(rest),
        (None, k) => Some(k),
    })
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
mod palette;
mod reply;
mod review;
mod select;
mod seq;
mod window;

pub use chord::Chord;
pub use seq::Seq;

pub use app::*;
pub use chat::*;
pub use editor::*;
pub use jobs::*;
pub use misc::*;
pub use palette::*;
pub use reply::*;
pub use review::*;
pub use select::*;
pub use window::*;

/// Every declared bind, in declaration order.
pub fn all() -> impl Iterator<Item = &'static Bind> {
    [
        app::ALL,
        chat::ALL,
        editor::ALL,
        jobs::ALL,
        misc::ALL,
        palette::ALL,
        reply::ALL,
        review::ALL,
        select::ALL,
        window::ALL,
    ]
    .into_iter()
    .flat_map(|l| l.iter().copied())
}

/// Resolved key sequences per (context, action).
#[derive(Clone)]
pub struct Keymap {
    map: HashMap<(&'static str, &'static str), Vec<Seq>>,
}

impl Keymap {
    pub fn defaults() -> Self {
        Self::defaults_for(std::env::consts::OS)
    }

    /// The defaults of the platform `os` (`"macos"` or `"linux"`): the desktop app on Linux can follow the macOS ones.
    pub fn defaults_for(os: &'static str) -> Self {
        Self { map: all().map(|b| ((b.ctx, b.name), default_seqs(b, os))).collect() }
    }

    /// The configured bindings, and warnings (an unknown action, a chord that does not parse, two
    /// actions on one chord). A bad entry is skipped and keeps its default.
    pub fn build(cfg: &MuKeys) -> (Self, Vec<String>) {
        build(cfg, std::env::consts::OS)
    }

    /// `build` over the defaults of the platform `os`.
    pub fn build_for(cfg: &MuKeys, os: &'static str) -> (Self, Vec<String>) {
        build(cfg, os)
    }

    /// The single chords now bound, for hints and for a UI that reads one key at a time. A sequence
    /// is not one: see `seqs`.
    pub fn chords(&self, b: &Bind) -> Vec<Chord> {
        self.seqs(b).iter().filter_map(Seq::single).collect()
    }

    /// Every sequence now bound, single chords included, for a UI that reads sequences.
    pub fn seqs(&self, b: &Bind) -> Vec<Seq> {
        self.map.get(&(b.ctx, b.name)).cloned().unwrap_or_else(|| default_seqs(b, std::env::consts::OS))
    }

    /// The first binding as shown to the user (`Ctrl+T`, `Ctrl+X O`), or `unbound`.
    pub fn label(&self, b: &Bind) -> String {
        self.seqs(b).first().map_or_else(|| "unbound".to_string(), Seq::label)
    }

    /// Whether `k` is one of the action's single chords. A sequence is never a hit of one key.
    pub fn hit(&self, b: &Bind, k: &Key) -> bool {
        let c = Chord::of_key(k);
        self.seqs(b).iter().any(|s| s.single() == Some(c))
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
        let (km, warnings) = build(&cfg, std::env::consts::OS);
        assert!(warnings.is_empty(), "{warnings:?}");
        km
    }
}

fn default_seqs(b: &Bind, os: &'static str) -> Vec<Seq> {
    on_platform(b, os).filter_map(|s| Seq::parse(s).ok()).collect()
}

fn build(cfg: &MuKeys, os: &'static str) -> (Keymap, Vec<String>) {
    let mut km = Keymap::defaults_for(os);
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
                match Seq::parse(s) {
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

/// Binds that now share a key or a sequence with another in their group, or whose sequence begins
/// with another's (pressing the shorter one would act before the longer could finish), where the user
/// moved at least one.
fn conflicts(km: &Keymap, overridden: &[&'static Bind]) -> Vec<String> {
    let moved = |b: &'static Bind| overridden.iter().any(|o| std::ptr::eq(*o, b));
    let mut by_seq: BTreeMap<(String, String), Vec<&'static Bind>> = BTreeMap::new();
    let mut in_group: BTreeMap<String, Vec<(Seq, &'static Bind)>> = BTreeMap::new();
    for b in all() {
        for s in km.seqs(b) {
            by_seq.entry((group(b.ctx).to_string(), s.label())).or_default().push(b);
            in_group.entry(group(b.ctx).to_string()).or_default().push((s, b));
        }
    }
    let mut out = Vec::new();
    for ((_, seq), binds) in by_seq {
        if binds.len() > 1 && binds.iter().any(|b| moved(b)) {
            let names: Vec<String> = binds.iter().map(|b| format!("{}.{}", b.ctx, b.name)).collect();
            out.push(format!("config.toml: [keys] {seq} is bound to {}; the first one wins", names.join(", ")));
        }
    }
    for binds in in_group.values() {
        for (short, a) in binds {
            for (long, b) in binds {
                if short != long && long.starts_with(short) && (moved(a) || moved(b)) {
                    out.push(format!(
                        "config.toml: [keys] {} ({}.{}) is also the start of {} ({}.{}); the shorter one wins",
                        short.label(),
                        a.ctx,
                        a.name,
                        long.label(),
                        b.ctx,
                        b.name
                    ));
                }
            }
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
                let (_, chord) = platform_of(k);
                Seq::parse(chord).unwrap_or_else(|e| panic!("{}.{} default {k:?}: {e}", b.ctx, b.name));
            }
        }
    }

    #[test]
    fn every_bind_is_documented() {
        let docs = include_str!("../../../../docs/keys.md");
        let mut documented = std::collections::HashSet::new();
        let mut context = "";
        let mut context_column = false;
        for line in docs.lines() {
            if line.starts_with("##") {
                context = line.split_whitespace().nth(1).unwrap();
                context_column = false;
            } else if line.starts_with("| Context |") {
                context_column = true;
            } else if let Some(row) = line.strip_prefix("| `") {
                let mut cells = row.split('|').map(str::trim);
                let ctx = if context_column { cells.next().unwrap().trim_matches('`') } else { context };
                for action in cells.next().unwrap().split(", ") {
                    documented.insert((ctx, action.trim_matches('`')));
                }
            }
        }
        for b in all() {
            assert!(documented.contains(&(b.ctx, b.name)), "docs/keys.md lacks {}.{}", b.ctx, b.name);
        }
    }

    #[test]
    fn a_rebinding_replaces_the_defaults() {
        let f6 = Key::plain(KeyCode::F(6));
        let defaults = Keymap::defaults();
        assert!(defaults.hit(&TOGGLE_THINKING, &ctrl('t')));
        let km = Keymap::with_overrides(&[("chat", "toggle_thinking", &["f6"])]);
        assert!(!km.hit(&TOGGLE_THINKING, &ctrl('t')));
        assert!(km.hit(&TOGGLE_THINKING, &f6));
        assert!(defaults.hit(&TOGGLE_THINKING, &ctrl('t')), "the override is another value");
    }

    #[test]
    fn bad_config_warns_and_keeps_defaults() {
        let mut cfg = MuKeys::default();
        let t = cfg.0.entry("chat".into()).or_default();
        t.insert("nope".into(), mu_base::config::KeySpec::One("ctrl+x".into()));
        t.insert("reply".into(), mu_base::config::KeySpec::One("ctrl+bogus".into()));
        t.insert("jobs".into(), mu_base::config::KeySpec::One("ctrl+a".into()));
        let (km, w) = Keymap::build(&cfg);
        assert!(w.iter().any(|w| w.contains("no such action")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("ctrl+bogus") || w.contains("bogus")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("Ctrl+A")), "ctrl+a is the editor's home: {w:?}");
        assert!(km.hit(&REPLY, &ctrl('r')), "a bad chord keeps the default");
    }

    #[test]
    fn a_sequence_is_bound_and_labelled_but_no_single_key_hits_it() {
        let km = Keymap::defaults();
        let seqs: Vec<String> = km.seqs(&WINDOW_FOCUS_NEXT).iter().map(Seq::label).collect();
        assert_eq!(seqs, ["Ctrl+X o"]);
        assert_eq!(km.label(&WINDOW_FOCUS_NEXT), "Ctrl+X o");
        assert!(km.chords(&WINDOW_FOCUS_NEXT).is_empty() && !km.hit(&WINDOW_FOCUS_NEXT, &ctrl('x')));
        // A bind with both a chord and a sequence keeps each.
        assert_eq!(km.seqs(&WINDOW_AGENT_PALETTE).len(), 3);
        assert_eq!(km.chords(&WINDOW_AGENT_PALETTE).len(), 2);
        assert!(km.hit(&WINDOW_AGENT_PALETTE, &Key::new(KeyCode::Char('p'), Mods::SUPER)));
        let km = Keymap::with_overrides(&[("window", "focus_next", &["ctrl+x n", "f6"])]);
        assert_eq!(km.seqs(&WINDOW_FOCUS_NEXT).len(), 2);
        assert!(km.hit(&WINDOW_FOCUS_NEXT, &Key::plain(KeyCode::F(6))));
    }

    #[test]
    fn a_sequence_that_starts_with_another_binding_is_warned_about() {
        let mut cfg = MuKeys::default();
        let t = cfg.0.entry("window".into()).or_default();
        t.insert("zoom".into(), mu_base::config::KeySpec::One("ctrl+x".into()));
        let (_, w) = Keymap::build(&cfg);
        assert!(w.iter().any(|w| w.contains("Ctrl+X") && w.contains("start of") && w.contains("window.")), "{w:?}");
        let mut cfg = MuKeys::default();
        let t = cfg.0.entry("window".into()).or_default();
        t.insert("zoom".into(), mu_base::config::KeySpec::One("ctrl+x o".into()));
        let (_, w) = Keymap::build(&cfg);
        assert!(w.iter().any(|w| w.contains("Ctrl+X o") && w.contains("window.focus_next")), "{w:?}");
    }

    #[test]
    fn the_window_defaults_clash_with_nothing_and_take_no_key_from_the_composer() {
        let km = Keymap::defaults();
        let own: Vec<&'static Bind> = all().filter(|b| matches!(b.ctx, "window" | "palette" | "reply")).collect();
        assert_eq!(conflicts(&km, &own), Vec::<String>::new());
        let composer: Vec<Chord> = all().filter(|b| group(b.ctx) == "composer").flat_map(|b| km.chords(b)).collect();
        for b in all().filter(|b| b.ctx == "window") {
            for s in km.seqs(b) {
                let first = s.chords()[0];
                assert!(!composer.contains(&first), "{}.{}: {} is the composer's", b.ctx, b.name, s.label());
            }
        }
    }

    #[test]
    fn a_platform_default_is_bound_on_its_platform_alone() {
        let km = Keymap::defaults();
        let ctrl_1 = Key::new(KeyCode::Char('1'), Mods::CTRL);
        let alt_1 = Key::new(KeyCode::Char('1'), Mods::ALT);
        let mac = cfg!(target_os = "macos");
        assert_eq!(km.hit(&WINDOW_TAB_1, &ctrl_1), mac);
        assert_eq!(km.hit(&WINDOW_TAB_1, &alt_1), !mac, "Option+digit types a character on macOS");
        assert_eq!(platform_of("linux:alt+1"), (Some("linux"), "alt+1"));
        assert_eq!(platform_of("ctrl+x t 1"), (None, "ctrl+x t 1"));
    }

    #[test]
    fn the_defaults_of_a_named_platform_are_that_platforms() {
        let ctrl_1 = Key::new(KeyCode::Char('1'), Mods::CTRL);
        let alt_1 = Key::new(KeyCode::Char('1'), Mods::ALT);
        let mac = Keymap::defaults_for("macos");
        let linux = Keymap::defaults_for("linux");
        assert!(mac.hit(&WINDOW_TAB_1, &ctrl_1) && !mac.hit(&WINDOW_TAB_1, &alt_1));
        assert!(linux.hit(&WINDOW_TAB_1, &alt_1) && !linux.hit(&WINDOW_TAB_1, &ctrl_1));
        let sup_enter = Key::new(KeyCode::Enter, Mods::SUPER);
        assert!(mac.hit(&PR_WRITE_REVIEW_TEXT, &sup_enter) && !linux.hit(&PR_WRITE_REVIEW_TEXT, &sup_enter));
        let (built, warnings) = Keymap::build_for(&MuKeys::default(), "macos");
        assert!(warnings.is_empty() && built.hit(&WINDOW_TAB_1, &ctrl_1));
        let labels: Vec<String> = mac.seqs(&WINDOW_NEW_TAB).iter().map(Seq::label).collect();
        assert!(labels.contains(&"Ctrl+Shift+T".to_string()), "the Ctrl+Shift alternative stays: {labels:?}");
    }

    #[test]
    fn none_unbinds() {
        let km = Keymap::with_overrides(&[("chat", "toggle_expanded", &[])]);
        assert!(!km.hit(&TOGGLE_EXPANDED, &ctrl('o')));
    }
}
