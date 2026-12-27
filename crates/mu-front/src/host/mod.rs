//! What a front end asks of the machine the agent runs on, which it holds as a `Host` and calls by name
//! with JSON arguments, which is also the wire form of a remote client.
//!
//! A call usually answers at once (`Answer::Ready`) from a host in this process; a slow one (a network
//! call, a program) or any call to a remote host is `Answer::Pending`, and the front end handles the reply
//! as it handles every result of background work.
//!
//! A surface (one row of the host-state inventory) is one module under this one: its argument and reply
//! types (plain serde data, never an `Rc`, a handle or a `'static` definition) and a name constant per
//! call. The handlers live with the host that answers.
//!
//! Values the host sends unasked arrive as `Pushed`.

pub mod agent_defaults;
pub mod agent_message;
pub mod chatgpt;
pub mod complete;
pub mod completion;
pub mod context;
pub mod credential;
pub mod custom;
pub mod cwd;
pub mod dependencies;
pub mod diagnostics;
pub mod endpoint;
pub mod files;
pub mod gateway_login;
pub mod github;
pub mod history;
pub mod images;
pub mod keys;
pub mod mcp;
pub mod mcp_login;
pub mod memory;
pub mod models;
pub mod onboarding;
pub mod permissions;
pub mod plans;
pub mod remote;
pub mod remotes;
pub mod review;
pub mod schedule;
pub mod sessions;
pub mod startup;
pub mod state;
pub mod usage;
pub mod web;
pub mod work_inspection;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

pub type Reply = Result<Value, String>;

/// The outcome of one call.
pub enum Answer {
    Ready(Reply),
    Pending(Pin<Box<dyn Future<Output = Reply>>>),
}

/// A value the host sends without being asked (a tail update, a sign-in URL): a name and its data.
pub struct Pushed {
    pub name: String,
    pub data: Value,
}

/// What the host tells a client once, when it connects.
#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
pub struct HostInfo {
    /// `$HOME` on the host, used to shorten host paths on screen.
    pub home: PathBuf,
    /// The profile's home directory on the host.
    pub profile_home: PathBuf,
    pub tmp: PathBuf,
    pub cwd: PathBuf,
    /// The profile name on the host (`MU_PROFILE`), shown in the status line.
    #[serde(default)]
    pub profile: Option<String>,
}

/// The host's home directory, to show a path under it as `~`.
pub fn host_home(info: &HostInfo) -> Option<String> {
    Some(info.home.display().to_string()).filter(|h| !h.is_empty())
}

pub fn host_tmp(info: &HostInfo) -> PathBuf {
    info.tmp.clone()
}

pub fn host_profile(info: &HostInfo) -> Option<String> {
    info.profile.clone().filter(|p| !p.is_empty())
}

/// What comes back through a tunnel to another agent on the host.
pub enum TunnelIn {
    Line(String),
    /// The other end closed it, or it could not be opened (the reason).
    Closed(Option<String>),
}

/// A line-for-line pipe to the socket of another agent on the host, carried by the connection to this one.
pub struct Tunnel {
    id: u64,
    out: UnboundedSender<mu_base::wire::ClientLine>,
    pub rx: UnboundedReceiver<TunnelIn>,
}

impl Tunnel {
    pub fn new(id: u64, out: UnboundedSender<mu_base::wire::ClientLine>, rx: UnboundedReceiver<TunnelIn>) -> Self {
        Self { id, out, rx }
    }

    pub fn send(&self, line: String) {
        let _ = self.out.send(mu_base::wire::ClientLine::TunnelLine { id: self.id, line });
    }

    pub fn close(&self) {
        let _ = self.out.send(mu_base::wire::ClientLine::TunnelClose { id: self.id });
    }
}

pub trait Host {
    fn info(&self) -> &HostInfo;
    /// Opens a tunnel to the agent of `session` on the host: only a remote host has one.
    fn tunnel(&self, _session: &str) -> Result<Tunnel, String> {
        Err("not attached to an agent".into())
    }
    /// The host is on another machine: programs that take the terminal run there, not here.
    fn is_remote(&self) -> bool {
        false
    }
    fn call(&self, name: &str, args: Value) -> Answer;
    /// A file the agent offered for editing (a plan under review): `read_file` and `write_file` answer
    /// for it from now on. A host on another machine keeps its own list, so it ignores this.
    fn hand_out(&self, _path: &Path) {}
    /// The stream of pushed values. Taken once, by the UI, when it starts.
    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>>;
}

/// Calls the host and waits for the answer: for code that is already async (start-up).
pub async fn call<A: Serialize, R: DeserializeOwned>(host: &dyn Host, name: &str, args: &A) -> Result<R, String> {
    decode(match host.call(name, encode(args)) {
        Answer::Ready(r) => r,
        Answer::Pending(f) => f.await,
    })
}

/// Wraps a host so every call answers later, as a remote host's do: for tests and for loopback runs
/// of the real binary, which then exercise the UI's handling of a reply that is not immediate.
pub struct Deferred<H>(pub H);

impl<H: Host> Host for Deferred<H> {
    fn info(&self) -> &HostInfo {
        self.0.info()
    }

    fn is_remote(&self) -> bool {
        self.0.is_remote()
    }

    fn tunnel(&self, session: &str) -> Result<Tunnel, String> {
        self.0.tunnel(session)
    }

    fn call(&self, name: &str, args: Value) -> Answer {
        match self.0.call(name, args) {
            Answer::Ready(r) => Answer::Pending(Box::pin(async move {
                tokio::task::yield_now().await;
                r
            })),
            pending => pending,
        }
    }

    fn hand_out(&self, path: &Path) {
        self.0.hand_out(path)
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        self.0.pushed()
    }
}

pub fn encode<A: Serialize>(args: &A) -> Value {
    // Argument types are plain data with string keys: serialising them cannot fail.
    serde_json::to_value(args).unwrap_or(Value::Null)
}

pub fn decode<R: DeserializeOwned>(reply: Reply) -> Result<R, String> {
    serde_json::from_value(reply?).map_err(|e| format!("unreadable reply from the host: {e}"))
}

/// Answers a call from a handler that needs no waiting.
pub fn ready<A: DeserializeOwned, R: Serialize>(args: Value, f: impl FnOnce(A) -> Result<R, String>) -> Answer {
    Answer::Ready(
        serde_json::from_value(args).map_err(|e| format!("bad arguments: {e}")).and_then(f).map(|r| encode(&r)),
    )
}

/// Answers a call from a handler that waits (a network call, a child program).
pub fn pending<A: DeserializeOwned, R: Serialize, F: Future<Output = Result<R, String>> + 'static>(
    args: Value,
    f: impl FnOnce(A) -> F,
) -> Answer {
    match serde_json::from_value(args) {
        Ok(a) => {
            let fut = f(a);
            Answer::Pending(Box::pin(async move { fut.await.map(|r| encode(&r)) }))
        }
        Err(e) => Answer::Ready(Err(format!("bad arguments: {e}"))),
    }
}
