//! Terminal input: raw reads from the controlling tty, parsed into crossterm events, bracketed pastes
//! and kitty OSC 5522 clipboard-paste events. crossterm's own parser cannot read OSC input.

use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use crossterm::event::{Event, KeyEvent};
use mu_front::keys::{Key, KeyCode, Mods};
use tokio::io::unix::AsyncFd;
use tokio::signal::unix::{Signal, SignalKind, signal};

use crate::term::term;
use mu_base::image;
use mu_base::message::Image;

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
/// An unterminated escape sequence or paste this large is garbage; drop it.
const MAX_PENDING: usize = 16 * 1024 * 1024;

pub enum Input {
    /// A terminal control sequence the parser wants sent back (e.g. a clipboard request); the
    /// app writes it, so this module never touches the terminal's output.
    Reply(String),
    Term(Event),
    PasteText(String),
    PasteImage(Image),
    Status(String),
}

/// The neutral key for a terminal key event; the one place that conversion happens. A repeat is a
/// press and a release is no key. Keys no binding can name (bare modifiers, media keys) are `None`.
pub fn key_of(e: &KeyEvent) -> Option<Key> {
    use crossterm::event::{KeyCode as C, KeyEventKind, KeyModifiers as M};
    if e.kind == KeyEventKind::Release {
        return None;
    }
    let code = match e.code {
        C::Char(c) => KeyCode::Char(c),
        C::Enter => KeyCode::Enter,
        C::Esc => KeyCode::Esc,
        C::Tab => KeyCode::Tab,
        C::BackTab => KeyCode::BackTab,
        C::Backspace => KeyCode::Backspace,
        C::Delete => KeyCode::Delete,
        C::Insert => KeyCode::Insert,
        C::Home => KeyCode::Home,
        C::End => KeyCode::End,
        C::PageUp => KeyCode::PageUp,
        C::PageDown => KeyCode::PageDown,
        C::Up => KeyCode::Up,
        C::Down => KeyCode::Down,
        C::Left => KeyCode::Left,
        C::Right => KeyCode::Right,
        C::F(n @ 1..=24) => KeyCode::F(n),
        _ => return None,
    };
    let mut mods = Mods::NONE;
    for (m, n) in [(M::CONTROL, Mods::CTRL), (M::ALT, Mods::ALT), (M::SHIFT, Mods::SHIFT), (M::SUPER, Mods::SUPER)] {
        if e.modifiers.contains(m) {
            mods |= n;
        }
    }
    Some(Key::new(code, mods))
}

pub struct Reader {
    src: Source,
    parser: Parser,
    winch: Signal,
    queue: VecDeque<Input>,
    /// Read buffer, kept across reads instead of allocating 64 KB per call.
    buf: Vec<u8>,
    /// The terminal ended; `next` returns `None` once the queued inputs are drained.
    closed: bool,
}

/// How readiness of the tty is learned. epoll (Linux) lets tokio watch the fd; kqueue (macOS) cannot register
/// `/dev/tty` (EINVAL), so there a helper thread waits in select(2) and the reader drains on its signal.
enum Source {
    Async(AsyncFd<OwnedFd>),
    Select { fd: OwnedFd, ready: tokio::sync::mpsc::UnboundedReceiver<()>, ack: std::sync::mpsc::Sender<()> },
}

