//! The terminal model of a bash call running on a pty: the program's screen (vt100), the channel that
//! carries keys, pastes and resizes to it, and what it is waiting for. The screen is exposed as styled
//! cells and a cursor; a front end draws them and maps `Paint::Ansi` through its palette's slots.

use crate::keymap::{self, Keymap};
use crate::keys::{Key, KeyCode, Mods};
use crate::palette::Paint;
use crate::style::Attrs;
use mu_base::events::PtyInput;
use std::num::NonZeroU16;
use tokio::sync::mpsc::UnboundedSender;

pub struct Terminal {
    pub id: String,
    parser: vt100::Parser,
    input: UnboundedSender<PtyInput>,
    /// (cols, rows)
    size: (u16, u16),
    /// The command is waiting for keyboard input (a prompt, a password).
    pub waiting: bool,
}

/// One screen position: its text (empty when nothing was printed there; two columns wide for a wide
/// character, whose second column has no cell) and how it is drawn.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub fg: Option<Paint>,
    pub bg: Option<Paint>,
    pub attrs: Attrs,
}

/// The visible rows (trailing blank rows trimmed, but kept through the cursor row) and the cursor
/// `(row, col)`. A row ends after its last cell that has text or a background.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Screen {
    pub rows: Vec<Vec<Cell>>,
    pub cursor: (usize, usize),
}

impl Screen {
    /// Each row's text as the program printed it: blanks between texts are spaces, trailing ones are dropped.
    pub fn text_rows(&self) -> Vec<String> {
        self.rows.iter().map(|r| row_text(r)).collect()
    }
}

fn row_text(cells: &[Cell]) -> String {
    let end = cells.iter().rposition(|c| !c.text.is_empty()).map_or(0, |i| i + 1);
    cells[..end].iter().map(|c| if c.text.is_empty() { " " } else { c.text.as_str() }).collect()
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).expect("max(1) is non-zero")
}

fn paint(c: vt100::Color) -> Option<Paint> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(n) => Some(Paint::Ansi(n)),
        vt100::Color::Rgb(r, g, b) => Some(Paint::Rgb(r, g, b)),
    }
}

fn cell_of(c: &vt100::Cell) -> Cell {
    let mut attrs = Attrs::default();
    for (on, a) in [
        (c.bold(), Attrs::BOLD),
        (c.dim(), Attrs::DIM),
        (c.italic(), Attrs::ITALIC),
        (c.underline(), Attrs::UNDERLINE),
        (c.inverse(), Attrs::REVERSE),
    ] {
        if on {
            attrs = attrs.with(a);
        }
    }
    Cell { text: c.contents().to_string(), fg: paint(c.fgcolor()), bg: paint(c.bgcolor()), attrs }
}

impl Terminal {
    /// Card inner width, and a row count that leaves room for the rest of the UI.
    pub fn size_for(width: usize, height: usize) -> (u16, u16) {
        let cols = width.saturating_sub(4).max(10).min(u16::MAX as usize) as u16;
        let rows = height.saturating_sub(12).clamp(4, 24) as u16;
        (cols, rows)
    }

    pub fn new(id: String, input: UnboundedSender<PtyInput>, size: (u16, u16)) -> Self {
        Self { id, parser: vt100::Parser::new(nz(size.1), nz(size.0), 0), input, size, waiting: false }
    }

    pub fn feed(&mut self, s: &str) {
        self.parser.process(s.as_bytes());
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        let (cols, rows) = Self::size_for(width, height);
        self.set_size(cols, rows);
    }

