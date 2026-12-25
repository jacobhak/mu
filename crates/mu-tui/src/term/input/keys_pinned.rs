//! What the terminal's bytes become: the event the parser yields and the default binds it matches,
//! pinned in `golden/key-bytes.txt`. Covers legacy bytes, modifyOtherKeys, kitty `CSI u` (with
//! repeat and release events) and a `cmd` chord. The table of binds itself is `keymap/pinned.rs`.

use super::*;
use crate::golden;

fn describe(bytes: &[u8]) -> Vec<String> {
    let mut p = Parser::default();
    let mut inputs = p.feed(bytes);
    inputs.extend(p.flush_pending());
    let rows: Vec<String> = inputs
        .iter()
        .map(|i| match i {
            Input::Term(Event::Key(k)) => {
                let hits = crate::keymap::default_hits(k);
                let hits = if hits.is_empty() { "-".to_string() } else { hits.join(" ") };
                format!("{:?} {:?} {:?} => {hits}", k.code, k.modifiers, k.kind)
            }
            Input::Term(Event::Paste(t)) => format!("paste {t:?}"),
            Input::Term(other) => format!("{other:?}"),
            Input::Reply(_) | Input::PasteText(_) | Input::PasteImage(_) | Input::Status(_) => "other".into(),
        })
        .collect();
    if rows.is_empty() { vec!["(nothing)".into()] } else { rows }
}

#[test]
fn bytes_to_events_to_default_binds() {
    let cases: &[&[u8]] = &[
        b"a",
        b"G",
        b"\x01",
        b"\x03",
        b"\x07",
        b"\x08",
        b"\x0a",
        b"\r",
        b"\t",
        b"\x14",
        b"\x1b",
        b"\x7f",
        b"\x1b[Z",
        b"\x1b[9;2u",
        b"\x1b[A",
        b"\x1b[B",
        b"\x1b[C",
        b"\x1b[D",
        b"\x1b[1;2A",
        b"\x1b[1;3A",
        b"\x1b[1;3B",
        b"\x1b[H",
        b"\x1b[F",
        b"\x1b[1;2H",
        b"\x1b[3~",
        b"\x1b[15~",
        b"\x1b[5~",
        b"\x1b[6~",
        b"\x1b[5;2~",
        b"\x1bb",
        b"\x1bf",
        b"\x1br",
        b"\x1bm",
        b"\x1bj",
        b"\x1bk",
        b"\x1b\r",
        b"\x1b\x7f",
        b"\x1b]x",
        b"\x1b]",
        b"\x1b[91;7u",
        b"\x1b[93;7u",
        b"\x1b[13;2u",
        b"\x1b[13;5u",
        b"\x1b[27;5;13~",
        b"\x1b[27;2;13~",
        b"\x1b[27;3;13~",
        b"\x1b[107;9u",
        b"\x1b[107;5u",
        b"\x1b[97;1:2u",
        b"\x1b[97;5:2u",
        b"\x1b[97;5:3u",
        b"\x1b[1;5:2A",
    ];
    let mut out = String::new();
    for c in cases {
        let shown = c.escape_ascii().to_string();
        for (i, row) in describe(c).iter().enumerate() {
            out.push_str(&format!("{:<20}{row}\n", if i == 0 { shown.as_str() } else { "" }));
        }
    }
    golden::check("key-bytes.txt", &out);
}
