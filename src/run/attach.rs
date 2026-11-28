//! The terminal UI as a client of a `mu agent` that a `Link` reaches: the shell command of
//! `mu --attach COMMAND`, or of a take-over's nested client.
//!
//! The command's process has stdin and stdout piped: they carry the wire lines (see `mu_base::wire`),
//! plain JSON behind the hello, so the stream is as private as whatever the command runs over. stderr
//! lines are shown as notices. The UI runs as it does in one process, over a `RemoteHost` and the
//! client adapter. When the connection drops the UI stays up and says so; the command is run again
//! after 1 s, doubling to 30 s, and the agent's catch-up repaints the conversation. The agent ending, a
//! take-over by another client and `/detach` end the client for good. An agent that already has
//! another client answers `Busy`: a reconnect then stops retrying and asks whether to take the session
//! over.

use anyhow::{Result, bail};
use mu_base::config::Configs;
use mu_base::events::{AgentEvent, Answer, AskQuestion, Command};
use mu_base::wire::{AgentLine, ClientAdapter, ClientLine, Incoming, WIRE, WireCommand, to_line};
use mu_common::rpc::{Framed, Line};
use mu_front::unlock::{self, Calls, Terminal};
use mu_tui::host::remote::RemoteHost;
use mu_tui::host::{Host, HostInfo};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command as Process};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const HELLO_WAIT: Duration = Duration::from_secs(30);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);

/// Who this client is to an agent: the same across its connections, so a lost one's successor is not
/// taken for another client.
struct Who {
    host: String,
    client: String,
}

#[derive(Clone, Copy)]
struct Join {
    reconnect: bool,
    take: bool,
}

enum Refused {
    /// Another client has the session.
    Busy {
        host: String,
        since: i64,
    },
    Failed(String),
}

impl From<String> for Refused {
    fn from(e: String) -> Self {
        Refused::Failed(e)
    }
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is as long as the length passed.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
    match ok {
        true if end > 0 => String::from_utf8_lossy(&buf[..end]).into_owned(),
        _ => "unknown host".into(),
    }
}

/// `since` (unix seconds) as the local time of day, with the date when it is not today.
fn since_text(since: i64) -> String {
    let Ok(at) = jiff::Timestamp::from_second(since) else { return "an unknown time".into() };
    let zone = jiff::tz::TimeZone::system();
    let at = at.to_zoned(zone.clone());
    let today = jiff::Timestamp::now().to_zoned(zone).date();
    if at.date() == today { at.strftime("%H:%M").to_string() } else { at.strftime("%Y-%m-%d %H:%M").to_string() }
}

/// What the client's connection runs each time it connects: a shell command that is a raw pipe to an
/// agent (`mu attach --stdio ID` somewhere), and the SSH key that unlocks the agent's sealed state.
#[derive(Clone)]
pub struct Link {
    pub command: String,
    pub state_key: PathBuf,
}

impl Link {
    pub fn new(command: String, state_key: Option<PathBuf>) -> Self {
        let state_key = state_key.unwrap_or_else(|| mu_common::paths::home().join(".ssh/id_ed25519"));
        Self { command, state_key }
    }

    fn describe(&self) -> String {
        format!("`{}`", self.command)
    }

    fn process(&self) -> Process {
        let mut p = Process::new("/bin/sh");
        p.arg("-c")
            .arg(&self.command)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        p
    }
}

/// The link's stderr lines: kept for the error while the hello is awaited, shown as notices after.
type Stderr = Rc<RefCell<(Vec<String>, bool)>>;

/// The refusal for a link that ended before an agent answered: its stderr, which is the adapter's error.
async fn ended(child: &mut Child, task: tokio::task::JoinHandle<()>, seen: &Stderr, fallback: String) -> Refused {
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), task).await;
    let lines = seen.borrow().0.join("\n");
    Refused::Failed(if lines.is_empty() { fallback } else { lines })
}

struct Conn {
    child: Child,
    lines: UnboundedReceiver<AgentLine>,
    out: UnboundedSender<ClientLine>,
    /// Set by the writer when it sends `Detach`: the end of the connection is then not a loss.
    detached: Rc<Cell<bool>>,
    /// Lines read ahead while a host call was awaited before the session loop started: served first.
    backlog: VecDeque<AgentLine>,
}

