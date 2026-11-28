//! The order `Composer::on_key` tries things in: an open menu, then Tab completion, then taking the
//! ghost text, then editing; and that history answers Up and Down only on the first and last row.

use super::*;
use mu_testutil::key_mods;

fn entry(name: &str) -> Entry {
    Entry {
        name: name.into(),
        desc: String::new(),
        needs_arg: false,
        args: vec![],
        arg_descs: vec![],
        paths: false,
        sub: vec![],
    }
}

fn cmds() -> Vec<Entry> {
    ["exit", "model", "rename", "thinking"].into_iter().map(entry).collect()
}

fn key(c: &mut Composer, code: KeyCode, mods: KeyModifiers) -> Action {
    c.on_key(key_mods(code, mods), false, &cmds(), &Keymap::defaults())
}

fn press(c: &mut Composer, code: KeyCode) -> Action {
    key(c, code, KeyModifiers::NONE)
}

fn with_history(text: &str) -> Composer {
    let mut c = Composer::new(None);
    c.history = vec!["old".into()];
    c.set_text(text);
    c
}

#[test]
fn up_and_down_are_history_only_on_the_first_and_last_row() {
    for (up, down) in [
        ((KeyCode::Up, KeyModifiers::NONE), (KeyCode::Down, KeyModifiers::NONE)),
        ((KeyCode::Char('p'), KeyModifiers::CONTROL), (KeyCode::Char('n'), KeyModifiers::CONTROL)),
    ] {
        let mut c = with_history("a\nb");
        assert_eq!(c.buf.row, 1);
        assert_eq!(key(&mut c, up.0, up.1), Action::Redraw);
        assert_eq!((c.text().as_str(), c.buf.row, c.browse.is_none()), ("a\nb", 0, true), "row 1 moves up a row");
        key(&mut c, up.0, up.1);
        assert_eq!(c.text(), "old", "row 0 goes into the history");
        key(&mut c, down.0, down.1);
        assert_eq!((c.text().as_str(), c.buf.row), ("a\nb", 0), "past the newest entry the draft is back");
        key(&mut c, down.0, down.1);
        assert_eq!((c.text().as_str(), c.buf.row), ("a\nb", 1), "row 0 of two moves down a row");
        key(&mut c, down.0, down.1);
        assert_eq!(c.text(), "a\nb", "the last row with nothing browsed has nowhere to go");
        assert!(c.browse.is_none());
    }
}

#[test]
fn an_open_menu_takes_the_arrows_before_the_history_does() {
    let mut c = with_history("/");
    c.refresh(&cmds());
    let n = c.menu.as_ref().expect("a menu for `/`").items.len();
    assert!(n > 1);
    press(&mut c, KeyCode::Up);
    assert_eq!((c.menu.as_ref().map(|m| m.sel), c.text().as_str()), (Some(n - 1), "/"), "Up wraps the menu");
    assert!(c.browse.is_none());
    assert_eq!(press(&mut c, KeyCode::Esc), Action::Redraw);
    assert!(c.menu.is_none());
    press(&mut c, KeyCode::Up);
    assert_eq!(c.text(), "old", "with the menu closed, Up is history again");
}

#[test]
fn a_menu_beats_the_ghost_text_for_tab_and_for_the_right_arrow() {
    let ghost_over_menu = || {
        let mut c = Composer::new(None);
        c.set_text("/mo");
        c.set_ghost("/mo", "x".into());
        c.refresh(&cmds());
        assert!(c.menu.is_some() && c.has_ghost());
        c
    };
    let mut c = ghost_over_menu();
    press(&mut c, KeyCode::Tab);
    assert_eq!(c.text(), "/model ", "Tab completes from the menu, not the ghost");
    assert!(!c.has_ghost());

    let mut c = ghost_over_menu();
    press(&mut c, KeyCode::Right);
    assert_eq!(c.text(), "/mo", "→ does not take the ghost while a menu is open");
    assert!(!c.has_ghost());
}

#[test]
fn tab_completes_before_the_ghost_is_taken_and_the_ghost_before_editing() {
    let typed = |text: &str, ghost: &str| {
        let mut c = Composer::new(None);
        c.set_text(text);
        c.set_ghost(text, ghost.into());
        c
    };
    let mut c = typed("please com", "mit");
    assert_eq!(press(&mut c, KeyCode::Tab), Action::Redraw);
    assert_eq!(c.text(), "please commit ", "Tab takes the ghost and a space");

    let mut c = typed("please com", "mit");
    press(&mut c, KeyCode::Right);
    assert_eq!(c.text(), "please commit", "→ at the end takes the ghost without a space");

    let mut c = typed("please com", "mit");
    press(&mut c, KeyCode::Home);
    assert!(!c.has_ghost(), "a key that edits or moves drops the ghost");
    press(&mut c, KeyCode::Right);
    assert_eq!(c.text(), "please com", "→ with the ghost gone is only a cursor move");

    let mut c = Composer::new(None);
    c.set_text("hello");
    assert_eq!(press(&mut c, KeyCode::Tab), Action::None, "with nothing to complete Tab does not edit");
    assert_eq!(c.text(), "hello");
}