    /// Resizes to exactly `cols` by `rows` and tells the command when that changes the size.
    pub fn set_size(&mut self, cols: u16, rows: u16) {
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.parser.screen_mut().set_size(nz(rows), nz(cols));
            let _ = self.input.send(PtyInput::Resize { cols, rows });
        }
    }

    /// (cols, rows)
    pub fn size(&self) -> (u16, u16) {
        self.size
    }

    pub fn row_wrapped(&self, row: usize) -> bool {
        self.parser.screen().row_wrapped(row as u16)
    }

    /// The visible screen as plain text, with newlines only between logical lines.
    pub fn screen_text(&self) -> String {
        let mut text = String::new();
        for (row, line) in self.screen().text_rows().into_iter().enumerate() {
            if row > 0 && !self.row_wrapped(row - 1) {
                text.push('\n');
            }
            text.push_str(&line);
        }
        text
    }

    pub fn screen(&self) -> Screen {
        let screen = self.parser.screen();
        let (cr, cc) = screen.cursor_position();
        let (cr, cc) = (cr as usize, cc as usize);
        let mut rows: Vec<Vec<Cell>> = (0..self.size.1)
            .map(|r| {
                let mut cells = Vec::new();
                let mut skip = false;
                for c in 0..self.size.0 {
                    if std::mem::take(&mut skip) {
                        continue;
                    }
                    let Some(cell) = screen.cell(r, c) else { break };
                    skip = cell.is_wide();
                    cells.push(cell_of(cell));
                }
                let end = cells.iter().rposition(|c| !c.text.is_empty() || c.bg.is_some()).map_or(0, |i| i + 1);
                cells.truncate(end);
                cells
            })
            .collect();
        while rows.len() > 1 && rows.len() > cr + 1 && rows.last().is_some_and(|r| row_text(r).trim().is_empty()) {
            rows.pop();
        }
        if rows.is_empty() {
            rows.push(Vec::new());
        }
        Screen { rows, cursor: (cr, cc) }
    }

    /// Esc leaves the tool: the command is killed and the view closes when its call ends. Ctrl+C never
    /// reaches the command; the front end uses it to exit.
    pub fn key(&self, k: Key, km: &Keymap) {
        if km.hit(&keymap::TERMINAL_KILL, &k) {
            let _ = self.input.send(PtyInput::Kill);
            return;
        }
        self.write(k);
    }

    /// Sends the keystroke `k` stands for; unlike `key`, no key kills the command, and Esc is a keystroke.
    pub fn send(&self, k: Key) {
        match k.code {
            KeyCode::Esc => {
                let _ = self.input.send(PtyInput::Bytes(vec![0x1b]));
            }
            _ => self.write(k),
        }
    }

    fn write(&self, k: Key) {
        if let Some(b) = encode_key(k, self.parser.screen().application_cursor()) {
            let _ = self.input.send(PtyInput::Bytes(b));
        }
    }

    pub fn paste(&self, s: &str) {
        let mut b = Vec::new();
        let bracketed = self.parser.screen().bracketed_paste();
        if bracketed {
            b.extend_from_slice(b"\x1b[200~");
        }
        // An ESC in the text could end the bracketed paste early and smuggle in keystrokes.
        b.extend_from_slice(s.replace('\x1b', "").as_bytes());
        if bracketed {
            b.extend_from_slice(b"\x1b[201~");
        }
        let _ = self.input.send(PtyInput::Bytes(b));
    }
}