/// Runs the link, says hello and waits for the agent's. Returns the connection and what the host told.
async fn connect(
    link: &Link,
    notices: &UnboundedSender<String>,
    who: &Who,
    join: Join,
) -> Result<(Conn, HostInfo), Refused> {
    let command = link.describe();
    let mut child = link.process().spawn().map_err(|e| format!("cannot run {command}: {e}"))?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("cannot reach the command's streams".to_string().into());
    };
    let seen: Stderr = Rc::default();
    let (to_notices, kept) = (notices.clone(), seen.clone());
    let stderr_task = tokio::task::spawn_local(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let mut k = kept.borrow_mut();
            if k.1 {
                let _ = to_notices.send(l);
            } else {
                k.0.push(l);
            }
        }
    });

    let hello = ClientLine::Hello {
        wire: WIRE,
        version: env!("MU_VERSION").into(),
        reconnect: join.reconnect,
        host: who.host.clone(),
        client: who.client.clone(),
        take: join.take,
    };
    if let Err(e) = stdin.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await {
        return Err(ended(&mut child, stderr_task, &seen, format!("{command}: {e}")).await);
    }
    let mut framed = Framed::new(BufReader::new(stdout));
    let answer = tokio::time::timeout(HELLO_WAIT, framed.next_line())
        .await
        .map_err(|_| format!("{command} did not answer within {}s", HELLO_WAIT.as_secs()))?;
    let value = match answer {
        Some(Line::Value(v)) => v,
        _ => {
            let none = format!("{command} ended without an answer from an agent");
            return Err(ended(&mut child, stderr_task, &seen, none).await);
        }
    };
    let info = match serde_json::from_value::<AgentLine>(value) {
        Ok(AgentLine::Hello { wire, host, .. }) if wire == WIRE => serde_json::from_value::<HostInfo>(host)
            .map_err(|e| format!("the agent's host facts are unreadable: {e}"))?,
        Ok(AgentLine::Hello { wire, .. }) => {
            return Err(
                format!("the agent speaks wire {wire}, this mu wire {WIRE}: use the same mu on both sides").into()
            );
        }
        Ok(AgentLine::Busy { host, since }) => return Err(Refused::Busy { host, since }),
        Ok(AgentLine::Error(e)) => return Err(e.into()),
        _ => return Err(format!("{command} is not an agent's stream").into()),
    };
    {
        let mut k = seen.borrow_mut();
        for l in k.0.drain(..) {
            let _ = notices.send(l);
        }
        k.1 = true;
    }

    let (lines_tx, lines) = unbounded_channel();
    let broken = notices.clone();
    tokio::task::spawn_local(async move {
        loop {
            match framed.next_line().await {
                Some(Line::Value(v)) => {
                    if let Ok(line) = serde_json::from_value::<AgentLine>(v)
                        && lines_tx.send(line).is_err()
                    {
                        return;
                    }
                }
                Some(Line::Bad(e)) => {
                    let _ = broken.send(format!("a line of the stream from the agent is unreadable: {e}"));
                }
                None => return,
            }
        }
    });
    let (out, mut out_rx) = unbounded_channel::<ClientLine>();
    let detached = Rc::new(Cell::new(false));
    let marked = detached.clone();
    tokio::task::spawn_local(async move {
        while let Some(line) = out_rx.recv().await {
            if matches!(line, ClientLine::Detach) {
                marked.set(true);
            }
            if stdin.write_all(to_line(&line).as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() {
                return;
            }
        }
    });
    Ok((Conn { child, lines, out, detached, backlog: VecDeque::new() }, info))
}

enum End {
    /// The UI is done, or the agent ended, or the client left: nothing to reconnect.
    Over,
    Lost,
}

struct Wires {
    host: Rc<RemoteHost>,
    adapter: ClientAdapter,
    replies: UnboundedReceiver<WireCommand>,
    commands: UnboundedReceiver<Command>,
    events: UnboundedSender<AgentEvent>,
}

async fn next_line(backlog: &mut VecDeque<AgentLine>, lines: &mut UnboundedReceiver<AgentLine>) -> Option<AgentLine> {
    match backlog.pop_front() {
        Some(l) => Some(l),
        None => lines.recv().await,
    }
}

/// Serves one connection until it ends.
async fn session(conn: &mut Conn, w: &mut Wires) -> End {
    let _ = w.events.send(AgentEvent::Replay(true));
    loop {
        tokio::select! {
            line = next_line(&mut conn.backlog, &mut conn.lines) => match line {
                None => return End::Lost,
                Some(AgentLine::Event(wire)) => match w.adapter.incoming(wire) {
                    Incoming::Event(e) => {
                        let exit = matches!(e, AgentEvent::Exit);
                        let _ = w.events.send(e);
                        if exit {
                            return End::Over;
                        }
                    }
                    Incoming::CaughtUp => {
                        let _ = w.events.send(AgentEvent::Replay(false));
                    }
                    Incoming::Detached(reason) => {
                        let _ = w.events.send(AgentEvent::Notice(reason));
                        let _ = w.events.send(AgentEvent::Exit);
                        return End::Over;
                    }
                    // A request dropped by `Pending` closes its dialog once the aborted task has run.
                    Incoming::Skip => tokio::task::yield_now().await,
                },
                Some(AgentLine::HostReply { id, result }) => w.host.reply(id, result),
                Some(AgentLine::Pushed { name, data }) => w.host.push(name, data),
                Some(AgentLine::TunnelLine { id, line }) => w.host.tunnel_line(id, line),
                Some(AgentLine::TunnelClose { id, error }) => w.host.tunnel_closed(id, error),
                Some(AgentLine::Error(e)) => {
                    let _ = w.events.send(AgentEvent::Error(e));
                }
                Some(AgentLine::Hello { .. } | AgentLine::Busy { .. }) => {}
            },
            c = w.commands.recv() => match c {
                None => return End::Over,
                Some(c) => {
                    if conn.out.send(ClientLine::Command(w.adapter.command(c))).is_err() {
                        return End::Lost;
                    }
                }
            },
            Some(r) = w.replies.recv() => {
                if conn.out.send(ClientLine::Command(r)).is_err() {
                    return End::Lost;
                }
            }
            _ = conn.child.wait() => {
                // What the command wrote before it ended is still queued: let it be read first.
                while let Ok(line) = conn.lines.try_recv() {
                    if let AgentLine::Event(wire) = line
                        && let Incoming::Event(e) = w.adapter.incoming(wire)
                    {
                        let _ = w.events.send(e);
                    }
                }
                return End::Lost;
            }
        }
    }
}

