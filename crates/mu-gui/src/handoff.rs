//! A second launch of the app hands off to the running one. The running app listens on a unix socket
//! (`Home::gui_socket`, in `<mu home>/gui/`); a new process connects first, sends one JSON line
//! `{"open":{"profile":<name|null>}}`, waits for the answer line `{"ok":true}` (or `{"ok":false,"error":..}`) and
//! exits. When nothing answers, the new process is the app: it takes an exclusive `flock` on `<socket>.lock`, which
//! it holds for as long as it runs, binds the socket (a file in the way that refuses connections was left by a
//! process that died, and is removed; one that is answered is never touched) and serves it on a thread of its own,
//! which passes each request to the UI through a channel. The socket's folder is the user's alone.

use crate::guard;
use crate::ux;
use mu_front::limits::{HANDOFF_LINE_BYTES, HANDOFF_WAIT};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// What a second launch asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub open: Open,
}

/// Open or bring forward a window on `profile`; `None` (no profile named) brings the front window forward.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Open {
    pub profile: Option<String>,
}

impl Request {
    pub fn open(profile: Option<String>) -> Self {
        Self { open: Open { profile } }
    }

    /// The request a line carries; a profile name that is not valid is refused.
    fn decode(line: &str) -> Result<Self, String> {
        let request: Self = serde_json::from_str(line.trim()).map_err(|e| format!("not a launch request: {e}"))?;
        match &request.open.profile {
            Some(p) if !mu_common::paths::valid_profile_name(p) => Err(format!("invalid profile name: {p:?}")),
            _ => Ok(request),
        }
    }
}

/// The running app's answer to a request.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Ack {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl Ack {
    fn line(result: Result<(), String>) -> String {
        let ack = match result {
            Ok(()) => Self { ok: true, error: None },
            Err(error) => Self { ok: false, error: Some(error) },
        };
        // An `Ack` is plain data: it always serializes.
        serde_json::to_string(&ack).unwrap_or_else(|_| r#"{"ok":false}"#.to_string())
    }
}

/// What asking the running app came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Offer {
    /// The running app took the request.
    Handed,
    /// No app listens on the socket (none, or a file a dead one left).
    Absent,
}

/// Whether connecting to a socket failed because nobody listens on it: the file is absent, or a process that died
/// left it.
fn nobody_listens(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused)
}

/// Sends `request` to the app listening on `socket` and waits up to `wait` for its answer. An error means an app
/// may be there and did not take the request (or the socket cannot be tried): starting another would take its
/// socket over.
pub fn offer(socket: &Path, request: &Request, wait: Duration) -> Result<Offer, String> {
    guard::blocking("handing a launch to the running app");
    let mut stream = match UnixStream::connect(socket) {
        Ok(stream) => stream,
        Err(e) if nobody_listens(&e) => return Ok(Offer::Absent),
        Err(e) => return Err(format!("the running app's socket {}: {e}", socket.display())),
    };
    let timeouts = stream.set_read_timeout(Some(wait)).and_then(|()| stream.set_write_timeout(Some(wait)));
    timeouts.map_err(|e| format!("the running app's socket: {e}"))?;
    let line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    writeln!(stream, "{line}").map_err(|e| format!("the running app did not take the request: {e}"))?;
    let mut answer = String::new();
    BufReader::new((&stream).take(HANDOFF_LINE_BYTES))
        .read_line(&mut answer)
        .map_err(|e| format!("the running app did not answer within {wait:?}: {e}"))?;
    match serde_json::from_str::<Ack>(answer.trim()) {
        Ok(Ack { ok: true, .. }) => Ok(Offer::Handed),
        Ok(Ack { error, .. }) => Err(error.unwrap_or_else(|| "the running app refused the request".into())),
        Err(e) => Err(format!("the running app's answer was not understood: {e}")),
    }
}

/// The socket this process listens on and the lock that makes it the only one that binds it: both last as long as
/// this value does.
pub struct Bound {
    listener: UnixListener,
    // gate: allow(ui-thread-io) a handle that is held, nothing is read or written through it
    _lock: std::fs::File,
}

/// The folder of the socket: made when it is not there, and the user's alone. A folder somebody else owns is not
/// used, as that one could answer in the app's place.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    guard::blocking("making the launch socket's folder");
    // SAFETY: `geteuid` reads the process's credentials and cannot fail.
    let me = unsafe { libc::geteuid() };
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::metadata(dir)?;
    if !meta.is_dir() || meta.uid() != me {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} is not a folder of yours", dir.display()),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?; // allow-exec-mode: directory
    }
    Ok(())
}