/// Blocks in select(2) until `fd` is readable, tells the reader, and waits for it to drain before selecting
/// again. It never reads, so keystrokes meant for a child process (editor, `mu take`) are not stolen.
fn select_thread(fd: RawFd, ready: tokio::sync::mpsc::UnboundedSender<()>, ack: std::sync::mpsc::Receiver<()>) {
    loop {
        // SAFETY: `set` is zeroed and initialised by FD_ZERO/FD_SET; `fd` is below FD_SETSIZE for a freshly opened tty.
        let r = unsafe {
            let mut set: libc::fd_set = std::mem::zeroed();
            libc::FD_ZERO(&mut set);
            libc::FD_SET(fd, &mut set);
            libc::select(fd + 1, &mut set, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if r < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if ready.send(()).is_err() || ack.recv().is_err() {
            return;
        }
    }
}

impl Reader {
    /// Reads from `/dev/tty` rather than fd 0: `O_NONBLOCK` is a property of the open file description,
    /// which stdout and stderr usually share with stdin, and non-blocking stdout would fail writes with
    /// `EAGAIN`. Children (editor, `mu take`) also keep a blocking stdin.
    pub fn new() -> io::Result<Self> {
        let shared = term::tty().ok_or_else(|| io::Error::other("no controlling terminal"))?;
        // A duplicate of the shared handle: same open file description (so the same non-blocking
        // mode the colour probe used), owned separately so dropping the reader closes only this fd.
        // SAFETY: plain dup(2) of a valid descriptor.
        let raw: RawFd = unsafe { libc::fcntl(shared, libc::F_DUPFD_CLOEXEC, 3) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a freshly opened descriptor that nothing else owns, and `OwnedFd` keeps it open.
        Self::from_fd(unsafe { OwnedFd::from_raw_fd(raw) })
    }

    fn from_fd(owned: OwnedFd) -> io::Result<Self> {
        // MU_INPUT_SELECT forces the select backend, so it can be tested on Linux.
        let select = cfg!(target_os = "macos") || std::env::var_os("MU_INPUT_SELECT").is_some();
        Self::with_backend(owned, select)
    }

    fn with_backend(owned: OwnedFd, select: bool) -> io::Result<Self> {
        let raw = owned.as_raw_fd();
        let src = if select {
            let (rtx, ready) = tokio::sync::mpsc::unbounded_channel();
            let (ack, arx) = std::sync::mpsc::channel();
            std::thread::Builder::new().name("tty-select".into()).spawn(move || select_thread(raw, rtx, arx))?;
            Source::Select { fd: owned, ready, ack }
        } else {
            // SAFETY: `owned` is the only owner of the descriptor and stays open as long as the `AsyncFd`.
            Source::Async(unsafe { AsyncFd::register_with_interest(owned, tokio::io::Interest::READABLE) }?)
        };
        Ok(Self {
            src,
            parser: Parser::default(),
            winch: signal(SignalKind::window_change())?,
            queue: VecDeque::new(),
            buf: vec![0u8; 64 * 1024],
            closed: false,
        })
    }

    fn consume(parser: &mut Parser, queue: &mut VecDeque<Input>, bytes: &[u8]) {
        let inputs = parser.feed(bytes);
        queue.extend(parser.take_writes().into_iter().map(Input::Reply));
        queue.extend(inputs);
    }

    /// The next input, or `None` when the terminal closed. Cancel-safe: the caller's `select!`
    /// drops this future whenever another branch wins, so the read buffer must stay in `self`.
    pub async fn next(&mut self) -> Option<Input> {
        loop {
            if let Some(i) = self.queue.pop_front() {
                return Some(i);
            }
            if self.closed {
                return None;
            }
            let Self { src, parser, winch, queue, buf, closed } = self;
            match src {
                Source::Async(fd) => {
                    tokio::select! {
                        _ = winch.recv() => push_resize(queue),
                        _ = tokio::time::sleep(OSC_HOLD), if parser.pending() => queue.extend(parser.flush_pending()),
                        ready = fd.readable() => {
                            let mut guard = ready.ok()?;
                            match guard.try_io(|fd| read_fd(fd.as_raw_fd(), buf)) {
                                Ok(Ok(0)) => return None,
                                Ok(Ok(n)) => Self::consume(parser, queue, &buf[..n]),
                                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => {}
                                Ok(Err(_)) => return None,
                                // Spurious readiness: `try_io` cleared it.
                                Err(_) => {}
                            }
                        }
                    }
                }
                Source::Select { fd, ready, ack } => {
                    tokio::select! {
                        _ = winch.recv() => push_resize(queue),
                        _ = tokio::time::sleep(OSC_HOLD), if parser.pending() => queue.extend(parser.flush_pending()),
                        got = ready.recv() => {
                            got?;
                            let raw = fd.as_raw_fd();
                            let mut chunks: Vec<Vec<u8>> = Vec::new();
                            let mut ended = false;
                            loop {
                                match read_fd(raw, buf) {
                                    Ok(0) => {
                                        ended = true;
                                        break;
                                    }
                                    Ok(n) => chunks.push(buf[..n].to_vec()),
                                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                                    Err(_) => {
                                        ended = true;
                                        break;
                                    }
                                }
                            }
                            let _ = ack.send(());
                            for c in chunks {
                                Self::consume(parser, queue, &c);
                            }
                            // `next` returns None only after these queued inputs are drained.
                            *closed = ended;
                        }
                    }
                }
            }
        }
    }
}

fn read_fd(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` bytes for the duration of the call.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
}

fn push_resize(q: &mut VecDeque<Input>) {
    if let Ok((c, r)) = crossterm::terminal::size() {
        q.push_back(Input::Term(Event::Resize(c, r)));
    }
}

/// Prefix of the OSC the terminal answers a clipboard request with. Any other `ESC ]` is Alt+].
const OSC_5522: &[u8] = b"\x1b]5522;";
const GRAPHICS_REPLY: &[u8] = b"\x1b_G";
const MAX_GRAPHICS_REPLY: usize = 1024;
/// An OSC without a terminator stops being buffered at this size and is read as plain keys.
const MAX_OSC: usize = 64 * 1024;
/// How long a partial `ESC ]5522;` prefix waits for the rest of the reply before it is read as keys.
/// A reply can arrive in pieces; a real Alt+] costs this much extra latency.
const OSC_HOLD: std::time::Duration = std::time::Duration::from_millis(30);

#[derive(Default)]
struct Parser {
    buf: Vec<u8>,
    paste: Paste5522,
    writes: Vec<String>,
    /// Where the search for a paste end / OSC terminator resumes, so a long paste arriving in
    /// many chunks is not rescanned from the start each time.
    scan_from: usize,
    /// A paste outgrew `MAX_PENDING`: its remaining bytes are dropped up to the end marker.
    discarding_paste: bool,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// xterm's modifyOtherKeys form `ESC [ 27 ; mods ; code ~` (what tmux sends for Ctrl+Enter with
/// `extended-keys on`) rewritten as the kitty form `ESC [ code ; mods u`, which terminput parses.
fn modify_other_keys_as_csi_u(seq: &[u8]) -> Option<Vec<u8>> {
    let body = seq.strip_prefix(b"\x1b[27;")?.strip_suffix(b"~")?;
    let (mods, code) = body.split_at(body.iter().position(|&b| b == b';')?);
    let code = &code[1..];
    let digits = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    if !digits(mods) || !digits(code) {
        return None;
    }
    let mut out = b"\x1b[".to_vec();
    out.extend_from_slice(code);
    out.push(b';');
    out.extend_from_slice(mods);
    out.push(b'u');
    Some(out)
}

/// Index just past the OSC terminator (BEL or ST) at or after `from` (at least byte 2), and the payload end.
fn osc_end(buf: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from.max(2);
    while i < buf.len() {
        match buf[i] {
            0x07 => return Some((i, i + 1)),
            0x1b if buf.get(i + 1) == Some(&b'\\') => return Some((i, i + 2)),
            _ => i += 1,
        }
    }
    None
}

impl Parser {
    fn take_writes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.writes)
    }

    /// An incomplete graphics reply, or a clipboard prefix that could also be Alt+].
    fn pending(&self) -> bool {
        self.buf.starts_with(GRAPHICS_REPLY)
            || (self.buf.starts_with(b"\x1b]") && self.buf.len() < OSC_5522.len() && OSC_5522.starts_with(&self.buf))
    }

    fn flush_pending(&mut self) -> Vec<Input> {
        if self.buf.starts_with(GRAPHICS_REPLY) {
            self.buf.clear();
            return vec![];
        }
        if !self.pending() {
            return vec![];
        }
        self.buf.drain(..2);
        let alt =
            crossterm::event::KeyEvent::new(crossterm::event::KeyCode::Char(']'), crossterm::event::KeyModifiers::ALT);
        let mut out = vec![Input::Term(Event::Key(alt))];
        out.extend(self.feed(&[]));
        out
    }

    /// Consumes `chunk` (one `read`), returning every complete input. Incomplete sequences stay
    /// buffered for the next chunk; a lone ESC at the end of the data is an Escape key press.
    fn feed(&mut self, chunk: &[u8]) -> Vec<Input> {
        let mut out = Vec::new();
        let mut chunk = chunk;
        if self.discarding_paste {
            // Skip to the end marker; it can be split across chunks, so keep a short tail.
            self.buf.extend_from_slice(chunk);
            match find(&self.buf, PASTE_END, 0) {
                Some(end) => {
                    self.discarding_paste = false;
                    self.buf.drain(..end + PASTE_END.len());
                    chunk = &[];
                }
                None => {
                    let keep = PASTE_END.len() - 1;
                    let cut = self.buf.len().saturating_sub(keep);
                    self.buf.drain(..cut);
                    return out;
                }
            }
        }
        self.buf.extend_from_slice(chunk);
        'next: while !self.buf.is_empty() {
            // A reply to a slow graphics probe can arrive after the input reader starts.
            if self.buf.starts_with(GRAPHICS_REPLY) {
                let end = self.buf.len().min(MAX_GRAPHICS_REPLY);
                if let Some(st) = find(&self.buf[..end], b"\x1b\\", GRAPHICS_REPLY.len()) {
                    self.buf.drain(..st + 2);
                    continue;
                }
                if end == MAX_GRAPHICS_REPLY {
                    self.buf.drain(..end);
                    continue;
                }
                break;
            }
            if self.buf.starts_with(b"\x1b]") {
                let prefix_len = OSC_5522.len().min(self.buf.len());
                if self.buf[..prefix_len] == OSC_5522[..prefix_len] {
                    // Possibly the clipboard reply (or the start of it): buffer until its terminator.
                    if self.buf.len() >= OSC_5522.len() {
                        match osc_end(&self.buf, self.scan_from) {
                            Some((end, next)) => {
                                let body = String::from_utf8_lossy(&self.buf[2..end]).into_owned();
                                self.buf.drain(..next);
                                self.scan_from = 0;
                                if let Some(rest) = body.strip_prefix("5522;") {
                                    let (input, writes) = self.paste.handle(rest);
                                    self.writes.extend(writes);
                                    out.extend(input);
                                }
                                continue;
                            }
                            None if self.buf.len() <= MAX_OSC => {
                                self.scan_from = self.buf.len().saturating_sub(1);
                                break;
                            }
                            None => {
                                // Never terminated: stop treating it as an OSC; its bytes become keys.
                                self.scan_from = 0;
                                self.buf.drain(..2);
                                out.push(Input::Term(Event::Key(crossterm::event::KeyEvent::new(
                                    crossterm::event::KeyCode::Char(']'),
                                    crossterm::event::KeyModifiers::ALT,
                                ))));
                                continue;
                            }
                        }
                    }
                    break; // a partial prefix such as `ESC ]` or `ESC ] 5`: wait for the rest (see OSC_HOLD)
                }
                // Any other `ESC ]` is Alt+]: fall through to the key parser.
            }
            if self.buf.starts_with(PASTE_START) {
                let from = self.scan_from.max(PASTE_START.len());
                let Some(end) = find(&self.buf, PASTE_END, from) else {
                    if self.buf.len() > MAX_PENDING {
                        // Too big to keep: drop the rest of this paste and say so.
                        self.buf.clear();
                        self.scan_from = 0;
                        self.discarding_paste = true;
                        out.push(Input::Status("paste truncated: too large".into()));
                    } else {
                        self.scan_from = self.buf.len().saturating_sub(PASTE_END.len() - 1);
                    }
                    break;
                };
                if end + PASTE_END.len() > MAX_PENDING {
                    self.buf.drain(..end + PASTE_END.len());
                    self.scan_from = 0;
                    out.push(Input::Status("paste truncated: too large".into()));
                    continue;
                }
                let mut bytes = std::mem::take(&mut self.buf);
                self.buf = bytes.split_off(end + PASTE_END.len());
                bytes.truncate(end);
                bytes.drain(..PASTE_START.len());
                let text =
                    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                self.scan_from = 0;
                out.push(Input::Term(Event::Paste(text)));
                continue;
            }
            let start = if self.buf[0] == 0x1b && self.buf.len() > 1 { 2 } else { 1 };
            for n in start..=self.buf.len() {
                let seq = &self.buf[..n];
                let csi_u = modify_other_keys_as_csi_u(seq);
                match terminput::Event::parse_from(csi_u.as_deref().unwrap_or(seq)) {
                    Ok(Some(ev)) => {
                        self.buf.drain(..n);
                        out.extend(terminput_crossterm::to_crossterm(ev).ok().map(Input::Term));
                        continue 'next;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        self.buf.drain(..n);
                        continue 'next;
                    }
                }
            }
            break;
        }
        out
    }
}

#[derive(Debug, PartialEq)]
enum Kind {
    Image,
    Text,
}

#[derive(Default)]
enum Paste5522 {
    #[default]
    Idle,
    Listing {
        mimes: Vec<String>,
        dot_payload: bool,
        pw: Option<String>,
        loc: Option<String>,
    },
    Reading {
        kind: Kind,
        mime: String,
        bytes: Vec<u8>,
    },
}

const IMAGE_MIMES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

fn b64_text(v: &str) -> Option<String> {
    STANDARD.decode(v).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}

impl Paste5522 {
    /// Handles one packet (`type=read:status=…[;payload]`). Returns an input to emit and any
    /// terminal sequences to send back. A port of omp's `EnhancedPasteController`.
    fn handle(&mut self, body: &str) -> (Option<Input>, Vec<String>) {
        let (meta, payload) = body.split_once(';').unwrap_or((body, ""));
        let meta: Vec<(&str, &str)> =
            meta.split(':').filter_map(|p| p.split_once('=').filter(|(k, _)| !k.is_empty())).collect();
        let get = |k: &str| meta.iter().find(|(m, _)| *m == k).map(|(_, v)| *v);
        if get("type") != Some("read") {
            return (None, vec![]);
        }
        match get("status") {
            Some("OK") => {
                if !matches!(self, Paste5522::Reading { .. }) {
                    *self = Paste5522::Listing {
                        mimes: vec![],
                        dot_payload: false,
                        pw: get("pw").map(String::from),
                        loc: get("loc").filter(|l| *l == "primary").map(String::from),
                    };
                }
                (None, vec![])
            }
            Some("DATA") => {
                self.data(get("mime"), payload);
                (None, vec![])
            }
            Some("DONE") => self.done(),
            Some(status) => {
                *self = Paste5522::Idle;
                (Some(Input::Status(format!("Enhanced paste failed: {status}"))), vec![])
            }
            None => (None, vec![]),
        }
    }

    fn data(&mut self, encoded_mime: Option<&str>, payload: &str) {
        let Some(mime) = encoded_mime.and_then(b64_text).filter(|m| !m.is_empty()) else { return };
        match self {
            Paste5522::Idle => {}
            Paste5522::Listing { mimes, dot_payload, .. } => {
                // Kitty answers the listing with one `mime="."` packet whose payload is the
                // whitespace-separated type list; the spec form sends one empty-payload packet per type.
                if mime == "." {
                    if payload.is_empty() {
                        return;
                    }
                    let Some(listing) = b64_text(payload) else { return };
                    *dot_payload = true;
                    mimes.extend(listing.split_whitespace().filter(|c| *c != ".").map(String::from));
                } else {
                    mimes.push(mime);
                }
            }
            Paste5522::Reading { mime: want, bytes, .. } => {
                if *want == mime
                    && !payload.is_empty()
                    && let Ok(chunk) = STANDARD_NO_PAD.decode(payload.trim_end_matches('='))
                {
                    bytes.extend(chunk);
                }
            }
        }
    }

    fn done(&mut self) -> (Option<Input>, Vec<String>) {
        match std::mem::take(self) {
            Paste5522::Idle => (None, vec![]),
            Paste5522::Listing { mimes, dot_payload, pw, loc } => {
                let chosen = IMAGE_MIMES
                    .iter()
                    .find(|m| mimes.iter().any(|x| x == *m))
                    .map(|m| (Kind::Image, *m))
                    .or_else(|| mimes.iter().any(|x| x == "text/plain").then_some((Kind::Text, "text/plain")));
                let Some((kind, mime)) = chosen else {
                    return (Some(Input::Status("Clipboard paste has no supported text or image data".into())), vec![]);
                };
                let encoded = STANDARD.encode(mime);
                let mut meta = vec!["type=read".to_string()];
                if let Some(l) = loc {
                    meta.push(format!("loc={l}"));
                }
                if let Some(p) = pw {
                    meta.push(format!("pw={p}"));
                    meta.push(format!("name={}", STANDARD.encode("Paste event")));
                }
                let seq = if dot_payload {
                    format!("\x1b]5522;{};{encoded}\x07", meta.join(":"))
                } else {
                    meta.push(format!("mime={encoded}"));
                    format!("\x1b]5522;{}\x07", meta.join(":"))
                };
                *self = Paste5522::Reading { kind, mime: mime.into(), bytes: Vec::new() };
                (None, vec![seq])
            }
            Paste5522::Reading { kind, bytes, .. } => {
                let input = if bytes.is_empty() {
                    Input::Status("Clipboard paste was empty".into())
                } else if kind == Kind::Text {
                    Input::PasteText(String::from_utf8_lossy(&bytes).into_owned())
                } else {
                    match image::from_bytes(bytes) {
                        Ok(img) => Input::PasteImage(img),
                        Err(e) => Input::Status(e),
                    }
                };
                (Some(input), vec![])
            }
        }
    }
}

#[cfg(test)]
mod keys_pinned;

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};

    #[test]
    fn key_of_keeps_presses_and_repeats_and_drops_releases_and_unnamable_keys() {
        let ctrl_a = |kind| KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::CONTROL, kind);
        let want = Some(Key::new(super::KeyCode::Char('a'), Mods::CTRL));
        assert_eq!(key_of(&ctrl_a(KeyEventKind::Press)), want);
        assert_eq!(key_of(&ctrl_a(KeyEventKind::Repeat)), want);
        assert_eq!(key_of(&ctrl_a(KeyEventKind::Release)), None);
        let meta = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL | KeyModifiers::META);
        assert_eq!(
            key_of(&meta),
            Some(Key::new(super::KeyCode::Char('t'), Mods::CTRL)),
            "meta is not a chord modifier"
        );
        for code in [KeyCode::Null, KeyCode::F(25), KeyCode::CapsLock] {
            assert_eq!(key_of(&KeyEvent::new(code, KeyModifiers::NONE)), None, "{code:?}");
        }
    }

    /// A non-blocking pipe: (read end, write end).
    fn pipe_pair() -> (OwnedFd, OwnedFd) {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` has room for the two descriptors pipe writes; fcntl acts on those fresh fds.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        for fd in fds {
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
                let fl = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
        }
        // SAFETY: both descriptors are fresh and owned here.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
    }

    /// The app's `select!` drops `next()` whenever another branch wins; input must survive that.
    #[tokio::test]
    async fn next_survives_cancellation() {
        let (rd, wr) = pipe_pair();
        let mut reader = Reader::from_fd(rd).unwrap();
        for _ in 0..3 {
            let idle = tokio::time::timeout(std::time::Duration::from_millis(20), reader.next()).await;
            assert!(idle.is_err(), "no input yet, so next() must still be pending");
        }
        // SAFETY: `wr` is a valid pipe write end.
        assert_eq!(unsafe { libc::write(wr.as_raw_fd(), b"a".as_ptr().cast(), 1) }, 1);
        let got = tokio::time::timeout(std::time::Duration::from_secs(2), reader.next()).await.unwrap();
        assert!(
            matches!(got, Some(Input::Term(Event::Key(k))) if k.code == KeyCode::Char('a')),
            "keypress after cancelled polls"
        );
    }

    /// A bare `ESC ]` is held for a possible clipboard reply, but a real Alt+] still arrives.
    #[tokio::test]
    async fn alt_bracket_arrives_after_the_hold() {
        let (rd, wr) = pipe_pair();
        let mut reader = Reader::from_fd(rd).unwrap();
        // SAFETY: `wr` is a valid pipe write end; two bytes fit in an empty pipe.
        assert_eq!(unsafe { libc::write(wr.as_raw_fd(), b"\x1b]".as_ptr().cast(), 2) }, 2);
        let t = std::time::Instant::now();
        let got = tokio::time::timeout(std::time::Duration::from_secs(2), reader.next()).await.unwrap();
        assert!(
            matches!(got, Some(Input::Term(Event::Key(k)))
                if k.code == KeyCode::Char(']') && k.modifiers == KeyModifiers::ALT),
            "Alt+] after the hold"
        );
        assert!(t.elapsed() >= OSC_HOLD, "held for at least {OSC_HOLD:?}, was {:?}", t.elapsed());
    }

    /// The select backend reads until EOF before it notices the end, so bytes sent just before a close
    /// are delivered, not lost.
    #[tokio::test]
    async fn select_backend_delivers_bytes_read_before_eof() {
        let (rd, wr) = pipe_pair();
        // SAFETY: `wr` is a valid pipe write end; two bytes fit in an empty pipe.
        assert_eq!(unsafe { libc::write(wr.as_raw_fd(), b"ab".as_ptr().cast(), 2) }, 2);
        drop(wr);
        let mut reader = Reader::with_backend(rd, true).unwrap();
        let timeout = std::time::Duration::from_secs(2);
        for want in ['a', 'b'] {
            let got = tokio::time::timeout(timeout, reader.next()).await.unwrap();
            assert!(matches!(got, Some(Input::Term(Event::Key(k))) if k.code == KeyCode::Char(want)), "key {want}");
        }
        assert!(tokio::time::timeout(timeout, reader.next()).await.unwrap().is_none());
    }

    fn key(c: KeyCode) -> Input {
        Input::Term(Event::Key(KeyEvent::new(c, KeyModifiers::NONE)))
    }

    fn same(a: &[Input], b: &[Input]) -> bool {
        a.len() == b.len()
            && a.iter().zip(b).all(|(x, y)| match (x, y) {
                (Input::Term(x), Input::Term(y)) => x == y,
                _ => false,
            })
    }

    #[test]
    fn keys_escape_and_bracketed_paste() {
        let mut p = Parser::default();
        assert!(same(&p.feed(b"\x1b[A"), &[key(KeyCode::Up)]));
        assert!(same(&p.feed(b"\x1b"), &[key(KeyCode::Esc)]));
        let got = p.feed(b"a\x1b[200~x\ny\x1b[201~b");
        assert!(same(
            &got,
            &[key(KeyCode::Char('a')), Input::Term(Event::Paste("x\ny".into())), key(KeyCode::Char('b'))]
        ));
    }

    #[test]
    fn modify_other_keys_ctrl_enter_is_a_key() {
        let mut p = Parser::default();
        let ctrl_enter = || Input::Term(Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)));
        assert!(same(&p.feed(b"\x1b[27;5;13~"), &[ctrl_enter()]));
        assert!(same(&p.feed(b"\x1b[13;5u"), &[ctrl_enter()]));
        assert!(p.feed(b"\x1b[27;5;1").is_empty());
        assert!(same(&p.feed(b"3~"), &[ctrl_enter()]));
    }

    #[test]
    fn split_sequences_wait_for_the_rest() {
        let mut p = Parser::default();
        assert!(p.feed(b"\x1b[").is_empty());
        assert!(same(&p.feed(b"B"), &[key(KeyCode::Down)]));
        assert!(p.feed(b"\x1b[200~par").is_empty());
        assert!(same(&p.feed(b"t\x1b[201~"), &[Input::Term(Event::Paste("part".into()))]));
    }

    #[test]
    fn a_late_graphics_reply_does_not_type_into_the_composer() {
        let mut p = Parser::default();
        assert!(p.feed(b"\x1b_G").is_empty());
        assert!(p.pending());
        assert!(p.feed(b"i=99;EBADF:").is_empty());
        assert!(same(&p.feed(b"Failed to read image file\x1b\\a"), &[key(KeyCode::Char('a'))]));
        assert!(!p.pending());
    }

    #[test]
    fn alt_bracket_is_a_key_not_an_osc() {
        let mut p = Parser::default();
        let alt = |c| Input::Term(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)));
        // A bare `ESC ]` is held for the rest of a possible clipboard reply; the reader flushes it after OSC_HOLD.
        assert!(p.feed(b"\x1b]").is_empty());
        assert!(same(&p.flush_pending(), &[alt(']')]));
        assert!(same(&p.feed(b"\x1b]x"), &[alt(']'), key(KeyCode::Char('x'))]));
        assert!(p.feed(b"\x1b]55").is_empty());
        assert!(same(&p.flush_pending(), &[alt(']'), key(KeyCode::Char('5')), key(KeyCode::Char('5'))]));
        assert!(p.flush_pending().is_empty(), "nothing pending once flushed");
        // An unterminated 5522 OSC is buffered, but only up to the cap.
        assert!(p.feed(b"\x1b]5522;type=read").is_empty());
        let out = p.feed(&vec![b'a'; MAX_OSC + 10]);
        assert!(!out.is_empty(), "flushed as keys once the cap is passed");
    }

    /// A read that ends right after `ESC ]` (the terminal or a multiplexer wrote the reply in pieces)
    /// must not turn the rest of the clipboard reply into typed text.
    #[test]
    fn osc_5522_reply_split_right_after_the_introducer_is_not_typed_text() {
        let mut p = Parser::default();
        let mut got = p.feed(b"\x1b]");
        got.extend(p.feed(&osc("type=read:status=OK:pw=YWJj")[2..]));
        assert!(got.is_empty(), "leaked {} inputs", got.len());
    }

    #[test]
    fn long_paste_in_many_chunks_is_scanned_incrementally() {
        let mut p = Parser::default();
        assert!(p.feed(PASTE_START).is_empty());
        for _ in 0..2000 {
            assert!(p.feed(&vec![b'x'; 8192]).is_empty());
            // The next scan starts at the unscanned tail, not at the start of the paste.
            assert_eq!(p.scan_from, p.buf.len() - (PASTE_END.len() - 1));
        }
        let out = p.feed(b"\x1b[201~");
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn oversized_paste_is_dropped_up_to_its_end_marker() {
        let mut p = Parser::default();
        p.feed(PASTE_START);
        let mut statuses = 0;
        for _ in 0..(MAX_PENDING / 65536 + 2) {
            for i in p.feed(&vec![b'y'; 65536]) {
                statuses += matches!(i, Input::Status(_)) as u32;
            }
        }
        assert_eq!(statuses, 1);
        let out = p.feed(b"tail\x1b[201~z");
        assert!(same(&out, &[key(KeyCode::Char('z'))]), "text after the end marker is read normally");
    }

    fn osc(body: &str) -> Vec<u8> {
        format!("\x1b]5522;{body}\x07").into_bytes()
    }

    #[test]
    fn osc_5522_image_paste_round_trip() {
        let mut p = Parser::default();
        let png_b64 = STANDARD.encode(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        let mime = STANDARD.encode("image/png");
        assert!(p.feed(&osc("type=read:status=OK")).is_empty());
        // The OSC arrives split across two reads.
        let data = osc(&format!("type=read:status=DATA:mime={mime}"));
        assert!(p.feed(&data[..10]).is_empty());
        assert!(p.feed(&data[10..]).is_empty());
        assert!(p.feed(&osc("type=read:status=DONE")).is_empty());
        let writes = p.take_writes();
        assert_eq!(writes, [format!("\x1b]5522;type=read:mime={mime}\x07")]);

        assert!(p.feed(&osc("type=read:status=OK")).is_empty());
        assert!(p.feed(&osc(&format!("type=read:status=DATA:mime={mime};{png_b64}"))).is_empty());
        let got = p.feed(&osc("type=read:status=DONE"));
        assert_eq!(got.len(), 1);
        let Input::PasteImage(img) = &got[0] else { panic!("expected an image paste") };
        assert_eq!(img.mime_type, "image/png");
        assert!(p.buf.is_empty());
    }

    #[test]
    fn osc_5522_kitty_dot_listing_prefers_image_over_text() {
        let mut p = Parser::default();
        let dot = STANDARD.encode(".");
        let list = STANDARD.encode("text/plain image/jpeg");
        p.feed(&osc("type=read:status=OK:pw=abc"));
        p.feed(&osc(&format!("type=read:status=DATA:mime={dot};{list}")));
        p.feed(&osc("type=read:status=DONE"));
        let jpeg = STANDARD.encode("image/jpeg");
        let name = STANDARD.encode("Paste event");
        assert_eq!(p.take_writes(), [format!("\x1b]5522;type=read:pw=abc:name={name};{jpeg}\x07")]);
    }

    #[test]
    fn paste_above_the_cap_is_truncated_even_when_its_end_arrives_in_one_read() {
        let mut p = Parser::default();
        let mut big = PASTE_START.to_vec();
        big.extend(vec![b'x'; MAX_PENDING]);
        big.extend_from_slice(PASTE_END);
        big.push(b'z');
        let out = p.feed(&big);
        assert!(
            matches!(&out[..], [Input::Status(s), Input::Term(Event::Key(k))]
                if s == "paste truncated: too large" && k.code == KeyCode::Char('z')),
            "got {} inputs",
            out.len()
        );
    }

    #[test]
    fn normal_paste_round_trips_and_keeps_the_bytes_after_it() {
        let mut p = Parser::default();
        let got = p.feed("\x1b[200~héllo\nwörld\x1b[201~tail".as_bytes());
        assert!(same(
            &got,
            &[
                Input::Term(Event::Paste("héllo\nwörld".into())),
                key(KeyCode::Char('t')),
                key(KeyCode::Char('a')),
                key(KeyCode::Char('i')),
                key(KeyCode::Char('l')),
            ]
        ));
    }

    #[test]
    fn osc_5522_errors_and_empty_pastes_surface_as_status() {
        let mut p = Parser::default();
        let got = p.feed(&osc("type=read:status=EPERM"));
        assert!(matches!(&got[..], [Input::Status(s)] if s == "Enhanced paste failed: EPERM"));
        p.feed(&osc("type=read:status=OK"));
        let got = p.feed(&osc("type=read:status=DONE"));
        assert!(matches!(&got[..], [Input::Status(s)] if s == "Clipboard paste has no supported text or image data"));
    }
}