/// Host calls made before the session loop runs: the agent's catch-up that arrives meanwhile is kept
/// in `backlog` for it.
struct HostCalls<'a> {
    conn: &'a mut Conn,
    next: u64,
}

impl Calls for HostCalls<'_> {
    async fn call(&mut self, name: &str, args: serde_json::Value) -> Result<serde_json::Value, String> {
        // Far from the ids the host hands out, so a late reply cannot be taken for one of its own.
        self.next += 1;
        let id = u64::MAX - self.next;
        let line = ClientLine::Host { id, call: name.to_string(), args };
        self.conn.out.send(line).map_err(|_| "the connection to the agent is closed".to_string())?;
        loop {
            match tokio::time::timeout(HELLO_WAIT, self.conn.lines.recv()).await {
                Err(_) => return Err(format!("the agent did not answer {name} within {}s", HELLO_WAIT.as_secs())),
                Ok(None) => return Err("the agent closed the connection".to_string()),
                Ok(Some(AgentLine::HostReply { id: reply, result })) if reply == id => return result,
                Ok(Some(other)) => self.conn.backlog.push_back(other),
            }
        }
    }
}

/// Before the UI draws: the plain terminal.
struct PlainTerminal;

impl Terminal for PlainTerminal {
    fn interactive(&self) -> bool {
        std::io::IsTerminal::is_terminal(&std::io::stdin())
    }

    fn say(&mut self, text: &str) {
        eprintln!("mu: {text}");
    }

    async fn confirm(&mut self, question: &str) -> bool {
        eprint!("{question}");
        read_line(true).is_some_and(|a| matches!(a.trim(), "y" | "Y" | "yes"))
    }

    async fn secret(&mut self, prompt: &str) -> Option<zeroize::Zeroizing<String>> {
        eprint!("{prompt}");
        read_line(false)
    }
}

/// With the UI up nothing can be asked: what happens is shown as a notice.
struct NoticeTerminal(UnboundedSender<String>);

impl Terminal for NoticeTerminal {
    fn interactive(&self) -> bool {
        false
    }

    fn say(&mut self, text: &str) {
        let _ = self.0.send(text.to_string());
    }

    async fn confirm(&mut self, _: &str) -> bool {
        false
    }

    async fn secret(&mut self, _: &str) -> Option<zeroize::Zeroizing<String>> {
        None
    }
}

