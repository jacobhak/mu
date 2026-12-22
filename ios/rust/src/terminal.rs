//! The terminal of a bash call that runs on a pty: the program's screen, and the keys, pastes and resizes
//! that go back to it. Only the controller sends; everyone else reads the screen the output builds.

use std::time::Duration;

use mu_base::events::PtyInput;
use mu_base::wire::{ClientLine, MIN_WIRE, WireCommand};
use mu_front::keys::{Key, KeyCode, Mods};
use mu_front::palette::Paint;
use mu_front::terminal::{Screen, Terminal};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, timeout};

use crate::{MobileClient, MobileError, failed, wire::Action};

/// `PtyInput` has been on the wire since the first one this client speaks.
pub(crate) const PTY_WIRE: u32 = MIN_WIRE;

const DEFAULT_SIZE: (u16, u16) = (80, 24);
const COLS: (u16, u16) = (20, 300);
const ROWS: (u16, u16) = (5, 120);
/// Per call, and over any one second.
const MAX_INPUT: usize = 4 << 10;
const MAX_PASTE: usize = 16 << 10;
const BUDGET: usize = 64 << 10;
const WINDOW: Duration = Duration::from_secs(1);
/// Output past this in one chunk is dropped; the screen itself is bounded by its size.
const MAX_OUTPUT: usize = 256 << 10;
const CALL_WAIT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TerminalColor {
    /// One of the terminal's 256 slots.
    Ansi {
        index: u8,
    },
    Rgb {
        r: u8,
        g: u8,
        b: u8,
    },
}

