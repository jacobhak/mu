//! The text buffer behind every line the user types into: the composer, the ask picker's free-text
//! answer, its note and its filter. It owns the editing shortcuts, so those cannot drift apart.

use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroize;

use crate::keymap::{self as k, Keymap};
use crate::keys::{Key, KeyCode, Mods};

/// What a key did to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Not an editing key: the caller may handle it.
    Unhandled,
    Moved,
    Changed,
}

/// Lines of text with a cursor (`row`, `col` in chars) and a kill buffer that Ctrl-Y yanks.
/// `lines` is never empty.
#[derive(Clone, Debug)]
pub struct Editor {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    kill: String,
    /// Drawn as one `•` per char (a secret being typed). The text is kept as typed.
    pub masked: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Editor { lines: vec![String::new()], row: 0, col: 0, kill: String::new(), masked: false }
    }
}

impl Editor {
    /// What Ctrl-Y yanks.
    pub fn kill(&self) -> &str {
        &self.kill
    }

    pub fn set_kill(&mut self, text: &str) {
        self.kill = text.to_owned();
    }

    /// Overwrites the text and the kill buffer with zeros, then empties the editor (a secret was typed).
    pub fn wipe(&mut self) {
        for l in &mut self.lines {
            l.zeroize();
        }
        self.kill.zeroize();
        self.lines = vec![String::new()];
        self.row = 0;
        self.col = 0;
    }
}

/// CR and CRLF become LF, tabs become three spaces, other control characters are dropped.
pub fn normalize_paste(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' => out.push('\n'),
            '\t' => out.push_str("   "),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn nch(s: &str) -> usize {
    s.chars().count()
}

fn bidx(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(b, _)| b)
}

/// Char index of the grapheme boundary before `col` (0 at the start).
fn prev_boundary(s: &str, col: usize) -> usize {
    let mut at = 0;
    for (b, g) in s.grapheme_indices(true) {
        let start = s[..b].chars().count();
        let end = start + g.chars().count();
        if end >= col {
            return if start < col { start } else { at };
        }
        at = start;
    }
    at.min(col)
}

/// Char index of the grapheme boundary after `col` (the line end at most).
fn next_boundary(s: &str, col: usize) -> usize {
    for (b, g) in s.grapheme_indices(true) {
        let start = s[..b].chars().count();
        let end = start + g.chars().count();
        if end > col {
            return end;
        }
    }
    nch(s)
}

