//! One connection per host to its host process (`mu host --stdio`, see `src/run/host.rs`): the app's way to ask a
//! machine for its models, keys, sign-ins, MCP servers, sessions, files and memory with no session behind the call.
//! A draft tile, the Settings window and the setup panel use it. It starts lazily (the first call that needs it),
//! reconnects with a growing wait when the process goes, and answers a call made while it is down with the reason.
//!
//! Like a session, the host runs on the I/O thread and the app talks to it through channels: `HostProxy::call` in, and
//! `HostOut` back. `HostProxy` is the same façade a session's host is, so call sites do not change.

use crate::bridge::{HostProxy, SessionIn};
use crate::launch;
use crate::ux;
use mu_base::wire::{AgentLine, Role};
use mu_front::attach::{Join, Link, Who, connect};
use mu_front::host::remote::RemoteHost;
use mu_front::host::{Answer, Host, HostInfo, Pushed};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What a host connection tells the app.
pub enum HostOut {
    /// The process answered: what it told, and from here on calls are answered.
    Connected(HostInfo),
    /// The connection is down, and why. The thread connects again after `retry`.
    Lost { why: String, retry: Duration },
    /// A value the host pushed (a sign-in URL, a step).
    Pushed(Pushed),
    /// A line of the process's stderr or a stream the app could not read.
    Notice(String),
}

/// Where a host connection is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostState {
    Connecting,
    Connected,
    Lost(String),
}

/// The app's end of one host connection. Dropping it ends the thread and the process.
pub struct HostConn {
    pub proxy: HostProxy,
    pub state: HostState,
    pub info: Option<HostInfo>,
    _input: UnboundedSender<SessionIn>,
}

/// The first wait before a lost connection is made again, and the longest.
pub const RETRY_FIRST: Duration = Duration::from_secs(1);
pub const RETRY_MAX: Duration = Duration::from_secs(30);

impl HostConn {
    /// The first call on the proxy starts the host process behind `link`.
    pub fn start(link: Link) -> std::io::Result<(Self, UnboundedReceiver<HostOut>)> {
        let (input, in_rx) = unbounded_channel();
        let (out, output) = unbounded_channel();
        crate::io::connect(move || run(link, in_rx, out))?;
        let conn =
            Self { proxy: HostProxy::new(input.clone()), state: HostState::Connecting, info: None, _input: input };
        Ok((conn, output))
    }

    /// A connection the test answers: the calls made on the proxy arrive on the receiver.
    #[cfg(test)]
    pub fn answered() -> (Self, UnboundedReceiver<SessionIn>) {
        let (input, calls) = unbounded_channel();
        let conn =
            Self { proxy: HostProxy::new(input.clone()), state: HostState::Connecting, info: None, _input: input };
        (conn, calls)
    }

    /// A connection nothing answers: every call fails at once, on the caller's thread.
    #[cfg(test)]
    pub fn closed() -> Self {
        let (input, _) = unbounded_channel();
        Self { proxy: HostProxy::new(input.clone()), state: HostState::Connecting, info: None, _input: input }
    }

    /// This machine's host process.
    pub fn local(mu: &launch::Mu) -> std::io::Result<(Self, UnboundedReceiver<HostOut>)> {
        Self::start(launch::host_link(mu))
    }

    /// The connection changed: the state the app shows.
    pub fn on_out(&mut self, out: &HostOut) {
        match out {
            HostOut::Connected(info) => {
                self.state = HostState::Connected;
                self.info = Some(info.clone());
            }
            HostOut::Lost { why, .. } => self.state = HostState::Lost(why.clone()),
            HostOut::Pushed(_) | HostOut::Notice(_) => {}
        }
    }
}

async fn run(link: Link, mut input: UnboundedReceiver<SessionIn>, out: UnboundedSender<HostOut>) {
    serve(link, &mut input, &out).await;
}

/// Answers a call while the host is not there.
fn refuse(message: SessionIn, why: &str) {
    if let SessionIn::HostCall { reply, .. } = message {
        ux::gone::reply(reply.send(Err(why.to_string())));
    }
}

/// Tells the host the client is leaving.
fn detach(out: &UnboundedSender<mu_base::wire::ClientLine>) {
    ux::gone::send(out.send(mu_base::wire::ClientLine::Detach));
}

