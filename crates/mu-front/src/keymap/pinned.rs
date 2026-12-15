//! The keymap's behaviour as the front ends rely on it: the default table, what keys a chord
//! matches, the `cmd`/`super` chord, and the warnings for colliding rebindings. The terminal's
//! half (events to keys, repeats and releases) is pinned in mu-tui.

use super::*;
use crate::golden;
use crate::keys::{KeyCode, Mods};
use mu_base::config::KeySpec;

fn cfg(entries: &[(&str, &str, &[&str])]) -> MuKeys {
    let mut cfg = MuKeys::default();
    for (ctx, name, chords) in entries {
        cfg.0
            .entry((*ctx).to_string())
            .or_default()
            .insert((*name).to_string(), KeySpec::Many(chords.iter().map(|s| (*s).to_string()).collect()));
    }
    cfg
}

/// Every platform's defaults, a platform's own with its prefix, so the table is the same wherever it is checked.
#[test]
fn the_default_table() {
    let mut out = String::new();
    for b in all() {
        let keys: Vec<String> = b
            .keys
            .iter()
            .map(|k| {
                let (os, chord) = platform_of(k);
                let label = Seq::parse(chord).map(|s| s.label()).unwrap_or_else(|e| e);
                os.map_or(label.clone(), |os| format!("{os}:{label}"))
            })
            .collect();
        out.push_str(&format!("{}.{}: {}\n", b.ctx, b.name, keys.join(", ")));
    }
    golden::check("keys-defaults.txt", &out);
}

#[test]
fn every_default_chord_matches_its_key() {
    let km = Keymap::defaults();
    for b in all() {
        let seqs = km.seqs(b);
        assert_eq!(
            seqs.len(),
            on_platform(b, std::env::consts::OS).count(),
            "{}.{}: every default parses",
            b.ctx,
            b.name
        );
        for s in seqs {
            match s.single() {
                Some(c) => assert!(km.hit(b, &c.key()), "{}.{} misses {}", b.ctx, b.name, c.label()),
                None => assert!(!km.hit(b, &s.chords()[0].key()), "{}.{}: {} is not one key", b.ctx, b.name, s.label()),
            }
        }
    }
}

#[test]
fn shift_tab_arrives_in_three_forms_and_plain_tab_is_another_key() {
    let km = Keymap::defaults();
    for (code, mods) in [(KeyCode::BackTab, Mods::NONE), (KeyCode::BackTab, Mods::SHIFT), (KeyCode::Tab, Mods::SHIFT)] {
        let k = Key::new(code, mods);
        assert!(km.hit(&CYCLE_THINKING, &k) && km.hit(&SELECT_BACK, &k), "{code:?} {mods:?}");
        assert!(!km.hit(&COMPLETE, &k));
    }
    let tab = Key::plain(KeyCode::Tab);
    assert!(km.hit(&COMPLETE, &tab) && !km.hit(&CYCLE_THINKING, &tab));
}

#[test]
fn shifted_characters_and_stray_modifiers() {
    let km = Keymap::defaults();
    for (code, mods) in
        [(KeyCode::Char('G'), Mods::NONE), (KeyCode::Char('G'), Mods::SHIFT), (KeyCode::Char('g'), Mods::SHIFT)]
    {
        assert!(km.hit(&JOBS_BOTTOM, &Key::new(code, mods)), "{code:?} {mods:?}");
    }
    assert!(!km.hit(&JOBS_TOP, &Key::new(KeyCode::Char('g'), Mods::SHIFT)));
    let ctrl_t = |m| Key::new(KeyCode::Char('t'), Mods::CTRL | m);
    assert!(km.hit(&TOGGLE_THINKING, &ctrl_t(Mods::NONE)));
    assert!(!km.hit(&TOGGLE_THINKING, &ctrl_t(Mods::SHIFT)), "Ctrl+Shift+T is not Ctrl+T");
    assert!(!km.hit(&TOGGLE_THINKING, &ctrl_t(Mods::ALT)));
}

#[test]
fn a_cmd_chord_is_the_super_modifier() {
    let (k, super_k) = (Chord::parse("cmd+k").unwrap(), Key::new(KeyCode::Char('k'), Mods::SUPER));
    assert_eq!(k, Chord::parse("super+k").unwrap());
    assert_eq!(k, Chord::parse("win+k").unwrap());
    assert_eq!(k, Chord::of_key(&super_k));
    assert_eq!(k.label(), "Super+k");
    let (km, w) = Keymap::build(&cfg(&[("chat", "queue", &["cmd+k"])]));
    assert!(w.is_empty(), "{w:?}");
    assert!(km.hit(&QUEUE, &super_k));
    assert!(!km.hit(&QUEUE, &Key::new(KeyCode::Char('k'), Mods::CTRL)));
    assert!(!km.hit(&QUEUE, &Key::new(KeyCode::Char('q'), Mods::CTRL)), "the default is replaced");
}

#[test]
fn a_rebinding_that_collides_is_warned_about_with_the_binds_in_declaration_order() {
    let warn = |entries: &[(&str, &str, &[&str])]| Keymap::build(&cfg(entries)).1;
    assert!(warn(&[]).is_empty(), "the defaults share chords across contexts without a warning");
    assert!(warn(&[("chat", "queue", &["ctrl+q"])]).is_empty(), "an unchanged chord collides with nothing");
    assert_eq!(
        warn(&[("chat", "queue", &["ctrl+a"])]),
        ["config.toml: [keys] Ctrl+A is bound to chat.queue, editor.home; the first one wins"]
    );
    assert_eq!(
        warn(&[("editor", "submit", &["tab"])]),
        ["config.toml: [keys] Tab is bound to chat.complete, editor.submit; the first one wins"],
        "select.note and jobs.switch_tab also use Tab, but they are another screen"
    );
    assert_eq!(
        warn(&[("jobs", "kill", &["j"])]),
        ["config.toml: [keys] j is bound to jobs.down, jobs.kill; the first one wins"]
    );
    assert_eq!(
        warn(&[("chat", "queue", &["up"])]),
        [
            "config.toml: [keys] Up is bound to chat.queue, chat.history_prev, chat.menu_prev, editor.up; the first one wins"
        ]
    );
    assert!(warn(&[("jobs", "close", &["ctrl+t"])]).is_empty(), "jobs and the composer never see the same key");
}