/// A line from the terminal, without echo when `echo` is false (then only a terminal will do). `None`
/// at end of input, on Ctrl-C, or when a secret is wanted and stdin is no terminal.
fn read_line(echo: bool) -> Option<zeroize::Zeroizing<String>> {
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    // SAFETY: termios is plain data, and fd 0 is stdin.
    unsafe {
        let mut saved: libc::termios = std::mem::zeroed();
        let tty = libc::tcgetattr(0, &mut saved) == 0;
        if !tty && !echo {
            return None;
        }
        if tty && !echo {
            let mut quiet = saved;
            // ISIG off, so that Ctrl-C arrives as a byte and the terminal is put back before leaving.
            quiet.c_lflag &= !(libc::ECHO | libc::ISIG);
            libc::tcsetattr(0, libc::TCSANOW, &quiet);
        }
        let done = loop {
            let mut b = 0u8;
            match libc::read(0, (&mut b as *mut u8).cast(), 1) {
                1 if b == b'\n' || b == b'\r' => break true,
                1 if b == 3 || b == 4 => break false,
                1 => bytes.push(b),
                n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => break !bytes.is_empty(),
            }
        };
        if tty && !echo {
            libc::tcsetattr(0, libc::TCSANOW, &saved);
            eprintln!();
        }
        if !done {
            return None;
        }
    }
    Some(zeroize::Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Unlocks the agent's state, or sets it up, as far as `term` can ask. The agent stays as it is when that
/// cannot be done: the user was told why, and a turn that needs a credential then fails as locked.
async fn settle_state(conn: &mut Conn, link: &Link, term: &mut impl Terminal) {
    let _ = unlock::settle(&mut HostCalls { conn, next: 0 }, Some(&link.state_key), term).await;
}

const TAKE_IT: &str = "Take it over";

/// Asks in the UI whether to take the session from the client that has it. `false` when the user
/// quits, or the UI is gone.
async fn ask_take_over(w: &mut Wires, host: &str, since: i64) -> bool {
    let (reply, mut answer) = tokio::sync::oneshot::channel();
    let option =
        |label: &str| mu_base::events::AskOption { label: label.into(), description: None, preview: None, kind: None };
    let question = AskQuestion {
        question: format!("{host} has this session since {}: take it over, or quit?", since_text(since)),
        context: None,
        header: None,
        options: vec![option(TAKE_IT), option("Quit")],
        multi: false,
        recommended: Some(1),
        confirm: true,
        skippable: false,
    };
    if w.events.send(AgentEvent::Ask { questions: vec![question], reply }).is_err() {
        return false;
    }
    loop {
        tokio::select! {
            a = &mut answer => {
                return match a {
                    Ok(Some(answers)) => matches!(
                        answers.first(),
                        Some(Answer::Options(p) | Answer::Noted { picks: p, .. }) if p.first().is_some_and(|l| l == TAKE_IT)
                    ),
                    _ => false,
                };
            }
            c = w.commands.recv() => match c {
                None | Some(Command::Exit) => return false,
                Some(_) => {
                    let _ = w.events.send(AgentEvent::Notice("answer the question above first".into()));
                }
            },
        }
    }
}

/// Keeps the UI connected: the first connection is made already, later ones after a pause. A `Busy`
/// answer ends the retrying until the user decides.
async fn drive(link: Link, who: Who, first: Conn, mut w: Wires, notices: UnboundedSender<String>) {
    let mut next = Some(first);
    let mut pause = FIRST_PAUSE;
    let mut take = false;
    loop {
        let mut conn = match next.take() {
            Some(c) => c,
            None => loop {
                if !pause.is_zero() {
                    let _ = w.events.send(AgentEvent::Notice(format!(
                        "connection lost; reconnecting in {}s (Ctrl-C quits)",
                        pause.as_secs()
                    )));
                }
                let sleep = tokio::time::sleep(pause);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        () = &mut sleep => break,
                        c = w.commands.recv() => match c {
                            None | Some(Command::Exit) => {
                                let _ = w.events.send(AgentEvent::Exit);
                                return;
                            }
                            Some(_) => {
                                let _ = w.events.send(AgentEvent::Notice("not connected: waiting to reconnect".into()));
                            }
                        },
                    }
                }
                match connect(&link, &notices, &who, Join { reconnect: true, take }).await {
                    Ok((mut c, _)) => {
                        settle_state(&mut c, &link, &mut NoticeTerminal(notices.clone())).await;
                        pause = FIRST_PAUSE;
                        take = false;
                        break c;
                    }
                    Err(Refused::Busy { host, since }) => {
                        if !ask_take_over(&mut w, &host, since).await {
                            let _ = w.events.send(AgentEvent::Exit);
                            return;
                        }
                        take = true;
                        pause = Duration::ZERO;
                    }
                    Err(Refused::Failed(e)) => {
                        let _ = notices.send(e);
                        pause = (pause * 2).min(LONGEST_PAUSE);
                    }
                }
            },
        };
        w.host.connect(conn.out.clone());
        let end = session(&mut conn, &mut w).await;
        w.host.disconnect();
        match end {
            End::Over => return,
            End::Lost if conn.detached.get() => {
                let _ = w.events.send(AgentEvent::Exit);
                return;
            }
            End::Lost => {}
        }
    }
}

/// Before the UI is up: says who has the session and reads one key. `true` for `t`.
fn ask_key(host: &str, since: i64) -> Result<bool> {
    eprint!("{host} has this session since {}: [t]ake it over, [q]uit ", since_text(since));
    let key = read_key()?;
    eprintln!();
    Ok(key == b't')
}

/// One byte from the terminal, without waiting for Enter; `q` for end of input and Ctrl-C.
fn read_key() -> Result<u8> {
    // SAFETY: termios is plain data, and fd 0 is stdin.
    unsafe {
        let mut saved: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut saved) != 0 {
            bail!("mu: the session is taken: stdin is not a terminal to ask on");
        }
        let mut raw = saved;
        raw.c_lflag &= !(libc::ICANON | libc::ECHO);
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        libc::tcsetattr(0, libc::TCSANOW, &raw);
        let key = loop {
            let mut b = 0u8;
            match libc::read(0, (&mut b as *mut u8).cast(), 1) {
                1 if matches!(b, b't' | b'T') => break b't',
                1 if matches!(b, b'q' | b'Q' | 3) => break b'q',
                1 => {}
                n if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                _ => break b'q',
            }
        };
        libc::tcsetattr(0, libc::TCSANOW, &saved);
        Ok(key)
    }
}

