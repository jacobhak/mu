//! The keymap's behaviour as the TUI relies on it: the default table, what events a chord matches,
//! the `cmd`/`super` chord, and the warnings for colliding rebindings. The bytes-to-event half is
//! `term/input/keys_pinned.rs`.

use super::*;
use crate::golden;
use crossterm::event::{KeyCode, KeyEventKind};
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

fn event(code: KeyCode, mods: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
    KeyEvent::new_with_kind(code, mods, kind)
}

#[test]
fn the_default_table() {
    let km = Keymap::defaults();
    let mut out = String::new();
    for b in all() {
        let chords: Vec<String> = km.chords_of(b).iter().map(Chord::label).collect();
        out.push_str(&format!("{}.{}: {}\n", b.ctx, b.name, chords.join(", ")));
    }
    golden::check("keys-defaults.txt", &out);
}

#[test]
fn every_default_chord_matches_its_press_and_its_repeat() {
    let km = Keymap::defaults();
    for b in all() {
        let chords = km.chords_of(b);
        assert_eq!(chords.len(), b.keys.len(), "{}.{}: every default parses", b.ctx, b.name);
        for c in chords {
            let e = c.event();
            for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                let k = event(e.code, e.modifiers, kind);
                assert!(km.hit(b, &k), "{}.{} misses {} as {kind:?}", b.ctx, b.name, c.label());
            }
        }
    }
}

#[test]
fn shift_tab_arrives_in_three_forms_and_plain_tab_is_another_key() {
    let km = Keymap::defaults();
    for (code, mods) in [
        (KeyCode::BackTab, KeyModifiers::NONE),
        (KeyCode::BackTab, KeyModifiers::SHIFT),
        (KeyCode::Tab, KeyModifiers::SHIFT),
    ] {
        let k = KeyEvent::new(code, mods);
        assert!(km.hit(&CYCLE_THINKING, &k) && km.hit(&SELECT_BACK, &k), "{code:?} {mods:?}");
        assert!(!km.hit(&COMPLETE, &k));
    }
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    assert!(km.hit(&COMPLETE, &tab) && !km.hit(&CYCLE_THINKING, &tab));
}

#[test]
fn shifted_characters_and_stray_modifiers() {
    let km = Keymap::defaults();
    for (code, mods) in [
        (KeyCode::Char('G'), KeyModifiers::NONE),
        (KeyCode::Char('G'), KeyModifiers::SHIFT),
        (KeyCode::Char('g'), KeyModifiers::SHIFT),
    ] {
        assert!(km.hit(&JOBS_BOTTOM, &KeyEvent::new(code, mods)), "{code:?} {mods:?}");
    }
    assert!(!km.hit(&JOBS_TOP, &KeyEvent::new(KeyCode::Char('g'), KeyModifiers::SHIFT)));
    let ctrl_t = |m| KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL | m);
    assert!(km.hit(&TOGGLE_THINKING, &ctrl_t(KeyModifiers::NONE)));
    assert!(!km.hit(&TOGGLE_THINKING, &ctrl_t(KeyModifiers::SHIFT)), "Ctrl+Shift+T is not Ctrl+T");
    assert!(!km.hit(&TOGGLE_THINKING, &ctrl_t(KeyModifiers::ALT)));
    assert!(km.hit(&TOGGLE_THINKING, &ctrl_t(KeyModifiers::META)), "modifiers a chord cannot name are ignored");
}

#[test]
fn a_cmd_chord_is_the_super_modifier() {
    let (k, super_k) = (Chord::parse("cmd+k").unwrap(), KeyEvent::new(KeyCode::Char('k'), KeyModifiers::SUPER));
    assert_eq!(k, Chord::parse("super+k").unwrap());
    assert_eq!(k, Chord::parse("win+k").unwrap());
    assert_eq!(k, Chord::of_event(&super_k));
    assert_eq!(k.label(), "Super+k");
    let (km, w) = build(&cfg(&[("chat", "queue", &["cmd+k"])]));
    assert!(w.is_empty(), "{w:?}");
    assert!(km.hit(&QUEUE, &super_k));
    assert!(!km.hit(&QUEUE, &KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL)));
    assert!(!km.hit(&QUEUE, &KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)), "the default is replaced");
}

#[test]
fn a_rebinding_that_collides_is_warned_about_with_the_binds_in_declaration_order() {
    let warn = |entries: &[(&str, &str, &[&str])]| build(&cfg(entries)).1;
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