/// The file that serializes the binds of `socket`.
fn lock_path(socket: &Path) -> PathBuf {
    let mut name = socket.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

/// Takes the lock on `path`, waiting up to `wait` for the process that holds it; `WouldBlock` when it does not let go.
// gate: allow(ui-thread-io) the type in the signature; the body calls `guard::blocking`
fn lock(path: &Path, wait: Duration) -> std::io::Result<std::fs::File> {
    guard::blocking("locking the launch socket");
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path)?;
    let until = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "another launch holds the socket's lock",
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// Binds `socket`. A file that is in the way is removed only when connecting to it is refused or finds nothing:
/// a socket somebody answers on is not ours to take (`AddrInUse`).
fn bind(socket: &Path) -> std::io::Result<UnixListener> {
    guard::blocking("binding the launch socket");
    match UnixListener::bind(socket) {
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => match UnixStream::connect(socket) {
            Err(gone) if nobody_listens(&gone) => {
                // gate: allow(destructive-without-confirmed) refused just now: a socket nobody listens on, left by a process that died
                match std::fs::remove_file(socket) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
                UnixListener::bind(socket)
            }
            _ => Err(e),
        },
        other => other,
    }
}

/// Listens on `socket`, which `offer` found nobody on: the folder is made (and is the user's alone), the lock beside
/// the socket is taken and kept, and the socket is bound and made the user's alone. `WouldBlock` is another
/// launch holding the lock, `AddrInUse` a socket that something answers on: that launch is the app.
pub fn listen(socket: &Path) -> std::io::Result<Bound> {
    guard::blocking("binding the launch socket");
    if let Some(dir) = socket.parent() {
        private_dir(dir)?;
    }
    let lock = lock(&lock_path(socket), HANDOFF_WAIT)?;
    let listener = bind(socket)?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(Bound { listener, _lock: lock })
}

/// How a launch began.
pub enum Start {
    /// A running app took it.
    Handed,
    /// This process is the app and serves the socket.
    Serving(Bound),
    /// This process is the app and cannot serve the socket: why.
    Alone(String),
}

/// Hands the launch to the running app, or becomes the app. A launch that finds the socket taken as it binds (another
/// launch began at the same moment) tries the hand-over once more.
pub fn start(socket: &Path, request: &Request, wait: Duration) -> Result<Start, String> {
    if offer(socket, request, wait)? == Offer::Handed {
        return Ok(Start::Handed);
    }
    match listen(socket) {
        Ok(bound) => Ok(Start::Serving(bound)),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::AddrInUse) => {
            match offer(socket, request, wait)? {
                Offer::Handed => Ok(Start::Handed),
                Offer::Absent => Ok(Start::Alone(e.to_string())),
            }
        }
        Err(e) => Ok(Start::Alone(e.to_string())),
    }
}

/// Answers the connections to `bound` on a thread of its own, passing each request to `requests`. The thread keeps
/// the lock until the process ends.
pub fn serve(bound: Bound, requests: UnboundedSender<Request>) {
    std::thread::spawn(move || {
        // The whole of `bound`: a closure capturing only its listener would drop the lock at once.
        let Bound { listener, _lock } = bound;
        for stream in listener.incoming().flatten() {
            answer(&stream, &requests);
        }
    });
}

/// One connection: its request line is read (within the limits), passed on, and answered.
fn answer(stream: &UnixStream, requests: &UnboundedSender<Request>) {
    let timeouts =
        stream.set_read_timeout(Some(HANDOFF_WAIT)).and_then(|()| stream.set_write_timeout(Some(HANDOFF_WAIT)));
    let mut line = String::new();
    let result = timeouts
        .and_then(|()| BufReader::new(stream.take(HANDOFF_LINE_BYTES)).read_line(&mut line).map(drop))
        .map_err(|e| format!("the request was not read: {e}"))
        .and_then(|()| Request::decode(&line))
        .and_then(|request| requests.send(request).map_err(|_| "the app is quitting".to_string()));
    ux::best_effort(writeln!(&*stream, "{}", Ack::line(result)));
}