/// Bytes a terminal would send for a key, following omp's `normalizeInputForPty`.
pub fn encode_key(k: Key, app_cursor: bool) -> Option<Vec<u8>> {
    let ctrl = k.mods.contains(Mods::CTRL);
    let alt = k.mods.contains(Mods::ALT);
    let mut out: Vec<u8> = Vec::new();
    let esc_if_alt = |out: &mut Vec<u8>| {
        if alt {
            out.push(0x1b);
        }
    };
    match k.code {
        KeyCode::Char(c) => {
            esc_if_alt(&mut out);
            if ctrl {
                let b = match c {
                    'a'..='z' | 'A'..='Z' => (c as u8) & 0x1f,
                    '@' | ' ' => 0,
                    '[' => 0x1b,
                    '\\' => 0x1c,
                    ']' => 0x1d,
                    '^' => 0x1e,
                    '_' => 0x1f,
                    '?' => 0x7f,
                    _ => return None,
                };
                out.push(b);
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
        KeyCode::Enter => out.push(b'\r'),
        KeyCode::Tab => out.push(b'\t'),
        KeyCode::BackTab => out.extend_from_slice(b"\x1b[Z"),
        KeyCode::Backspace => {
            esc_if_alt(&mut out);
            out.push(0x7f);
        }
        KeyCode::Up | KeyCode::Down | KeyCode::Right | KeyCode::Left => {
            let d = match k.code {
                KeyCode::Up => b'A',
                KeyCode::Down => b'B',
                KeyCode::Right => b'C',
                _ => b'D',
            };
            out.extend_from_slice(if app_cursor { b"\x1bO" } else { b"\x1b[" });
            out.push(d);
        }
        KeyCode::Home => out.extend_from_slice(if app_cursor { b"\x1bOH" } else { b"\x1b[H" }),
        KeyCode::End => out.extend_from_slice(if app_cursor { b"\x1bOF" } else { b"\x1b[F" }),
        KeyCode::PageUp => out.extend_from_slice(b"\x1b[5~"),
        KeyCode::PageDown => out.extend_from_slice(b"\x1b[6~"),
        KeyCode::Insert => out.extend_from_slice(b"\x1b[2~"),
        KeyCode::Delete => out.extend_from_slice(b"\x1b[3~"),
        KeyCode::F(n @ 1..=4) => out.extend_from_slice(&[0x1b, b'O', b'P' + (n - 1)]),
        KeyCode::F(n @ 5..=12) => {
            let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
            out.extend_from_slice(format!("\x1b[{code}~").as_bytes());
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod pinned;

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode, mods: Mods) -> Key {
        Key::new(code, mods)
    }

    #[test]
    fn the_kill_key_can_be_rebound() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let v = Terminal::new("x".into(), tx, (80, 24));
        let km = Keymap::with_overrides(&[("terminal", "kill", &["f5"])]);
        v.key(k(KeyCode::Esc, Mods::NONE), &km);
        assert!(rx.try_recv().is_err(), "Esc no longer kills, and is no keystroke");
        v.key(k(KeyCode::F(5), Mods::NONE), &km);
        assert!(matches!(rx.try_recv(), Ok(PtyInput::Kill)));
    }

    #[test]
    fn send_makes_escape_a_keystroke_and_resizing_to_a_size_tells_the_command() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut v = Terminal::new("x".into(), tx, (80, 24));
        v.send(k(KeyCode::Esc, Mods::NONE));
        assert!(matches!(rx.try_recv(), Ok(PtyInput::Bytes(b)) if b == [0x1b]));
        v.set_size(100, 40);
        assert!(matches!(rx.try_recv(), Ok(PtyInput::Resize { cols: 100, rows: 40 })));
        assert_eq!(v.size(), (100, 40));
        v.set_size(100, 40);
        assert!(rx.try_recv().is_err(), "an unchanged size says nothing");
    }

    #[test]
    fn keys() {
        let n = Mods::NONE;
        assert_eq!(encode_key(k(KeyCode::Char('c'), Mods::CTRL), false), Some(vec![3]));
        assert_eq!(encode_key(k(KeyCode::Up, n), true), Some(b"\x1bOA".to_vec()));
        assert_eq!(encode_key(k(KeyCode::Up, n), false), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key(k(KeyCode::Char('b'), Mods::ALT), false), Some(b"\x1bb".to_vec()));
        assert_eq!(encode_key(k(KeyCode::Enter, n), false), Some(b"\r".to_vec()));
        assert_eq!(encode_key(k(KeyCode::F(5), n), false), Some(b"\x1b[15~".to_vec()));
    }

    #[test]
    fn screen_text_joins_soft_wraps_and_keeps_real_newlines_and_screen_edits() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut v = Terminal::new("x".into(), tx, (5, 6));
        v.feed("ABCDEf\r\n\r\nold\rnew\r\n");
        assert_eq!(v.screen_text(), "ABCDEf\n\nnew\n");
    }

    #[test]
    fn cells_carry_colours_as_paints_and_attributes() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut v = Terminal::new("x".into(), tx, (20, 4));
        v.feed("\x1b[31mr\x1b[0m\x1b[C\x1b[1;38;2;1;2;3;48;5;9mb\x1b[0m");
        let row = &v.screen().rows[0];
        assert_eq!(row[0], Cell { text: "r".into(), fg: Some(Paint::Ansi(1)), ..Cell::default() });
        assert_eq!(row[1].text, "");
        assert_eq!(
            row[2],
            Cell { text: "b".into(), fg: Some(Paint::Rgb(1, 2, 3)), bg: Some(Paint::Ansi(9)), attrs: Attrs::BOLD }
        );
    }

    #[test]
    fn a_wide_character_takes_one_cell() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut v = Terminal::new("x".into(), tx, (20, 4));
        v.feed("日x");
        let s = v.screen();
        assert_eq!(s.rows[0].len(), 2);
        assert_eq!(s.text_rows(), ["日x"]);
        assert_eq!(s.cursor, (0, 3));
    }
}