/// Runs the UI over `link`; `pick_session` opens the session picker (of the agent's sessions) first.
pub fn run(link: Link, pick_session: bool) -> Result<i32> {
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        bail!("mu: interactive mode needs a terminal; use -p");
    }
    let cfgs = Configs::load();
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    let who = Who { host: hostname(), client: uuid::Uuid::new_v4().to_string() };
    local.block_on(&rt, async move {
        let (notice_tx, notice_rx) = unbounded_channel::<String>();
        let mut join = Join { reconnect: false, take: false };
        let (first, info) = loop {
            match connect(&link, &notice_tx, &who, join).await {
                Ok(c) => break c,
                Err(Refused::Failed(e)) => bail!("{e}"),
                Err(Refused::Busy { host, since }) => {
                    if join.take || !ask_key(&host, since)? {
                        return Ok(0);
                    }
                    join.take = true;
                }
            }
        };
        let mut first = first;
        settle_state(&mut first, &link, &mut PlainTerminal).await;
        let host = RemoteHost::new(info.clone());
        // The UI asks the host for start-up facts at once; the driver would connect it too late.
        host.connect(first.out.clone());
        let (cmd_tx, commands) = unbounded_channel();
        let (events, ev_rx) = unbounded_channel();
        let (replies_tx, replies) = unbounded_channel();
        let wires = Wires { host: host.clone(), adapter: ClientAdapter::new(replies_tx), replies, commands, events };
        tokio::task::spawn_local(drive(link, who, first, wires, notice_tx));
        let host: Rc<dyn Host> = host;
        Ok(mu_tui::app::run(mu_tui::app::AppInit {
            host,
            cmd_tx,
            ev_rx,
            notice_rx,
            cwd: info.cwd,
            pick_session,
            theme: cfgs.mu.theme.clone(),
            keys: cfgs.mu.keys.clone(),
            notify: cfgs.omp.completion.notify,
            bell: cfgs.mu.bell,
            hide_thinking: cfgs.hide_thinking_block(),
            smooth_streaming: cfgs.omp.display.smooth_streaming,
            status_levels: cfgs.mu.status,
            hyperlinks: cfgs.mu.display.hyperlinks,
        })
        .await)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::wire::from_line;

    #[test]
    fn lines_of_either_direction_round_trip_through_the_envelope() {
        let line = to_line(&ClientLine::Detach);
        assert!(matches!(from_line::<ClientLine>(&line), Ok(ClientLine::Detach)));
    }

    use mu_base::wire::WireEvent;
    use mu_tui::host::Answer as Call;
    use serde_json::json;

    /// Runs `f` on a current-thread runtime with a `LocalSet`, as `run` does.
    fn local<F: std::future::Future>(f: F) -> F::Output {
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        tokio::task::LocalSet::new().block_on(&rt, f)
    }

    fn who() -> Who {
        Who { host: "h".into(), client: "c".into() }
    }

    fn hello(wire: u32) -> AgentLine {
        let host = json!({"home": "/h", "profile_home": "/p", "tmp": "/t", "cwd": "/work"});
        AgentLine::Hello { wire, version: "x".into(), host }
    }

    /// A link that reads the client's hello, then prints `answer` (a line of JSON) and `then`.
    fn link(answer: &AgentLine, then: &str) -> Link {
        Link::new(format!("read _l; printf '%s\\n' '{}'; {then}", to_line(answer)), None)
    }

    fn notice_line(text: &str) -> AgentLine {
        AgentLine::Event(WireEvent::Event(AgentEvent::Notice(text.into())))
    }

    async fn refused(link: &Link) -> Refused {
        let (tx, _rx) = unbounded_channel();
        match connect(link, &tx, &who(), Join { reconnect: false, take: false }).await {
            Err(r) => r,
            Ok(_) => panic!("the connection was accepted"),
        }
    }

    fn failed(r: Refused) -> String {
        match r {
            Refused::Failed(e) => e,
            Refused::Busy { .. } => panic!("busy, not failed"),
        }
    }

    async fn within<T>(f: impl std::future::Future<Output = Option<T>>) -> T {
        tokio::time::timeout(Duration::from_secs(10), f).await.expect("nothing arrived in time").expect("closed")
    }

    async fn notice(rx: &mut UnboundedReceiver<AgentEvent>) -> String {
        match within(rx.recv()).await {
            AgentEvent::Notice(t) => t,
            _ => panic!("not a notice"),
        }
    }

    fn drain(rx: &mut UnboundedReceiver<AgentEvent>) -> Vec<String> {
        let mut out = Vec::new();
        while let Ok(e) = rx.try_recv() {
            out.push(match e {
                AgentEvent::Notice(t) => t,
                AgentEvent::Error(t) => format!("error:{t}"),
                AgentEvent::Replay(b) => format!("replay:{b}"),
                AgentEvent::Exit => "exit".into(),
                _ => "other".into(),
            });
        }
        out
    }

    struct Rig {
        lines: UnboundedSender<AgentLine>,
        sent: UnboundedReceiver<ClientLine>,
        events: UnboundedReceiver<AgentEvent>,
        commands: UnboundedSender<Command>,
        host: Rc<RemoteHost>,
    }

    /// A connection whose far end is the test, with `script` as the (unused) command.
    fn rig_with(script: &str) -> (Conn, Wires, Rig) {
        let child = Link::new(script.into(), None).process().spawn().unwrap();
        let (lines_tx, lines) = unbounded_channel();
        let (out, sent) = unbounded_channel();
        let conn = Conn { child, lines, out, detached: Rc::new(Cell::new(false)), backlog: VecDeque::new() };
        let host = RemoteHost::new(HostInfo::default());
        let (replies_tx, replies) = unbounded_channel();
        let (commands_tx, commands) = unbounded_channel();
        let (events, events_rx) = unbounded_channel();
        let wires = Wires { host: host.clone(), adapter: ClientAdapter::new(replies_tx), replies, commands, events };
        (conn, wires, Rig { lines: lines_tx, sent, events: events_rx, commands: commands_tx, host })
    }

    fn rig() -> (Conn, Wires, Rig) {
        rig_with("exec sleep 30")
    }

    async fn asked(
        events: &mut UnboundedReceiver<AgentEvent>,
    ) -> (Vec<AskQuestion>, tokio::sync::oneshot::Sender<Option<Vec<Answer>>>) {
        loop {
            if let AgentEvent::Ask { questions, reply } = within(events.recv()).await {
                return (questions, reply);
            }
        }
    }

    fn question() -> AskQuestion {
        AskQuestion {
            question: "q?".into(),
            context: None,
            header: None,
            options: Vec::new(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: true,
        }
    }

    #[test]
    fn connect_sends_the_hello_returns_the_hosts_facts_and_shows_stderr_as_notices() {
        local(async {
            let dir = mu_testutil::tmp();
            let file = dir.join("hello");
            let answer = to_line(&hello(WIRE));
            let script = format!(
                "read l; printf '%s' \"$l\" > '{}'; echo early >&2; printf '%s\\n' '{answer}'; echo late >&2; exec sleep 30",
                file.display()
            );
            let (tx, mut notices) = unbounded_channel();
            let join = Join { reconnect: true, take: true };
            let Ok((_conn, info)) = connect(&Link::new(script, None), &tx, &who(), join).await else {
                panic!("refused")
            };
            assert_eq!((info.home, info.cwd), (PathBuf::from("/h"), PathBuf::from("/work")));
            let sent = from_line::<ClientLine>(&std::fs::read_to_string(&file).unwrap()).unwrap();
            let ClientLine::Hello { wire, version, reconnect, host, client, take } = sent else {
                panic!("not a hello")
            };
            assert_eq!((wire, version.as_str(), reconnect, take), (WIRE, env!("MU_VERSION"), true, true));
            assert_eq!((host.as_str(), client.as_str()), ("h", "c"));
            assert_eq!(within(notices.recv()).await, "early", "kept while the hello was awaited, then shown");
            assert_eq!(within(notices.recv()).await, "late");
        });
    }

    #[test]
    fn another_clients_session_is_refused_as_busy_with_who_and_since_when() {
        local(async {
            let busy = AgentLine::Busy { host: "alpha".into(), since: 42 };
            match refused(&link(&busy, "true")).await {
                Refused::Busy { host, since } => assert_eq!((host.as_str(), since), ("alpha", 42)),
                Refused::Failed(e) => panic!("failed: {e}"),
            }
        });
    }

    #[test]
    fn an_agents_error_a_wire_mismatch_and_other_streams_are_failures_with_their_reasons() {
        local(async {
            let e = failed(refused(&link(&AgentLine::Error("nope".into()), "true")).await);
            assert_eq!(e, "nope");

            let e = failed(refused(&link(&hello(WIRE + 1), "true")).await);
            let want =
                format!("the agent speaks wire {}, this mu wire {WIRE}: use the same mu on both sides", WIRE + 1);
            assert_eq!(e, want);

            let facts = AgentLine::Hello { wire: WIRE, version: "x".into(), host: json!(5) };
            let e = failed(refused(&link(&facts, "true")).await);
            assert!(e.starts_with("the agent's host facts are unreadable"), "{e}");

            let push = AgentLine::Pushed { name: "a".into(), data: json!(1) };
            let e = failed(refused(&link(&push, "true")).await);
            assert!(e.ends_with("is not an agent's stream"), "{e}");
        });
    }

    #[test]
    fn a_link_that_ends_without_an_agents_answer_fails_with_its_stderr_or_a_fallback() {
        local(async {
            let e = failed(refused(&Link::new("read _l; echo 'no agent here' >&2; exit 3".into(), None)).await);
            assert_eq!(e, "no agent here");

            let e = failed(refused(&Link::new("read _l; echo one >&2; echo two >&2; exit 3".into(), None)).await);
            assert_eq!(e, "one\ntwo");

            for script in ["read _l; exit 0", "read _l; echo not-json"] {
                let e = failed(refused(&Link::new(script.into(), None)).await);
                assert_eq!(e, format!("`{script}` ended without an answer from an agent"));
            }
        });
    }

    #[test]
    fn host_calls_before_the_session_match_replies_by_id_and_keep_the_rest_for_it() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            let ahead = |id| AgentLine::HostReply { id, result: Ok(json!("not yours")) };
            rig.lines.send(AgentLine::Pushed { name: "p".into(), data: json!(2) }).unwrap();
            rig.lines.send(ahead(5)).unwrap();
            rig.lines.send(AgentLine::HostReply { id: u64::MAX - 1, result: Err("denied".into()) }).unwrap();
            let mut calls = HostCalls { conn: &mut conn, next: 0 };
            assert_eq!(calls.call("state_status", json!(null)).await, Err("denied".to_string()));
            assert!(matches!(
                rig.sent.recv().await,
                Some(ClientLine::Host { id, call, .. }) if id == u64::MAX - 1 && call == "state_status"
            ));
            rig.lines.send(AgentLine::HostReply { id: u64::MAX - 2, result: Ok(json!("ok")) }).unwrap();
            assert_eq!(calls.call("again", json!(1)).await, Ok(json!("ok")));
            assert!(matches!(rig.sent.recv().await, Some(ClientLine::Host { id, .. }) if id == u64::MAX - 2));
            assert_eq!(conn.backlog.len(), 2, "the push and the stray reply wait for the session");

            let mut pushes = rig.host.pushed().unwrap();
            rig.lines.send(AgentLine::Event(WireEvent::Detached { reason: "r".into() })).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Over));
            assert_eq!(pushes.try_recv().map(|p| p.name).ok().as_deref(), Some("p"), "the backlog is served first");
            assert!(conn.backlog.is_empty());
        });
    }

    #[test]
    fn host_calls_fail_when_the_connection_closes_either_way() {
        local(async {
            let (mut conn, _w, rig) = rig();
            drop(rig.lines);
            let e = HostCalls { conn: &mut conn, next: 0 }.call("x", json!(null)).await.unwrap_err();
            assert_eq!(e, "the agent closed the connection");

            let (mut conn, _w, rig) = self::rig();
            drop(rig.sent);
            let e = HostCalls { conn: &mut conn, next: 0 }.call("x", json!(null)).await.unwrap_err();
            assert_eq!(e, "the connection to the agent is closed");
        });
    }

    #[test]
    fn a_session_brackets_the_catch_up_routes_the_hosts_lines_and_ends_on_detached() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            rig.host.connect(conn.out.clone());
            let Call::Pending(call) = rig.host.call("skills", json!(1)) else { panic!("not pending") };
            let Some(ClientLine::Host { id, .. }) = rig.sent.recv().await else { panic!("no host line") };
            let mut tunnel = rig.host.tunnel("s").unwrap();
            let Some(ClientLine::TunnelOpen { id: tunnel_id, .. }) = rig.sent.recv().await else { panic!("no open") };
            let mut pushes = rig.host.pushed().unwrap();

            let send = |l| rig.lines.send(l).unwrap();
            send(notice_line("a"));
            send(AgentLine::Event(WireEvent::Pending { ids: vec![] }));
            send(AgentLine::Event(WireEvent::CaughtUp));
            send(notice_line("b"));
            send(AgentLine::HostReply { id, result: Ok(json!("r")) });
            send(AgentLine::Pushed { name: "p".into(), data: json!(2) });
            send(AgentLine::TunnelLine { id: tunnel_id, line: "t".into() });
            send(AgentLine::TunnelClose { id: tunnel_id, error: Some("gone".into()) });
            send(AgentLine::Error("oops".into()));
            send(AgentLine::Hello { wire: WIRE, version: "x".into(), host: json!(null) });
            send(AgentLine::Event(WireEvent::Detached { reason: "taken".into() }));
            send(notice_line("never"));

            assert!(matches!(session(&mut conn, &mut w).await, End::Over));
            assert_eq!(
                drain(&mut rig.events),
                ["replay:true", "a", "replay:false", "b", "error:oops", "taken", "exit"],
                "Replay brackets the catch-up; Detached says why, then exits"
            );
            assert_eq!(call.await, Ok(json!("r")));
            assert_eq!(pushes.try_recv().map(|p| p.data).ok(), Some(json!(2)));
            assert!(matches!(tunnel.rx.recv().await, Some(mu_tui::host::TunnelIn::Line(l)) if l == "t"));
            assert!(matches!(tunnel.rx.recv().await, Some(mu_tui::host::TunnelIn::Closed(Some(e))) if e == "gone"));
        });
    }

    #[test]
    fn a_session_forwards_commands_and_answers_and_ends_when_the_ui_or_the_link_does() {
        local(async {
            let (mut conn, mut w, mut rig) = rig();
            let (end, ()) = tokio::join!(session(&mut conn, &mut w), async {
                rig.commands.send(Command::Retry).unwrap();
                assert!(matches!(
                    rig.sent.recv().await,
                    Some(ClientLine::Command(WireCommand::Command(Command::Retry)))
                ));
                rig.lines.send(AgentLine::Event(WireEvent::Ask { id: 3, questions: vec![question()] })).unwrap();
                assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
                let AgentEvent::Ask { reply, .. } = within(rig.events.recv()).await else { panic!("no ask") };
                reply.send(Some(vec![Answer::Skipped])).unwrap();
                let Some(ClientLine::Command(WireCommand::Answer { id, answers })) = rig.sent.recv().await else {
                    panic!("no answer line")
                };
                assert_eq!((id, answers.map(|a| a.len())), (3, Some(1)));
                rig.lines.send(AgentLine::Event(WireEvent::Event(AgentEvent::Exit))).unwrap();
            });
            assert!(matches!(end, End::Over), "the agent's Exit ends it for good");
            assert_eq!(drain(&mut rig.events), ["exit"]);

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.commands);
            assert!(matches!(session(&mut conn, &mut w).await, End::Over), "the UI is gone");

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.lines);
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost), "the stream ended");

            let (mut conn, mut w, rig) = self::rig();
            drop(rig.sent);
            rig.commands.send(Command::Retry).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost), "the writer is gone");
        });
    }

    #[test]
    fn what_a_command_wrote_before_it_ended_is_still_delivered_as_the_connection_is_lost() {
        local(async {
            let (mut conn, mut w, mut rig) = rig_with("exit 0");
            rig.lines.send(notice_line("last words")).unwrap();
            rig.lines.send(AgentLine::Event(WireEvent::CaughtUp)).unwrap();
            assert!(matches!(session(&mut conn, &mut w).await, End::Lost));
            let seen = drain(&mut rig.events);
            assert_eq!(seen.first().map(String::as_str), Some("replay:true"));
            assert!(seen.iter().any(|s| s == "last words"), "{seen:?}");
        });
    }

    #[test]
    fn drive_ends_for_good_after_a_detach_and_leaves_the_host_unconnected() {
        local(async {
            let (conn, w, mut rig) = rig();
            conn.detached.set(true);
            drop(rig.lines);
            let (notices, _kept) = unbounded_channel();
            let host = rig.host.clone();
            drive(link(&AgentLine::Error("unused".into()), "true"), who(), conn, w, notices).await;
            assert_eq!(drain(&mut rig.events), ["replay:true", "exit"]);
            assert!(matches!(host.call("x", json!(null)), Call::Ready(Err(e)) if e.contains("not connected")));
        });
    }

    #[test]
    fn a_lost_connection_is_said_and_retried_with_a_doubling_pause_and_commands_wait() {
        local(async {
            let (conn, w, mut rig) = rig();
            drop(rig.lines);
            let (notices, mut kept) = unbounded_channel();
            let command = "read _l; echo boom >&2; exit 3";
            let driven = tokio::task::spawn_local(drive(Link::new(command.into(), None), who(), conn, w, notices));

            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Replay(true)));
            assert_eq!(notice(&mut rig.events).await, "connection lost; reconnecting in 1s (Ctrl-C quits)");
            rig.commands.send(Command::Retry).unwrap();
            assert_eq!(notice(&mut rig.events).await, "not connected: waiting to reconnect");
            assert_eq!(within(kept.recv()).await, "boom", "the failed attempt's reason is a notice");
            assert_eq!(notice(&mut rig.events).await, "connection lost; reconnecting in 2s (Ctrl-C quits)");

            rig.commands.send(Command::Exit).unwrap();
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Exit));
            driven.await.unwrap();
        });
    }

    #[test]
    fn a_busy_answer_on_reconnect_asks_and_takes_the_session_only_on_take_it_over() {
        local(async {
            let dir = mu_testutil::tmp();
            let file = dir.join("hellos");
            let busy = to_line(&AgentLine::Busy { host: "alpha".into(), since: 42 });
            let script = format!("read l; echo \"$l\" >> '{}'; printf '%s\\n' '{busy}'", file.display());
            let (conn, w, mut rig) = rig();
            drop(rig.lines);
            let (notices, _kept) = unbounded_channel();
            let driven = tokio::task::spawn_local(drive(Link::new(script, None), who(), conn, w, notices));

            let (questions, reply) = asked(&mut rig.events).await;
            let q = &questions[0];
            assert!(q.question.starts_with("alpha has this session since "), "{}", q.question);
            assert!(q.question.ends_with(": take it over, or quit?"));
            assert_eq!(q.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), ["Take it over", "Quit"]);
            assert_eq!((q.recommended, q.confirm), (Some(1), true));

            rig.commands.send(Command::Retry).unwrap();
            assert_eq!(notice(&mut rig.events).await, "answer the question above first");
            reply.send(Some(vec![Answer::Options(vec!["Take it over".into()])])).unwrap();

            let (_, reply) = asked(&mut rig.events).await;
            reply.send(Some(vec![Answer::Options(vec!["Quit".into()])])).unwrap();
            assert!(matches!(within(rig.events.recv()).await, AgentEvent::Exit));
            driven.await.unwrap();

            let text = std::fs::read_to_string(&file).unwrap();
            let hellos: Vec<_> = text.lines().map(|l| from_line::<ClientLine>(l).unwrap()).collect();
            let flags: Vec<_> = hellos
                .iter()
                .map(|h| match h {
                    ClientLine::Hello { reconnect, take, .. } => (*reconnect, *take),
                    _ => panic!("not a hello"),
                })
                .collect();
            assert_eq!(
                flags,
                [(true, false), (true, true)],
                "the first reconnect leaves the session, the second takes it"
            );
        });
    }

    #[test]
    fn since_is_a_time_of_day_today_and_a_date_and_time_otherwise() {
        let now = jiff::Timestamp::now().as_second();
        let today = since_text(now);
        assert_eq!((today.len(), today.as_bytes()[2]), (5, b':'), "{today}");
        let old = since_text(86_400 * 365);
        assert_eq!((old.len(), old.as_bytes()[4]), (16, b'-'), "{old}");
        assert_eq!(since_text(i64::MAX), "an unknown time");
    }
}
