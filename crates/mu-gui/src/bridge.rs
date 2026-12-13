//! The bridge between one session and the app: the attach machinery of mu-front (`connect`, `drive`,
//! `RemoteHost`) is `!Send` and wants a current-thread runtime, as `src/run/attach.rs::run` gives it on
//! the terminal's thread. Here every session is a task on the app's one I/O thread (`io.rs`) that owns all of it,
//! and the app talks to that task through `Send` channels, so GPUI's thread never blocks on the agent.
//!
//! In: `SessionIn` (commands, host calls) through `Session::input` or `HostProxy`. Out: `SessionOut`
//! from `Session::output`, which the app drains in a foreground task into the session's entity.
//! The reply handles inside `AgentEvent::Ask` and its kin are `Send` and cross as they are: a task on the
//! session's thread waits for each and sends the answer on.

use mu_base::events::{AgentEvent, Command};
use mu_base::wire::{ClientAdapter, History, Role, WireMismatch};
use mu_front::attach::{Link, Opened, SecretAsk, Who, Wires, drive, open};
use mu_front::host::remote::RemoteHost;
use mu_front::host::{Answer, Host, HostInfo, Pushed, Reply};
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

use crate::ux;

/// What the app sends to the session's thread.
pub enum SessionIn {
    Command(Command),
    /// A call to the agent's host (`mu_front::host::Host::call`); `reply` gets the answer.
    HostCall {
        name: String,
        args: Value,
        reply: oneshot::Sender<Reply>,
    },
}

/// What the session's thread sends back.
#[allow(clippy::large_enum_variant)] // almost every message is an event: boxing them all would only add allocations
pub enum SessionOut {
    /// The first connection is made: what the host told, which start-up calls may now ask about.
    Connected(HostInfo),
    Event(AgentEvent),
    /// A passphrase the unlock flow wants; the app asks without echo and answers on `reply`.
    Secret(SecretAsk),
    Notice(String),
    /// A value the host pushed (a tail update, a sign-in URL).
    Pushed(Pushed),
    /// The last message: nothing follows, and the thread is gone.
    Ended(Ended),
}

pub enum Ended {
    /// The agent exited, the client detached, the app closed the session, or the user declined to take
    /// over a session another client has.
    Over,
    /// No connection was made, and why.
    Failed(String),
    /// No connection was made: the agent and this app share no wire.
    Wire(WireMismatch),
}

/// Host calls from any thread: each is a `SessionIn::HostCall`, answered when the agent replies.
#[derive(Clone)]
pub struct HostProxy(UnboundedSender<SessionIn>);

impl HostProxy {
    /// A proxy for calls sent on `input`, which something answers (a session's thread, a host connection's).
    pub fn new(input: UnboundedSender<SessionIn>) -> Self {
        Self(input)
    }
    pub async fn call(&self, name: &str, args: Value) -> Reply {
        crate::guard::host_send();
        let (reply, answer) = oneshot::channel();
        let call = SessionIn::HostCall { name: name.into(), args, reply };
        if self.0.send(call).is_err() {
            return Err(GONE.into());
        }
        answer.await.unwrap_or_else(|_| Err(GONE.into()))
    }
}

const GONE: &str = "the session has ended";

/// The app's end of a session. Dropping it closes the session: the thread leaves the agent's
/// connection, and the agent keeps running unless it was told to exit.
pub struct Session {
    client_id: Option<String>,
    input: UnboundedSender<SessionIn>,
    output: UnboundedReceiver<SessionOut>,
}

impl Session {
    /// Starts the thread, which connects to the agent behind `link` at once, as its controller.
    #[cfg(test)]
    pub fn start(link: Link) -> std::io::Result<Self> {
        Self::start_as(link, Role::Control)
    }

    /// An in-memory session whose sent commands and host calls arrive on the returned receiver.
    #[cfg(test)]
    pub(crate) fn channel() -> (Self, UnboundedReceiver<SessionIn>) {
        let (input, in_rx) = unbounded_channel();
        let (_out, output) = unbounded_channel();
        (Self { client_id: None, input, output }, in_rx)
    }

