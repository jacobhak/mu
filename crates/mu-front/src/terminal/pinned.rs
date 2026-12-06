//! The embedded terminal as the front ends rely on it: the screen and cursor it reports for what a
//! program printed, bracketed paste, which keys reach the program, and its size.

use super::*;
use tokio::sync::mpsc::UnboundedReceiver;

fn view(size: (u16, u16)) -> (Terminal, UnboundedReceiver<PtyInput>) {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (Terminal::new("x".into(), tx, size), rx)
}

fn sent(rx: &mut UnboundedReceiver<PtyInput>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Ok(m) = rx.try_recv() {
        match m {
            PtyInput::Bytes(b) => out.push(b),
            PtyInput::Kill => out.push(b"<kill>".to_vec()),
            PtyInput::Resize { cols, rows } => out.push(format!("<resize {cols}x{rows}>").into_bytes()),
        }
    }
    out
}

fn press(v: &Terminal, code: KeyCode, mods: Mods) {
    v.key(Key::new(code, mods), &Keymap::defaults());
}

fn screen(v: &Terminal) -> (Vec<String>, (usize, usize)) {
    let s = v.screen();
    (s.text_rows(), s.cursor)
}

#[test]
fn the_screen_is_the_printed_rows_up_to_the_cursor_row() {
    let (mut v, _rx) = view((20, 6));
    assert_eq!(screen(&v), (vec![String::new()], (0, 0)), "an empty screen is one blank row");
    v.feed("hello\r\nworld");
    assert_eq!(screen(&v), (vec!["hello".into(), "world".into()], (1, 5)));
    v.feed("\x1b[31m red\x1b[0m \x1b[1mbold\x1b[0m");
    assert_eq!(screen(&v), (vec!["hello".into(), "world red bold".into()], (1, 14)), "colours are not text");
    v.feed("\x1b[2J\x1b[H");
    assert_eq!(screen(&v), (vec![String::new()], (0, 0)), "cleared");
    v.feed("\x1b[4;3H");
    assert_eq!(screen(&v), (vec![String::new(); 4], (3, 2)), "rows are kept down to the cursor, blank or not");
    v.feed("\x1b[H");
    v.feed("top\r\n\r\n\r\nbottom");
    assert_eq!(screen(&v).0, ["top", "", "", "bottom"]);
}

#[test]
fn long_lines_wrap_at_the_width_and_rows_beyond_the_height_scroll() {
    let (mut v, _rx) = view((10, 3));
    v.feed("0123456789abc");
    assert_eq!(screen(&v), (vec!["0123456789".into(), "abc".into()], (1, 3)));
    v.feed("\r\none\r\ntwo");
    let (rows, cursor) = screen(&v);
    assert_eq!((rows.as_slice(), cursor), (["abc".to_string(), "one".into(), "two".into()].as_slice(), (2, 3)));
}

#[test]
fn a_paste_is_bracketed_only_when_the_program_asked_and_never_carries_an_escape() {
    let (mut v, mut rx) = view((20, 6));
    v.paste("plain");
    assert_eq!(sent(&mut rx), [b"plain".to_vec()]);
    v.feed("\x1b[?2004h");
    v.paste("a\x1b[201~b\nc");
    assert_eq!(sent(&mut rx), [b"\x1b[200~a[201~b\nc\x1b[201~".to_vec()], "the ESC that would end the paste is gone");
    v.feed("\x1b[?2004l");
    v.paste("again");
    assert_eq!(sent(&mut rx), [b"again".to_vec()]);
}

#[test]
fn arrow_keys_follow_the_programs_cursor_key_mode() {
    let (mut v, mut rx) = view((20, 6));
    press(&v, KeyCode::Up, Mods::NONE);
    v.feed("\x1b[?1h");
    press(&v, KeyCode::Up, Mods::NONE);
    v.feed("\x1b[?1l");
    press(&v, KeyCode::Up, Mods::NONE);
    assert_eq!(sent(&mut rx), [b"\x1b[A".to_vec(), b"\x1bOA".to_vec(), b"\x1b[A".to_vec()]);
}

#[test]
fn escape_kills_and_is_not_a_keystroke() {
    let (v, mut rx) = view((20, 6));
    press(&v, KeyCode::Char('a'), Mods::NONE);
    assert_eq!(sent(&mut rx), [b"a".to_vec()]);
    press(&v, KeyCode::Esc, Mods::NONE);
    assert_eq!(sent(&mut rx), [b"<kill>".to_vec()]);
}

#[test]
fn the_size_leaves_room_for_the_card_and_a_resize_is_sent_once() {
    assert_eq!(Terminal::size_for(80, 24), (76, 12));
    assert_eq!(Terminal::size_for(5, 5), (10, 4), "never below 10x4");
    assert_eq!(Terminal::size_for(300, 100), (296, 24), "never above 24 rows");
    let (mut v, mut rx) = view(Terminal::size_for(80, 24));
    v.resize(80, 24);
    assert!(sent(&mut rx).is_empty(), "the same size sends nothing");
    v.resize(100, 40);
    v.resize(100, 40);
    assert_eq!(sent(&mut rx), [b"<resize 96x24>".to_vec()]);
    v.feed(&"x".repeat(96));
    assert_eq!(screen(&v).0, ["x".repeat(96)], "the screen took the new width");
}
