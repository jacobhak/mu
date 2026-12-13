//! The terminal UI as a client of a `mu agent` that a `Link` reaches: the shell command of
//! `mu --attach COMMAND`, or of a take-over's nested client. The protocol half (connect, session, the
//! reconnecting driver) is `mu_front::attach`; this is the terminal half: asking on the plain terminal
//! before the UI draws, and the first connect.

use anyhow::{Result, bail};
use mu_base::config::Configs;
use mu_base::wire::{ClientAdapter, Role};
use mu_common::{paths, text::sh_quote};
pub use mu_front::attach::Link;
use mu_front::attach::{Join, Refused, Who, Wires, connect, drive, settle_state, since_text};
use mu_front::mcp::cmd::split_words;
use mu_front::unlock::Terminal;
use mu_tui::host::remote::RemoteHost;
use mu_tui::host::{Host, HostInfo};
use std::path::Path;
use std::rc::Rc;
use tokio::sync::mpsc::unbounded_channel;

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

fn same_program(actual: &str, configured: &Path) -> bool {
    let actual = Path::new(actual);
    if !actual.is_absolute() {
        return false;
    }
    let configured = if configured.components().count() == 1 {
        let Some(path) = std::env::var_os("PATH") else { return false };
        let Some(p) = std::env::split_paths(&path).map(|dir| dir.join(configured)).find(|p| p.is_file()) else {
            return false;
        };
        p
    } else {
        configured.to_path_buf()
    };
    actual == configured.as_path()
        || actual.canonicalize().ok().is_some_and(|p| configured.canonicalize().ok() == Some(p))
}

/// Recognize only the literal attach commands emitted by local moves and configured mu-remote sources.
/// Splitting shell words alone would also accept expansion, continuations and other shell syntax.
fn move_source(command: &str, mu: &Path, sources: &[Vec<String>]) -> Option<String> {
    let words = split_words(command).ok()?;
    let [program, verb, third, id] = words.as_slice() else { return None };
    if id.starts_with('-') || !mu_session::session::list::valid_id(id) {
        return None;
    }
    let p = sh_quote(program);
    if verb == "attach" && third == "--stdio" && command == format!("{p} attach --stdio {id}") {
        return same_program(program, mu).then(|| "local".into());
    }
    if verb != "connect" || third == "local" || mu_front::migration::validate(third, id, "local").is_err() {
        return None;
    }
    let (name, id) = (sh_quote(third), sh_quote(id));
    if command != format!("{p} connect {name} {id}") && command != format!("{p} 'connect' {name} {id}") {
        return None;
    }
    sources
        .iter()
        .any(|args| {
            matches!(args.as_slice(), [exe, rows, ..] if rows == "rows"
            && Path::new(exe).file_name().is_some_and(|name| name == "mu-remote")
            && same_program(program, Path::new(exe)))
        })
        .then(|| third.clone())
}

/// Runs the UI over `link`; `pick_session` opens the session picker (of the agent's sessions) first.
pub fn run(link: Link, pick_session: bool) -> Result<i32> {
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        bail!("mu: interactive mode needs a terminal; use -p");
    }
    let cfgs = Configs::load();
    let source =
        paths::self_exe().ok().and_then(|exe| move_source(&link.command, &exe, &cfgs.mu.sessions.effective_sources()));
    let rt = mu_base::runtime::current_thread_runtime()?;
    let local = tokio::task::LocalSet::new();
    let who = Who {
        host: mu_common::host::name(),
        client: uuid::Uuid::new_v4().to_string(),
        version: env!("MU_VERSION").into(),
    };
    let outcome = local.block_on(&rt, async move {
        let (notice_tx, notice_rx) = unbounded_channel::<String>();
        let mut join = Join {
            reconnect: false,
            take: false,
            role: Role::Control,
            attend: true,
            host_only: false,
            history: mu_base::wire::History::All,
        };
        let (first, info): (_, HostInfo) = loop {
            match connect(&link, &notice_tx, &who, join).await {
                Ok(c) => break c,
                Err(Refused::Failed(e)) => bail!("{e}"),
                Err(Refused::Wire(m)) => bail!("{m}"),
                Err(Refused::Busy { host, since }) => {
                    if join.take || !ask_key(&host, since)? {
                        return Ok(mu_tui::app::RunOutcome::Exit(0));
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
        let wires = Wires {
            secrets: None,
            host: host.clone(),
            adapter: ClientAdapter::new(replies_tx),
            replies,
            commands,
            events,
        };
        tokio::task::spawn_local(drive(link, who, first, wires, notice_tx));
        let host: Rc<dyn Host> = host;
        Ok(mu_tui::app::run(mu_tui::app::AppInit {
            host,
            move_source: source,
            cmd_tx,
            ev_rx,
            notice_rx,
            cwd: info.cwd,
            pick_session,
            theme: cfgs.mu.theme.clone(),
            keys: cfgs.mu.keys.clone(),
            notify: cfgs.omp.completion.notify,
            switches: cfgs.mu.notify,
            hide_thinking: cfgs.hide_thinking_block(),
            smooth_streaming: cfgs.smooth_streaming(),
            display: cfgs.mu.display,
            status_levels: cfgs.mu.status,
            hyperlinks: cfgs.mu.display.hyperlinks,
            github: cfgs.mu.github.enabled,
        })
        .await)
    });
    drop(local);
    drop(rt);
    super::finish_tui(outcome?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_recognizes_local_relocation_attach_on_this_executable_only() {
        let mu = Path::new("/bin dir/mu");
        let command = "'/bin dir/mu' attach --stdio session-1";
        assert_eq!(move_source(command, mu, &[]).as_deref(), Some("local"));
        assert!(move_source(command, Path::new("/other/mu"), &[]).is_none());
        assert!(move_source("'/bin dir/mu' attach --socket /some/socket", mu, &[]).is_none());
    }

    #[test]
    fn move_recognizes_both_named_remote_launch_forms_but_not_arbitrary_pipes() {
        let mu = Path::new("/bin/mu");
        let sources = vec![vec!["/bin/mu-remote".into(), "rows".into()]];
        for command in ["'/bin/mu-remote' connect 'buildbox' 'abc'", "'/bin/mu-remote' 'connect' 'buildbox' 'abc'"] {
            assert_eq!(move_source(command, mu, &sources).as_deref(), Some("buildbox"));
            assert!(move_source(command, mu, &[]).is_none());
        }
        for command in [
            "'/unconfigured/mu-remote' connect 'buildbox' 'abc'",
            "'/bin/mu-remote' connect 'buildbox' 'abc'; other",
            "\"/bin/mu-remote\" connect \"$TARGET\" 'abc'",
            "ssh a mu attach --stdio abc",
        ] {
            assert!(move_source(command, mu, &sources).is_none(), "{command}");
        }
    }
}