    /// `start` with the role the connection asks for: an agent the app started or took is controlled, one it
    /// only looks at is observed (a command then asks to take control first).
    pub fn start_as(link: Link, role: Role) -> std::io::Result<Self> {
        Self::start_with(link, role, History::Recent(mu_front::limits::CATCHUP_BYTES))
    }

    /// Connects as controller and immediately takes control from any existing controller (after the UI already confirmed).
    pub fn start_taking(link: Link) -> std::io::Result<Self> {
        Self::start_with_take(link, Role::Control, History::Recent(mu_front::limits::CATCHUP_BYTES), true)
    }

    /// `start_as` asking the agent for `history`: `History::None` follows the agent without its conversation.
    pub fn start_with(link: Link, role: Role, history: History) -> std::io::Result<Self> {
        Self::start_with_take(link, role, history, false)
    }

    fn start_with_take(link: Link, role: Role, history: History, take: bool) -> std::io::Result<Self> {
        let (input, in_rx) = unbounded_channel();
        let (out, output) = unbounded_channel();
        let who = Who {
            host: mu_common::host::name(),
            client: uuid::Uuid::new_v4().to_string(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let client_id = Some(who.client.clone());
        crate::io::connect(move || run(link, who, role, history, take, in_rx, out))?;
        Ok(Self { client_id, input, output })
    }

    /// The id the bridge sends in its first hello and on every reconnect.
    pub fn client_id(&self) -> Option<&str> {
        self.client_id.as_deref()
    }

    pub fn send(&self, c: Command) -> bool {
        crate::guard::host_send();
        self.input.send(SessionIn::Command(c)).is_ok()
    }

    pub fn host(&self) -> HostProxy {
        HostProxy(self.input.clone())
    }

    /// Resolves once the bridge has finished and released the connection.
    pub async fn closed(&self) {
        self.input.closed().await;
    }

    /// The session's output, once: the caller drains it (a GPUI task does). Later calls get a closed receiver.
    pub fn take_output(&mut self) -> UnboundedReceiver<SessionOut> {
        std::mem::replace(&mut self.output, unbounded_channel().1)
    }
}

async fn run(
    link: Link,
    who: Who,
    role: Role,
    history: History,
    take: bool,
    mut input: UnboundedReceiver<SessionIn>,
    out: UnboundedSender<SessionOut>,
) {
    let ended = serve(link, who, role, history, take, &mut input, &out).await;
    ux::gone::send(out.send(SessionOut::Ended(ended)));
}

async fn serve(
    link: Link,
    who: Who,
    role: Role,
    history: History,
    take: bool,
    input: &mut UnboundedReceiver<SessionIn>,
    out: &UnboundedSender<SessionOut>,
) -> Ended {
    let (notice_tx, mut notices) = unbounded_channel::<String>();
    let (cmd_tx, mut commands) = unbounded_channel();
    let (events, mut ev_rx) = unbounded_channel();
    let (secrets, mut secrets_rx) = unbounded_channel::<SecretAsk>();

    // The first connection may ask (take the session over? a passphrase?), so the app hears events and
    // answers them while it is made.
    let (first, info) = {
        let opening = open(&link, &who, &notice_tx, &events, &secrets, &mut commands, (role, history, take));
        tokio::pin!(opening);
        loop {
            tokio::select! {
                opened = &mut opening => match opened {
                    Opened::Ready(conn, info) => break (conn, info),
                    Opened::Declined => return Ended::Over,
                    Opened::Failed(why) => return Ended::Failed(why),
                    Opened::Wire(mismatch) => return Ended::Wire(mismatch),
                },
                message = input.recv() => match message {
                    None => return Ended::Over,
                    Some(SessionIn::Command(c)) => {
                        ux::gone::send(cmd_tx.send(c));
                    }
                    Some(SessionIn::HostCall { reply, .. }) => {
                        ux::gone::reply(reply.send(Err("not connected to the agent yet".into())));
                    }
                },
                Some(e) = ev_rx.recv() => {
                    if out.send(SessionOut::Event(e)).is_err() {
                        return Ended::Over;
                    }
                }
                Some(s) = secrets_rx.recv() => {
                    if out.send(SessionOut::Secret(s)).is_err() {
                        return Ended::Over;
                    }
                }
                Some(n) = notices.recv() => {
                    if out.send(SessionOut::Notice(n)).is_err() {
                        return Ended::Over;
                    }
                }
            }
        }
    };
    let host = RemoteHost::new(info.clone());
    // The UI asks the host for start-up facts at once; the driver would connect it too late.
    host.connect(first.out.clone());
    let mut pushed = host.pushed();
    let (replies_tx, replies) = unbounded_channel();
    let wires = Wires {
        secrets: Some(secrets),
        host: host.clone(),
        adapter: ClientAdapter::with_home(replies_tx, link.home.clone()),
        replies,
        commands,
        events,
    };
    let driver = tokio::task::spawn_local(drive(link, who, *first, wires, notice_tx));
    if out.send(SessionOut::Connected(info)).is_err() {
        return Ended::Over;
    }

    // Any send to the app failing means its end is gone (the session was closed): the loop ends, and so does the
    // connection.
    loop {
        tokio::select! {
            message = input.recv() => match message {
                None => break,
                Some(SessionIn::Command(c)) => {
                    ux::gone::send(cmd_tx.send(c));
                }
                Some(SessionIn::HostCall { name, args, reply }) => match host.call(&name, args) {
                    Answer::Ready(r) => {
                        ux::gone::reply(reply.send(r));
                    }
                    Answer::Pending(answer) => {
                        tokio::task::spawn_local(async move {
                            ux::gone::reply(reply.send(answer.await));
                        });
                    }
                },
            },
            event = ev_rx.recv() => match event {
                Some(e) => {
                    if out.send(SessionOut::Event(e)).is_err() {
                        break;
                    }
                }
                None => break,
            },
            Some(s) = secrets_rx.recv() => {
                if out.send(SessionOut::Secret(s)).is_err() {
                    break;
                }
            }
            Some(p) = recv(&mut pushed) => {
                if out.send(SessionOut::Pushed(p)).is_err() {
                    break;
                }
            }
            Some(n) = notices.recv() => {
                if out.send(SessionOut::Notice(n)).is_err() {
                    break;
                }
            }
        }
    }
    // The app closing the session ends the driver by closing its commands; its last events are kept (and dropped
    // with the rest when the app's end is gone: the sends below then fail, which is why they are not checked).
    drop(cmd_tx);
    // gate: allow(swallowed-error) the driver's own end carries nothing the app needs: what it had to say came through the channels
    let _ = driver.await;
    while let Ok(e) = ev_rx.try_recv() {
        ux::gone::send(out.send(SessionOut::Event(e)));
    }
    // gate: allow(swallowed-error) an empty or ended stream is the end of the drain
    while let Some(p) = pushed.as_mut().and_then(|rx| rx.try_recv().ok()) {
        ux::gone::send(out.send(SessionOut::Pushed(p)));
    }
    while let Ok(s) = secrets_rx.try_recv() {
        ux::gone::send(out.send(SessionOut::Secret(s)));
    }
    while let Ok(n) = notices.try_recv() {
        ux::gone::send(out.send(SessionOut::Notice(n)));
    }
    Ended::Over
}

#[cfg(test)]
mod tests;

/// The next pushed value, or never when there is no stream (or it has ended).
async fn recv(pushed: &mut Option<UnboundedReceiver<Pushed>>) -> Option<Pushed> {
    match pushed {
        Some(rx) => match rx.recv().await {
            Some(p) => Some(p),
            None => {
                *pushed = None;
                std::future::pending().await
            }
        },
        None => std::future::pending().await,
    }
}