/// Removes the socket at quit.
pub fn remove(socket: &Path) {
    guard::blocking("removing the launch socket");
    // gate: allow(destructive-without-confirmed) the app's own socket, made at start and of no use after it
    ux::best_effort(std::fs::remove_file(socket));
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    const WAIT: Duration = Duration::from_secs(5);

    fn socket() -> (mu_testutil::TempDir, std::path::PathBuf) {
        let dir = mu_testutil::tmp();
        let socket = dir.path().join("gui").join("app.sock");
        (dir, socket)
    }

    #[test]
    fn a_request_is_one_json_line_and_a_bad_profile_is_refused() {
        let request = Request::open(Some("work".into()));
        let line = serde_json::to_string(&request).unwrap();
        assert_eq!(line, r#"{"open":{"profile":"work"}}"#);
        assert_eq!(Request::decode(&line), Ok(request));
        assert_eq!(Request::decode(r#"{"open":{"profile":null}}"#), Ok(Request::open(None)));
        assert!(Request::decode(r#"{"open":{"profile":"../x"}}"#).is_err());
        assert!(Request::decode("nonsense").is_err());
        assert_eq!(Ack::line(Ok(())), r#"{"ok":true}"#);
    }

    #[test]
    fn a_launch_is_passed_to_the_listener_and_answered() {
        let (_dir, socket) = socket();
        assert_eq!(offer(&socket, &Request::open(None), WAIT), Ok(Offer::Absent), "nothing listens yet");
        let (tx, mut rx) = unbounded_channel();
        serve(listen(&socket).unwrap(), tx);
        assert_eq!(offer(&socket, &Request::open(Some("work".into())), WAIT), Ok(Offer::Handed));
        assert_eq!(rx.try_recv(), Ok(Request::open(Some("work".into()))));
    }

    #[test]
    fn a_socket_left_by_a_dead_process_is_taken_over() {
        let (_dir, socket) = socket();
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists(), "the file stays when the process dies");
        assert_eq!(offer(&socket, &Request::open(None), WAIT), Ok(Offer::Absent));
        let (tx, mut rx) = unbounded_channel();
        serve(listen(&socket).unwrap(), tx);
        assert_eq!(offer(&socket, &Request::open(None), WAIT), Ok(Offer::Handed));
        assert_eq!(rx.try_recv(), Ok(Request::open(None)));
    }

    #[test]
    fn a_socket_somebody_answers_on_is_never_removed_by_a_bind() {
        let (_dir, socket) = socket();
        let (tx, mut rx) = unbounded_channel();
        serve(listen(&socket).unwrap(), tx);
        // What a launch that lost the race does: bind again without the lock.
        let e = bind(&socket).expect_err("the socket is taken");
        assert_eq!(e.kind(), std::io::ErrorKind::AddrInUse);
        assert_eq!(offer(&socket, &Request::open(None), WAIT), Ok(Offer::Handed), "the running app still answers");
        assert_eq!(rx.try_recv(), Ok(Request::open(None)));
    }

    #[test]
    fn a_second_launch_that_binds_while_the_first_runs_is_refused_and_hands_over() {
        let (_dir, socket) = socket();
        let (tx, mut rx) = unbounded_channel();
        serve(listen(&socket).unwrap(), tx);
        let e = lock(&lock_path(&socket), Duration::from_millis(50)).expect_err("the lock is held");
        assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock);
        assert!(matches!(start(&socket, &Request::open(Some("work".into())), WAIT), Ok(Start::Handed)));
        assert_eq!(rx.try_recv(), Ok(Request::open(Some("work".into()))));
    }

    #[test]
    fn a_launch_that_finds_no_app_becomes_it() {
        let (_dir, socket) = socket();
        assert!(matches!(start(&socket, &Request::open(None), WAIT), Ok(Start::Serving(_))));
    }

    #[test]
    fn only_a_missing_or_refusing_socket_is_an_absent_app() {
        let (dir, _) = socket();
        let file = dir.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        let why = offer(&file.join("app.sock"), &Request::open(None), WAIT).unwrap_err();
        assert!(why.contains("socket"), "{why}");
        assert_eq!(offer(&dir.path().join("none.sock"), &Request::open(None), WAIT), Ok(Offer::Absent));
    }

    #[test]
    fn the_socket_folder_is_the_users_alone_and_one_somebody_else_owns_is_refused() {
        let (_dir, socket) = socket();
        drop(listen(&socket).unwrap());
        let mode = std::fs::metadata(socket.parent().unwrap()).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
        // SAFETY: `geteuid` cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            let why = private_dir(Path::new("/")).unwrap_err();
            assert_eq!(why.kind(), std::io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn an_app_that_refuses_is_an_error_and_not_an_absent_one() {
        let (_dir, socket) = socket();
        let (tx, rx) = unbounded_channel();
        serve(listen(&socket).unwrap(), tx);
        drop(rx);
        let why = offer(&socket, &Request::open(None), WAIT).unwrap_err();
        assert!(why.contains("quitting"), "{why}");
    }

    #[test]
    fn removing_the_socket_leaves_none_to_take_over() {
        let (_dir, socket) = socket();
        drop(listen(&socket).unwrap());
        remove(&socket);
        assert!(!socket.exists());
    }
}