/// Neighbouring cells drawn alike.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TerminalRun {
    pub text: String,
    pub fg: Option<TerminalColor>,
    pub bg: Option<TerminalColor>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub inverse: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TerminalRow {
    pub runs: Vec<TerminalRun>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TerminalState {
    /// The call id of the bash call that runs on this terminal.
    pub tool: String,
    pub title: String,
    /// The command waits for the keyboard.
    pub waiting: bool,
    /// Counts every change of the screen.
    pub seq: u64,
    pub cols: u16,
    pub rows: u16,
    pub cursor_row: u32,
    pub cursor_col: u32,
    pub screen: Vec<TerminalRow>,
    /// Keys, pastes and resizes reach the command.
    pub interactive: bool,
    /// Close was sent; the command is being killed.
    pub closing: bool,
    /// Why input is off, or why the terminal ended; empty while it works.
    pub status: String,
    /// The command is over and `status` says how; `terminal_dismiss` removes the view.
    pub closed: bool,
    /// Output was dropped because one chunk was too large.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TerminalKey {
    Escape,
    Tab,
    BackTab,
    Enter,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

impl TerminalKey {
    fn code(self) -> KeyCode {
        match self {
            Self::Escape => KeyCode::Esc,
            Self::Tab => KeyCode::Tab,
            Self::BackTab => KeyCode::BackTab,
            Self::Enter => KeyCode::Enter,
            Self::Backspace => KeyCode::Backspace,
            Self::Delete => KeyCode::Delete,
            Self::Up => KeyCode::Up,
            Self::Down => KeyCode::Down,
            Self::Left => KeyCode::Left,
            Self::Right => KeyCode::Right,
            Self::Home => KeyCode::Home,
            Self::End => KeyCode::End,
            Self::PageUp => KeyCode::PageUp,
            Self::PageDown => KeyCode::PageDown,
        }
    }
}

pub(crate) enum Op {
    Input(Vec<u8>),
    Paste(String),
    Key(TerminalKey),
    Ctrl(char),
    Resize { cols: u16, rows: u16 },
    Interrupt,
    Close,
    Dismiss,
}

/// What this client may do on the connection it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Live {
    Controller,
    Observer,
    Offline,
}

struct Open {
    request: u64,
    tool: String,
    title: String,
    term: Terminal,
    sink: mpsc::UnboundedSender<PtyInput>,
    keys: mpsc::UnboundedReceiver<PtyInput>,
    seq: u64,
    /// The connection that had this terminal's request is gone and the agent has not offered it again.
    stale: bool,
    /// The screen follows the output; after a connection is lost it waits for a catch-up to rebuild it.
    synced: bool,
    closing: bool,
    closed: Option<String>,
    truncated: bool,
}

impl Open {
    fn new(request: u64, tool: String, title: String, size: (u16, u16), seed: &str) -> Self {
        let (sink, keys) = mpsc::unbounded_channel();
        let mut term = Terminal::new(tool.clone(), sink.clone(), size);
        let tail: Vec<&str> = seed.lines().rev().take(size.1 as usize).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        term.feed(&tail.join("\r\n"));
        Self {
            request,
            tool,
            title,
            term,
            sink,
            keys,
            seq: 1,
            stale: false,
            synced: true,
            closing: false,
            closed: None,
            truncated: false,
        }
    }

    fn close(&mut self, reason: &str) {
        if self.closed.is_none() {
            self.closed = Some(reason.into());
            self.seq += 1;
        }
        while self.keys.try_recv().is_ok() {}
    }

    fn lines(&mut self) -> Vec<ClientLine> {
        let mut out = Vec::new();
        while let Ok(input) = self.keys.try_recv() {
            out.push(ClientLine::Command(WireCommand::PtyInput { id: self.request, input }));
        }
        out
    }
}

#[derive(Default)]
struct Budget {
    since: Option<Instant>,
    used: usize,
}

impl Budget {
    fn take(&mut self, now: Instant, bytes: usize) -> bool {
        if self.since.is_none_or(|s| now.duration_since(s) >= WINDOW) {
            self.since = Some(now);
            self.used = 0;
        }
        if self.used + bytes > BUDGET {
            return false;
        }
        self.used += bytes;
        true
    }
}

#[derive(Default)]
pub(crate) struct Pane {
    open: Option<Open>,
    size: Option<(u16, u16)>,
    budget: Budget,
}

impl Pane {
    fn size(&self) -> (u16, u16) {
        self.size.unwrap_or(DEFAULT_SIZE)
    }

    fn live_mut(&mut self, tool: &str) -> Option<&mut Open> {
        self.open.as_mut().filter(|o| o.tool == tool && o.closed.is_none())
    }

    /// The agent offers the terminal of call `tool` as request `request`; answers with the size it waits for.
    /// `seed` is the output the call's row already has, which a terminal that lost its screen starts from.
    pub(crate) fn open(&mut self, request: u64, tool: String, title: String, seed: &str) -> Vec<ClientLine> {
        let default = self.size();
        let size = match self.open.as_mut().filter(|o| o.closed.is_none()) {
            Some(o) if o.tool != tool => {
                return vec![ClientLine::Command(WireCommand::Dropped { id: request })];
            }
            Some(o) => {
                if !o.stale {
                    o.request = request;
                    return vec![size_line(request, o.term.size())];
                }
                o.term.size()
            }
            None => default,
        };
        let mut open = Open::new(request, tool, title, size, seed);
        open.seq = self.open.as_ref().map_or(1, |o| o.seq + 1);
        open.term.waiting = self.open.as_ref().is_some_and(|o| o.term.waiting);
        self.open = Some(open);
        vec![size_line(request, size)]
    }

    /// A running call on a terminal that this client was not offered: shown read only, at the default size.
    pub(crate) fn watch(&mut self, tool: &str, title: String, seed: &str) {
        if self.open.as_ref().is_some_and(|o| o.tool == tool || o.closed.is_none()) {
            return;
        }
        let seq = self.open.as_ref().map_or(1, |o| o.seq + 1);
        let mut open = Open::new(0, tool.into(), title, self.size(), seed);
        open.seq = seq;
        self.open = Some(open);
    }

    pub(crate) fn output(&mut self, tool: &str, chunk: &str) {
        let Some(o) = self.live_mut(tool).filter(|o| o.synced) else { return };
        let end = chunk.floor_char_boundary(chunk.len().min(MAX_OUTPUT));
        o.truncated |= end < chunk.len();
        o.term.feed(&chunk[..end]);
        o.seq += 1;
    }

    pub(crate) fn waiting(&mut self, tool: &str, waiting: bool) {
        if let Some(o) = self.live_mut(tool)
            && o.term.waiting != waiting
        {
            o.term.waiting = waiting;
            o.seq += 1;
        }
    }

    /// Call `tool` ended, or was skipped.
    pub(crate) fn ended(&mut self, tool: &str, reason: &str) {
        if let Some(o) = self.live_mut(tool) {
            let reason = if o.closing { "The command was closed" } else { reason };
            o.close(reason);
        }
    }

    pub(crate) fn ended_all(&mut self, reason: &str) {
        if let Some(o) = self.open.as_mut() {
            o.close(reason);
        }
    }

    /// The agent's list of requests it still waits on, outside a catch-up.
    pub(crate) fn pending(&mut self, ids: &[u64], caught_up: bool) {
        if let Some(o) =
            self.open.as_mut().filter(|o| caught_up && !o.stale && o.request != 0 && !ids.contains(&o.request))
        {
            o.close("The agent no longer holds this terminal");
        }
    }

    pub(crate) fn connection_lost(&mut self) {
        if let Some(o) = self.open.as_mut().filter(|o| o.closed.is_none()) {
            o.stale = true;
            o.synced = false;
            o.closing = false;
            while o.keys.try_recv().is_ok() {}
            o.seq += 1;
        }
    }

    /// A catch-up is complete. A terminal the agent did not offer again is over, or only readable from what the
    /// call's row holds: `call` gives whether the call runs and its output so far.
    pub(crate) fn caught_up(&mut self, call: impl Fn(&str) -> Option<(bool, String)>) {
        let Some(o) = self.open.as_mut().filter(|o| o.stale && o.closed.is_none()) else { return };
        match call(&o.tool) {
            Some((true, seed)) => {
                let mut fresh = Open::new(o.request, o.tool.clone(), o.title.clone(), o.term.size(), &seed);
                fresh.term.waiting = o.term.waiting;
                *o = Open { seq: o.seq + 1, stale: true, ..fresh };
            }
            _ => o.close("The command finished"),
        }
    }

    pub(crate) fn apply(&mut self, op: Op, live: Live) -> Result<Vec<ClientLine>, String> {
        match op {
            Op::Resize { cols, rows } => {
                let size = (cols.clamp(COLS.0, COLS.1), rows.clamp(ROWS.0, ROWS.1));
                self.size = Some(size);
                if live == Live::Controller
                    && let Some(o) = self.open.as_mut().filter(|o| o.closed.is_none() && !o.stale && !o.closing)
                {
                    o.term.set_size(size.0, size.1);
                    o.seq += 1;
                    return Ok(o.lines());
                }
                return Ok(Vec::new());
            }
            Op::Dismiss => {
                if self.open.as_ref().is_some_and(|o| o.closed.is_some()) {
                    self.open = None;
                }
                return Ok(Vec::new());
            }
            _ => {}
        }
        let o = self.open.as_mut().filter(|o| o.closed.is_none()).ok_or("There is no open terminal")?;
        match live {
            Live::Controller => {}
            Live::Observer => return Err("Another device controls this session: this terminal is read only".into()),
            Live::Offline => return Err("Not connected: input resumes when the connection returns".into()),
        }
        if o.stale {
            return Err("The agent has not handed this terminal back yet".into());
        }
        if o.closing {
            return Err("The terminal is closing".into());
        }
        let cost = match &op {
            Op::Input(bytes) if bytes.len() > MAX_INPUT => return Err("Type less at a time (4 KiB at most)".into()),
            Op::Input(bytes) => bytes.len(),
            Op::Paste(text) if text.len() > MAX_PASTE => return Err("Paste less at a time (16 KiB at most)".into()),
            Op::Paste(text) => text.len(),
            _ => 1,
        };
        if !self.budget.take(Instant::now(), cost) {
            return Err("Too much input at once: wait a moment".into());
        }
        match op {
            Op::Input(bytes) => {
                let _ = o.sink.send(PtyInput::Bytes(bytes));
            }
            Op::Paste(text) => o.term.paste(&text),
            Op::Key(key) => o.term.send(Key::plain(key.code())),
            Op::Ctrl(c) => {
                if !c.is_ascii() {
                    return Err("Ctrl takes a letter".into());
                }
                o.term.send(Key::new(KeyCode::Char(c), Mods::CTRL));
            }
            Op::Interrupt => {
                let _ = o.sink.send(PtyInput::Bytes(vec![0x03]));
            }
            Op::Close => {
                let _ = o.sink.send(PtyInput::Kill);
                o.closing = true;
                o.seq += 1;
            }
            Op::Resize { .. } | Op::Dismiss => {}
        }
        Ok(o.lines())
    }

    pub(crate) fn state(&self, live: Live) -> Option<TerminalState> {
        let o = self.open.as_ref()?;
        let interactive = live == Live::Controller && !o.stale && !o.closing && o.closed.is_none();
        let status = if let Some(reason) = &o.closed {
            reason.clone()
        } else if o.closing {
            "Closing the command".into()
        } else {
            match live {
                Live::Offline => "Not connected: input resumes when the connection returns",
                Live::Observer => "Read only: another device controls this session",
                Live::Controller if o.stale => "Waiting for the agent to hand this terminal back",
                Live::Controller => "",
            }
            .into()
        };
        let screen = o.term.screen();
        let (cols, rows) = o.term.size();
        Some(TerminalState {
            tool: o.tool.clone(),
            title: o.title.clone(),
            waiting: o.term.waiting && o.closed.is_none(),
            seq: o.seq,
            cols,
            rows,
            cursor_row: screen.cursor.0 as u32,
            cursor_col: screen.cursor.1 as u32,
            screen: runs(&screen),
            interactive,
            closing: o.closing,
            status,
            closed: o.closed.is_some(),
            truncated: o.truncated,
        })
    }
}

fn size_line(id: u64, (cols, rows): (u16, u16)) -> ClientLine {
    ClientLine::Command(WireCommand::PtySize { id, cols, rows })
}

fn color(p: Paint) -> TerminalColor {
    match p {
        Paint::Ansi(index) => TerminalColor::Ansi { index },
        Paint::Rgb(r, g, b) => TerminalColor::Rgb { r, g, b },
    }
}

fn runs(screen: &Screen) -> Vec<TerminalRow> {
    use mu_front::style::Attrs;
    screen
        .rows
        .iter()
        .map(|cells| {
            let mut runs: Vec<TerminalRun> = Vec::new();
            for c in cells {
                let (fg, bg) = (c.fg.map(color), c.bg.map(color));
                let text = if c.text.is_empty() { " " } else { c.text.as_str() };
                let same = |r: &TerminalRun| {
                    r.fg == fg
                        && r.bg == bg
                        && r.bold == c.attrs.has(Attrs::BOLD)
                        && r.dim == c.attrs.has(Attrs::DIM)
                        && r.italic == c.attrs.has(Attrs::ITALIC)
                        && r.underline == c.attrs.has(Attrs::UNDERLINE)
                        && r.inverse == c.attrs.has(Attrs::REVERSE)
                };
                match runs.last_mut().filter(|r| same(r)) {
                    Some(r) => r.text.push_str(text),
                    None => runs.push(TerminalRun {
                        text: text.into(),
                        fg,
                        bg,
                        bold: c.attrs.has(Attrs::BOLD),
                        dim: c.attrs.has(Attrs::DIM),
                        italic: c.attrs.has(Attrs::ITALIC),
                        underline: c.attrs.has(Attrs::UNDERLINE),
                        inverse: c.attrs.has(Attrs::REVERSE),
                    }),
                }
            }
            TerminalRow { runs }
        })
        .collect()
}

impl MobileClient {
    fn terminal_op(&self, op: Op) -> Result<(), MobileError> {
        let input = {
            let state = self.state.lock().unwrap();
            let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
            session.input.clone()
        };
        let (reply, result) = oneshot::channel();
        let ended = || "The session has ended".to_owned();
        let outcome: Result<(), String> = self.runtime.block_on(async {
            let run = async {
                input.send(Action::Terminal { op, reply }).await.map_err(|_| ended())?;
                result.await.map_err(|_| ended())?
            };
            timeout(CALL_WAIT, run).await.map_err(|_| "The agent did not answer".to_owned())?
        });
        outcome.map_err(failed)
    }
}

#[uniffi::export]
impl MobileClient {
    /// The terminal of a bash call on a pty, while there is one; also in every `Snapshot`.
    pub fn terminal_state(&self) -> Option<TerminalState> {
        self.snapshot().terminal
    }

    /// Typed text or other bytes, at most 4 KiB at a time. A line ends with `\r`.
    pub fn terminal_input(&self, bytes: Vec<u8>) -> Result<(), MobileError> {
        self.terminal_op(Op::Input(bytes))
    }

    pub fn terminal_paste(&self, text: String) -> Result<(), MobileError> {
        self.terminal_op(Op::Paste(text))
    }

    pub fn terminal_key(&self, key: TerminalKey) -> Result<(), MobileError> {
        self.terminal_op(Op::Key(key))
    }

    /// Ctrl with a letter or one of `@ [ \ ] ^ _`.
    pub fn terminal_ctrl(&self, key: String) -> Result<(), MobileError> {
        let mut chars = key.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => self.terminal_op(Op::Ctrl(c)),
            _ => Err(failed("Ctrl takes one key")),
        }
    }

    /// Columns 20 to 300 and rows 5 to 120; others are clamped. The size is kept for the next terminal.
    pub fn terminal_resize(&self, cols: u16, rows: u16) -> Result<(), MobileError> {
        self.terminal_op(Op::Resize { cols, rows })
    }

    /// Sends Ctrl-C to the command.
    pub fn terminal_interrupt(&self) -> Result<(), MobileError> {
        self.terminal_op(Op::Interrupt)
    }

    /// Kills the command; the terminal closes when its call ends.
    pub fn terminal_close(&self) -> Result<(), MobileError> {
        self.terminal_op(Op::Close)
    }

    /// Removes the view of a terminal that is over.
    pub fn terminal_dismiss(&self) -> Result<(), MobileError> {
        self.terminal_op(Op::Dismiss)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_limited_to_a_budget_per_window() {
        let start = Instant::now();
        let mut budget = Budget::default();
        assert!(budget.take(start, BUDGET));
        assert!(!budget.take(start + WINDOW / 2, 1), "the budget is spent for this window");
        assert!(budget.take(start + WINDOW, BUDGET), "the next window has a fresh budget");
        assert!(!budget.take(start + WINDOW, 1));
    }

    #[test]
    fn colours_and_attributes_become_runs_and_equal_neighbours_merge() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut term = Terminal::new("t".into(), tx, (20, 4));
        term.feed("ab\x1b[1;31mcd\x1b[0m e");
        let rows = runs(&term.screen());
        let texts: Vec<_> = rows[0].runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["ab", "cd", " e"]);
        assert!(rows[0].runs[1].bold);
        assert_eq!(rows[0].runs[1].fg, Some(TerminalColor::Ansi { index: 1 }));
        assert_eq!(rows[0].runs[0].fg, None);
    }
}