async fn serve(link: Link, input: &mut UnboundedReceiver<SessionIn>, out: &UnboundedSender<HostOut>) {
    let who = Who {
        host: mu_common::host::name(),
        client: uuid::Uuid::new_v4().to_string(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let Some(call) = input.recv().await else { return };
    let mut first = Some(call);
    let mut wait = RETRY_FIRST;
    loop {
        let (notice_tx, mut notices) = unbounded_channel::<String>();
        let join = Join {
            reconnect: false,
            take: false,
            role: Role::Control,
            attend: false,
            host_only: true,
            history: mu_base::wire::History::All,
            deferred_tools: false,
        };
        let why = match connect(&link, &notice_tx, &who, join).await {
            Ok((mut conn, info)) => {
                wait = RETRY_FIRST;
                let host = RemoteHost::new(info.clone());
                host.connect(conn.out.clone());
                let mut pushed = host.pushed();
                // A send to `out` failing means the app dropped its end: the process ends with its connection.
                if out.send(HostOut::Connected(info)).is_err() {
                    detach(&conn.out);
                    return;
                }
                let ended = loop {
                    tokio::select! {
                        message = async {
                            match first.take() {
                                Some(call) => Some(call),
                                None => input.recv().await,
                            }
                        } => match message {
                            // The app dropped its end: the process ends with its connection.
                            None => {
                                detach(&conn.out);
                                return;
                            }
                            Some(SessionIn::Command(_)) => {}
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
                        line = conn.recv() => match line {
                            None => break "the host ended".to_string(),
                            Some(AgentLine::HostReply { id, result }) => host.reply(id, result),
                            Some(AgentLine::Pushed { name, data }) => host.push(name, data),
                            Some(AgentLine::Error(e)) => {
                                if out.send(HostOut::Notice(e)).is_err() {
                                    detach(&conn.out);
                                    return;
                                }
                            }
                            Some(_) => {}
                        },
                        Some(p) = recv(&mut pushed) => {
                            if out.send(HostOut::Pushed(p)).is_err() {
                                detach(&conn.out);
                                return;
                            }
                        }
                        Some(n) = notices.recv() => {
                            if out.send(HostOut::Notice(n)).is_err() {
                                detach(&conn.out);
                                return;
                            }
                        }
                    }
                };
                host.disconnect();
                // What was pushed last is kept when the app is still there; when it is gone the loop above ended.
                // gate: allow(swallowed-error) an empty or ended stream is the end of the drain
                while let Some(p) = pushed.as_mut().and_then(|r| r.try_recv().ok()) {
                    ux::gone::send(out.send(HostOut::Pushed(p)));
                }
                ended
            }
            Err(refused) => match refused {
                mu_front::attach::Refused::Failed(why) => why,
                mu_front::attach::Refused::Wire(mismatch) => mismatch.to_string(),
                mu_front::attach::Refused::Busy { host, .. } => format!("the host is busy with {host}"),
            },
        };
        if let Some(call) = first.take() {
            refuse(call, &why);
        }
        ux::gone::send(out.send(HostOut::Lost { why: why.clone(), retry: wait }));
        let sleep = tokio::time::sleep(wait);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => break,
                message = input.recv() => match message {
                    None => return,
                    Some(m) => refuse(m, &format!("the host is not connected ({why}); trying again in {} s", wait.as_secs())),
                },
            }
        }
        wait = (wait * 2).min(RETRY_MAX);
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2e::Env;

    fn wait_for<T>(rx: &mut UnboundedReceiver<HostOut>, mut pick: impl FnMut(HostOut) -> Option<T>) -> T {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            match rx.try_recv() {
                Ok(out) => {
                    if let Some(found) = pick(out) {
                        return found;
                    }
                }
                Err(_) => {
                    assert!(std::time::Instant::now() < end, "timed out waiting for the host connection");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
    }

    fn block<T>(f: impl std::future::Future<Output = T>) -> T {
        mu_testutil::block_on(f)
    }

    #[test]
    fn a_draft_that_never_asks_the_host_runs_no_command() {
        let env = Env::new("", std::sync::Arc::new(|_: &str| String::new()));
        let marker = env.work.path().join("ran");
        let (conn, mut out) =
            HostConn::start(Link::new(&env.home(), format!("touch '{}'", marker.display()), None)).unwrap();
        drop(conn);
        block(async { assert!(tokio::time::timeout(Duration::from_secs(5), out.recv()).await.unwrap().is_none()) });
        assert!(!marker.exists());
    }

    #[test]
    fn a_host_connection_answers_calls_and_is_started_by_the_real_mu() {
        let env = Env::new("", std::sync::Arc::new(|_: &str| String::new()));
        let (conn, mut out) = HostConn::local(&env.mu()).unwrap();
        let reply = block(conn.proxy.call(mu_front::host::completion::COMPLETIONS, serde_json::Value::Null));
        let info = wait_for(&mut out, |o| if let HostOut::Connected(i) = o { Some(i) } else { None });
        assert!(!info.home.as_os_str().is_empty());
        assert!(reply.unwrap()["entries"].is_array());
        let err = block(conn.proxy.call("no-such-call", serde_json::Value::Null)).unwrap_err();
        assert!(err.contains("no-such-call"), "{err}");
        assert!(env.agents().is_empty(), "a host process is not an agent");
    }

    #[test]
    fn a_lost_host_is_reported_answers_calls_with_the_reason_and_is_connected_again() {
        let env = Env::new("", std::sync::Arc::new(|_: &str| String::new()));
        // A link that ends at once, then (the second time) is the real host process: the marker file says which.
        let marker = env.work.path().join("tried");
        let command = format!(
            "if [ -e '{m}' ]; then exec '{mu}' host --stdio; else touch '{m}'; exit 0; fi",
            m = marker.display(),
            mu = env.mu.display()
        );
        let (conn, mut out) = HostConn::start(Link::new(&env.home(), command, None)).unwrap();
        let refused =
            block(conn.proxy.call(mu_front::host::completion::COMPLETIONS, serde_json::Value::Null)).unwrap_err();
        let (why, retry) =
            wait_for(&mut out, |o| if let HostOut::Lost { why, retry } = o { Some((why, retry)) } else { None });
        assert!(!why.is_empty(), "the reason is given");
        assert_eq!(refused, why);
        assert_eq!(retry, RETRY_FIRST);
        let info = wait_for(&mut out, |o| if let HostOut::Connected(i) = o { Some(i) } else { None });
        assert!(!info.home.as_os_str().is_empty(), "it connected again after the wait");
    }
}