/// `col` moved back to the start of the cluster it is inside.
fn snap_boundary(s: &str, col: usize) -> usize {
    let mut last = 0;
    for (b, g) in s.grapheme_indices(true) {
        let start = s[..b].chars().count();
        if start > col {
            break;
        }
        last = start;
        if start + g.chars().count() > col {
            return start;
        }
    }
    last.min(col)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Start of the word left of `col`, not crossing line boundaries.
fn word_left_col(chars: &[char], col: usize) -> usize {
    let mut c = col;
    while c > 0 && !is_word(chars[c - 1]) {
        c -= 1;
    }
    while c > 0 && is_word(chars[c - 1]) {
        c -= 1;
    }
    c
}

fn word_right_col(chars: &[char], col: usize) -> usize {
    let n = chars.len();
    let mut c = col;
    while c < n && !is_word(chars[c]) {
        c += 1;
    }
    while c < n && is_word(chars[c]) {
        c += 1;
    }
    c
}

impl Editor {
    pub fn from_text(s: &str) -> Self {
        let lines: Vec<String> = s.split('\n').map(str::to_owned).collect();
        let row = lines.len() - 1;
        let col = nch(&lines[row]);
        Editor { lines, row, col, kill: String::new(), masked: false }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn is_blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    pub fn cur(&self) -> &str {
        &self.lines[self.row]
    }

    fn cur_mut(&mut self) -> &mut String {
        &mut self.lines[self.row]
    }

    pub fn cur_len(&self) -> usize {
        nch(self.cur())
    }

    pub fn insert_str(&mut self, s: &str) {
        for (i, part) in s.split('\n').enumerate() {
            if i > 0 {
                self.newline();
            }
            let col = self.col;
            let line = self.cur_mut();
            let b = bidx(line, col);
            line.insert_str(b, part);
            self.col += nch(part);
        }
    }

    pub fn newline(&mut self) {
        let b = bidx(self.cur(), self.col);
        let rest = self.cur_mut().split_off(b);
        self.lines.insert(self.row + 1, rest);
        self.row += 1;
        self.col = 0;
    }

    /// Removes chars `from..to` on the current line, returns them; the cursor goes to `from`.
    fn cut(&mut self, from: usize, to: usize) -> String {
        let line = self.cur_mut();
        let b0 = bidx(line, from);
        let b1 = bidx(line, to);
        let removed = line[b0..b1].to_string();
        line.replace_range(b0..b1, "");
        self.col = from;
        removed
    }

    fn backspace(&mut self) {
        if self.col > 0 {
            let from = prev_boundary(self.cur(), self.col);
            self.cut(from, self.col);
        } else if self.row > 0 {
            let cur = self.lines.remove(self.row);
            self.row -= 1;
            self.col = nch(&self.lines[self.row]);
            self.lines[self.row].push_str(&cur);
        }
    }

    fn delete(&mut self) {
        if self.col < self.cur_len() {
            let to = next_boundary(self.cur(), self.col);
            self.cut(self.col, to);
        } else if self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1);
            self.cur_mut().push_str(&next);
        }
    }

    fn kill_eol(&mut self) {
        if self.col < self.cur_len() {
            self.kill = self.cut(self.col, self.cur_len());
        } else {
            self.delete();
        }
    }

    fn kill_bol(&mut self) {
        if self.col > 0 {
            self.kill = self.cut(0, self.col);
        }
    }

    fn delete_word_back(&mut self) {
        if self.col == 0 {
            self.backspace();
        } else {
            let chars: Vec<char> = self.cur().chars().collect();
            let start = word_left_col(&chars, self.col);
            self.kill = self.cut(start, self.col);
        }
    }

    fn delete_word_fwd(&mut self) {
        if self.col >= self.cur_len() {
            self.delete();
        } else {
            let chars: Vec<char> = self.cur().chars().collect();
            let end = word_right_col(&chars, self.col);
            self.kill = self.cut(self.col, end);
        }
    }

    fn yank(&mut self) {
        let k = self.kill.clone();
        self.insert_str(&k);
    }

    fn left(&mut self) {
        if self.col > 0 {
            self.col = prev_boundary(self.cur(), self.col);
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.cur_len();
        }
    }

    fn right(&mut self) {
        if self.col < self.cur_len() {
            self.col = next_boundary(self.cur(), self.col);
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    /// Caller guarantees `row > 0`.
    fn up(&mut self) {
        self.row -= 1;
        self.col = snap_boundary(self.cur(), self.col.min(self.cur_len()));
    }

    /// Caller guarantees `row + 1 < lines.len()`.
    fn down(&mut self) {
        self.row += 1;
        self.col = snap_boundary(self.cur(), self.col.min(self.cur_len()));
    }

    fn home(&mut self) {
        self.col = 0;
    }

    fn end(&mut self) {
        self.col = self.cur_len();
    }

    fn word_left(&mut self) {
        while self.col == 0 && self.row > 0 {
            self.row -= 1;
            self.col = self.cur_len();
        }
        let chars: Vec<char> = self.cur().chars().collect();
        self.col = word_left_col(&chars, self.col);
    }

    fn word_right(&mut self) {
        while self.col == self.cur_len() && self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
        let chars: Vec<char> = self.cur().chars().collect();
        self.col = word_right_col(&chars, self.col);
    }

    fn mv(&mut self, f: fn(&mut Self)) -> Edit {
        f(self);
        Edit::Moved
    }

    fn ed(&mut self, f: fn(&mut Self)) -> Edit {
        f(self);
        Edit::Changed
    }

    /// Applies an editing key (the `editor` binds). A newline is made only when `multiline`; the
    /// submit key is never handled here, the caller submits on it. A plain character is typed.
    pub fn key(&mut self, key: &Key, multiline: bool, km: &Keymap) -> Edit {
        if multiline && km.hit(&k::NEWLINE, key) {
            return self.ed(Self::newline);
        }
        if let KeyCode::Char(c) = key.code
            && !key.mods.intersects(Mods::CTRL | Mods::ALT)
        {
            self.insert_str(&c.to_string());
            return Edit::Changed;
        }
        type Step = fn(&mut Editor);
        let last = self.row + 1 >= self.lines.len();
        let moves: [(&k::Bind, bool, Step); 8] = [
            (&k::LEFT, true, Self::left),
            (&k::RIGHT, true, Self::right),
            (&k::WORD_LEFT, true, Self::word_left),
            (&k::WORD_RIGHT, true, Self::word_right),
            (&k::HOME, true, Self::home),
            (&k::END, true, Self::end),
            (&k::UP, self.row > 0, Self::up),
            (&k::DOWN, !last, Self::down),
        ];
        if let Some((_, _, f)) = moves.iter().find(|(b, ok, _)| *ok && km.hit(b, key)) {
            return self.mv(*f);
        }
        let edits: [(&k::Bind, Step); 7] = [
            (&k::BACKSPACE, Self::backspace),
            (&k::DELETE, Self::delete),
            (&k::DELETE_WORD_BACK, Self::delete_word_back),
            (&k::DELETE_WORD_FWD, Self::delete_word_fwd),
            (&k::KILL_EOL, Self::kill_eol),
            (&k::KILL_BOL, Self::kill_bol),
            (&k::YANK, Self::yank),
        ];
        match edits.iter().find(|(b, _)| km.hit(b, key)) {
            Some((_, f)) => self.ed(*f),
            None => Edit::Unhandled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: Mods) -> Key {
        Key::new(code, mods)
    }

    fn ctrl(c: char) -> Key {
        key(KeyCode::Char(c), Mods::CTRL)
    }

    fn alt(code: KeyCode) -> Key {
        key(code, Mods::ALT)
    }

    fn plain(code: KeyCode) -> Key {
        key(code, Mods::NONE)
    }

    /// Feeds `keys` to `e` as a multi-line field.
    fn press(e: &mut Editor, keys: &[Key]) {
        let km = Keymap::defaults();
        for k in keys {
            e.key(k, true, &km);
        }
    }

    fn at(text: &str) -> Editor {
        Editor::from_text(text)
    }

    #[test]
    fn editing_moves_by_grapheme_cluster() {
        // "e" + combining acute, a family emoji (ZWJ sequence), a flag.
        let mut b = at("e\u{301}x👨‍👩‍👧🇸🇪");
        b.backspace();
        assert_eq!(b.cur(), "e\u{301}x👨‍👩‍👧");
        b.left();
        assert_eq!(b.col, 3, "left lands before the whole family emoji");
        b.left();
        assert_eq!(b.col, 2);
        b.left();
        assert_eq!(b.col, 0, "the accented e is one step");
        b.delete();
        assert_eq!(b.cur(), "x👨‍👩‍👧");
        b.end();
        b.backspace();
        assert_eq!(b.cur(), "x");
    }

    #[test]
    fn movement_keys_cover_the_composer_set() {
        let mut e = at("ab cd\nef");
        press(&mut e, &[plain(KeyCode::Left), plain(KeyCode::Left)]);
        assert_eq!((e.row, e.col), (1, 0));
        press(&mut e, &[ctrl('e')]);
        assert_eq!((e.row, e.col), (1, 2));
        press(&mut e, &[ctrl('a')]);
        assert_eq!((e.row, e.col), (1, 0));
        press(&mut e, &[ctrl('f')]);
        assert_eq!((e.row, e.col), (1, 1));
        press(&mut e, &[ctrl('b')]);
        press(&mut e, &[plain(KeyCode::Right)]);
        press(&mut e, &[plain(KeyCode::End), plain(KeyCode::Home)]);
        assert_eq!((e.row, e.col), (1, 0));
        press(&mut e, &[plain(KeyCode::Up)]);
        assert_eq!((e.row, e.col), (0, 0), "up moves between lines");
        press(&mut e, &[plain(KeyCode::Up)]);
        assert_eq!((e.row, e.col), (0, 0), "up on the first line does nothing");
        press(&mut e, &[ctrl('n')]);
        assert_eq!(e.row, 1);
    }

    #[test]
    fn word_jumps_stop_at_word_edges() {
        let mut e = at("alpha beta, gamma");
        press(&mut e, &[alt(KeyCode::Char('b'))]);
        assert_eq!(e.col, 12, "before gamma");
        press(&mut e, &[alt(KeyCode::Char('b'))]);
        assert_eq!(e.col, 6, "before beta");
        press(&mut e, &[alt(KeyCode::Char('f'))]);
        assert_eq!(e.col, 10, "after beta");
        press(&mut e, &[alt(KeyCode::Char('f'))]);
        assert_eq!(e.col, 17, "the end");
    }

    #[test]
    fn word_jumps_cross_line_breaks() {
        let mut e = at("one\ntwo");
        press(&mut e, &[alt(KeyCode::Char('b'))]);
        assert_eq!((e.row, e.col), (1, 0));
        press(&mut e, &[alt(KeyCode::Char('b'))]);
        assert_eq!((e.row, e.col), (0, 0));
        press(&mut e, &[alt(KeyCode::Char('f'))]);
        assert_eq!((e.row, e.col), (0, 3), "forward lands at the end of one");
        press(&mut e, &[alt(KeyCode::Char('f'))]);
        assert_eq!((e.row, e.col), (1, 3), "and crosses the break to the end of two");
    }

    #[test]
    fn delete_keys_and_kill_yank() {
        let mut e = at("alpha beta gamma");
        press(&mut e, &[alt(KeyCode::Backspace)]);
        assert_eq!(e.text(), "alpha beta ");
        press(&mut e, &[ctrl('w')]);
        assert_eq!(e.text(), "alpha ");
        press(&mut e, &[ctrl('y')]);
        assert_eq!(e.text(), "alpha beta ", "yank brings back the last kill");
        press(&mut e, &[ctrl('u')]);
        assert_eq!(e.text(), "", "Ctrl-U kills to the line start");
        press(&mut e, &[ctrl('y')]);
        assert_eq!(e.text(), "alpha beta ");
        let mut e = at("keep cut tail");
        press(&mut e, &[plain(KeyCode::Home), alt(KeyCode::Char('d'))]);
        assert_eq!(e.text(), " cut tail");
        press(&mut e, &[ctrl('k')]);
        assert_eq!(e.text(), "", "Ctrl-K kills to the line end");
        press(&mut e, &[ctrl('y')]);
        assert_eq!(e.text(), " cut tail");
        let mut e = at("ab");
        press(&mut e, &[plain(KeyCode::Left), plain(KeyCode::Delete)]);
        assert_eq!(e.text(), "a");
        press(&mut e, &[ctrl('h')]);
        assert_eq!(e.text(), "", "Ctrl-H after Delete removes the char before the cursor");
    }

    #[test]
    fn newlines_only_where_multi_line() {
        let km = Keymap::defaults();
        let mut e = at("a");
        assert_eq!(e.key(&alt(KeyCode::Enter), true, &km), Edit::Changed);
        assert_eq!(e.key(&key(KeyCode::Enter, Mods::SHIFT), true, &km), Edit::Changed);
        assert_eq!(e.key(&key(KeyCode::Enter, Mods::CTRL), true, &km), Edit::Changed);
        assert_eq!(e.key(&ctrl('j'), true, &km), Edit::Changed);
        assert_eq!(e.text(), "a\n\n\n\n");
        assert_eq!(e.key(&plain(KeyCode::Enter), true, &km), Edit::Unhandled, "plain Enter is the caller's");
        let mut single = at("a");
        assert_eq!(single.key(&alt(KeyCode::Enter), false, &km), Edit::Unhandled);
        assert_eq!(single.text(), "a");
    }

    #[test]
    fn paste_keeps_line_breaks_as_text() {
        let mut e = at("x");
        e.insert_str(&normalize_paste("a\r\nb\rc\td"));
        assert_eq!(e.text(), "xa\nb\nc   d");
        assert_eq!(normalize_paste("p\u{7}q"), "pq", "control characters are dropped");
    }
}
