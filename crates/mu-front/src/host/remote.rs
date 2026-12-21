//! The host of an attached client: every call is a line to the agent, answered by a line back.
//!
//! The connection itself (a command's stdin and stdout) belongs to the driver in `src/run/attach.rs`;
//! it hands this host the sender for the current connection (`connect`), the replies as they come
//! (`reply`) and the values the agent pushes (`push`). While there is no connection a call fails at once,
//! and a call that was waiting when the connection dropped fails with it.

use super::{Answer, Host, HostInfo, Pushed, Reply, Tunnel, TunnelIn};
use mu_base::wire::ClientLine;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, oneshot};

const LOST: &str = "the connection to the agent was lost";
const NOT_CONNECTED: &str = "not connected to the agent";

pub fn connection_gone(error: &str) -> bool {
    matches!(error, LOST | NOT_CONNECTED)
}

/// What the user asked of the connection itself, for the driver to carry out: a call cannot, since it
/// only ever reaches a live connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wish {
    /// Drop the link if there is one and connect again now, whatever the pause.
    Reconnect,
    /// `/detach` with no connection: end the client.
    Detach,
}

pub struct RemoteHost {
    info: HostInfo,
    out: RefCell<Option<UnboundedSender<ClientLine>>>,
    next: Cell<u64>,
    waiting: RefCell<HashMap<u64, oneshot::Sender<Reply>>>,
    push_tx: UnboundedSender<Pushed>,
    push_rx: RefCell<Option<UnboundedReceiver<Pushed>>>,
    tunnels: RefCell<HashMap<u64, UnboundedSender<TunnelIn>>>,
    wish: Cell<Option<Wish>>,
    wake: Notify,
}

impl RemoteHost {
    pub fn new(info: HostInfo) -> Rc<Self> {
        let (push_tx, push_rx) = unbounded_channel();
        Rc::new(Self {
            info,
            out: RefCell::new(None),
            next: Cell::new(0),
            waiting: RefCell::new(HashMap::new()),
            push_tx,
            push_rx: RefCell::new(Some(push_rx)),
            tunnels: RefCell::new(HashMap::new()),
            wish: Cell::new(None),
            wake: Notify::new(),
        })
    }

    fn wishes(&self, w: Wish) {
        self.wish.set(Some(w));
        self.wake.notify_one();
    }

    /// The next thing the user asked of the connection.
    pub async fn wished(&self) -> Wish {
        loop {
            if let Some(w) = self.wish.take() {
                return w;
            }
            self.wake.notified().await;
        }
    }

    /// Forgets a wish nobody was there to carry out, so a new connection is not dropped for it.
    pub fn forget_wish(&self) {
        self.wish.set(None);
    }

    /// Calls go out on `out` from now on.
    pub fn connect(&self, out: UnboundedSender<ClientLine>) {
        *self.out.borrow_mut() = Some(out);
    }

    /// The connection is gone: calls that wait for it fail, and new ones fail until `connect`.
    pub fn disconnect(&self) {
        *self.out.borrow_mut() = None;
        for (_, tx) in self.tunnels.borrow_mut().drain() {
            let _ = tx.send(TunnelIn::Closed(Some(LOST.into())));
        }
        for (_, tx) in self.waiting.borrow_mut().drain() {
            let _ = tx.send(Err(LOST.into()));
        }
    }

    pub fn reply(&self, id: u64, result: Reply) {
        if let Some(tx) = self.waiting.borrow_mut().remove(&id) {
            let _ = tx.send(result);
        }
    }

    pub fn push(&self, name: String, data: Value) {
        let _ = self.push_tx.send(Pushed { name, data });
    }

    pub fn tunnel_line(&self, id: u64, line: String) {
        if let Some(tx) = self.tunnels.borrow().get(&id) {
            let _ = tx.send(TunnelIn::Line(line));
        }
    }

    pub fn tunnel_closed(&self, id: u64, error: Option<String>) {
        if let Some(tx) = self.tunnels.borrow_mut().remove(&id) {
            let _ = tx.send(TunnelIn::Closed(error));
        }
    }
}

impl Host for RemoteHost {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn is_remote(&self) -> bool {
        true
    }

    fn tunnel(&self, session: &str) -> Result<Tunnel, String> {
        let Some(out) = self.out.borrow().clone() else { return Err(NOT_CONNECTED.into()) };
        let id = self.next.get() + 1;
        self.next.set(id);
        let (tx, rx) = unbounded_channel();
        self.tunnels.borrow_mut().insert(id, tx);
        if out.send(ClientLine::TunnelOpen { id, session: session.into() }).is_err() {
            self.tunnels.borrow_mut().remove(&id);
            return Err(LOST.into());
        }
        Ok(Tunnel::new(id, out, rx))
    }

    fn call(&self, name: &str, args: Value) -> Answer {
        if name == super::startup::DETACH {
            // Leaves the agent running: the driver sees the line pass and ends the attach. With no
            // connection there is no line: the driver is asked directly.
            if !matches!(&*self.out.borrow(), Some(out) if out.send(ClientLine::Detach).is_ok()) {
                self.wishes(Wish::Detach);
            }
            return Answer::Ready(Ok(Value::Null));
        }
        if name == super::startup::RECONNECT {
            self.wishes(Wish::Reconnect);
            return Answer::Ready(Ok(Value::Null));
        }
        let Some(out) = self.out.borrow().clone() else {
            return Answer::Ready(Err(NOT_CONNECTED.into()));
        };
        let id = self.next.get() + 1;
        self.next.set(id);
        let (tx, rx) = oneshot::channel();
        self.waiting.borrow_mut().insert(id, tx);
        if out.send(ClientLine::Host { id, call: name.into(), args }).is_err() {
            self.waiting.borrow_mut().remove(&id);
            return Answer::Ready(Err(LOST.into()));
        }
        Answer::Pending(Box::pin(async move { rx.await.unwrap_or_else(|_| Err(LOST.into())) }))
    }

    fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
        self.push_rx.borrow_mut().take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn a_call_is_a_line_and_its_reply_completes_it() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, mut lines) = unbounded_channel();
        host.connect(tx);
        let Answer::Pending(fut) = host.call("skills", json!([1])) else { panic!("not pending") };
        let Some(ClientLine::Host { id, call, args }) = lines.recv().await else { panic!("no host line") };
        assert_eq!((call.as_str(), args), ("skills", json!([1])));
        host.reply(id, Ok(json!(["a"])));
        assert_eq!(fut.await, Ok(json!(["a"])));
    }

    #[tokio::test]
    async fn calls_fail_without_a_connection_and_waiting_ones_fail_when_it_drops() {
        let host = RemoteHost::new(HostInfo::default());
        let Answer::Ready(Err(e)) = host.call("x", Value::Null) else { panic!("not an immediate error") };
        assert!(e.contains("not connected"));
        let (tx, _lines) = unbounded_channel();
        host.connect(tx);
        let Answer::Pending(fut) = host.call("x", Value::Null) else { panic!("not pending") };
        host.disconnect();
        assert_eq!(fut.await, Err(LOST.to_string()));
    }

    #[tokio::test]
    async fn pushes_arrive_in_order_and_the_receiver_is_handed_out_once() {
        let host = RemoteHost::new(HostInfo::default());
        host.push("a".into(), json!(1));
        let mut rx = host.pushed().expect("the first call gets the receiver");
        assert!(host.pushed().is_none(), "later calls get nothing");
        host.push("b".into(), json!(2));
        host.push("c".into(), json!(3));
        let mut got = Vec::new();
        while let Ok(p) = rx.try_recv() {
            got.push((p.name, p.data));
        }
        assert_eq!(got, [("a".into(), json!(1)), ("b".into(), json!(2)), ("c".into(), json!(3))]);
    }

    #[tokio::test]
    async fn a_reply_for_an_unknown_call_is_dropped() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, mut lines) = unbounded_channel();
        host.connect(tx);
        let Answer::Pending(fut) = host.call("x", Value::Null) else { panic!("not pending") };
        let Some(ClientLine::Host { id, .. }) = lines.recv().await else { panic!("no host line") };
        host.reply(id + 1, Ok(json!("stray")));
        host.reply(id, Ok(json!("mine")));
        assert_eq!(fut.await, Ok(json!("mine")));
    }

    #[tokio::test]
    async fn a_tunnel_opens_by_a_line_carries_lines_both_ways_and_ends_once_closed() {
        let host = RemoteHost::new(HostInfo::default());
        assert!(matches!(host.tunnel("s1"), Err(e) if e.contains("not connected")));
        let (tx, mut lines) = unbounded_channel();
        host.connect(tx);
        let mut tunnel = host.tunnel("s1").unwrap();
        let Some(ClientLine::TunnelOpen { id, session }) = lines.recv().await else { panic!("no open line") };
        assert_eq!(session, "s1");

        tunnel.send("out".into());
        assert!(matches!(lines.recv().await, Some(ClientLine::TunnelLine { id: i, line }) if i == id && line == "out"));
        host.tunnel_line(id, "in".into());
        host.tunnel_line(id + 1, "elsewhere".into());
        assert!(matches!(tunnel.rx.recv().await, Some(TunnelIn::Line(l)) if l == "in"));
        assert!(tunnel.rx.try_recv().is_err(), "a line for another tunnel is not delivered");

        tunnel.close();
        assert!(matches!(lines.recv().await, Some(ClientLine::TunnelClose { id: i }) if i == id));
        host.tunnel_closed(id, None);
        assert!(matches!(tunnel.rx.recv().await, Some(TunnelIn::Closed(None))));
        assert!(tunnel.rx.recv().await.is_none(), "the tunnel is forgotten after it closes");
        host.tunnel_line(id, "late".into());
    }

    #[tokio::test]
    async fn tunnel_ids_and_call_ids_do_not_collide() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, mut lines) = unbounded_channel();
        host.connect(tx);
        let _tunnel = host.tunnel("s").unwrap();
        let _call = host.call("x", Value::Null);
        let Some(ClientLine::TunnelOpen { id: a, .. }) = lines.recv().await else { panic!("no open line") };
        let Some(ClientLine::Host { id: b, .. }) = lines.recv().await else { panic!("no host line") };
        assert_ne!(a, b);
    }

    #[tokio::test]
    async fn a_dropped_connection_closes_its_tunnels_with_the_reason() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, _lines) = unbounded_channel();
        host.connect(tx);
        let mut tunnel = host.tunnel("s1").unwrap();
        host.disconnect();
        assert!(matches!(tunnel.rx.recv().await, Some(TunnelIn::Closed(Some(e))) if e == LOST));
        assert!(tunnel.rx.recv().await.is_none());
        assert!(host.tunnel("s1").is_err(), "no tunnel opens until the next connect");
    }

    #[tokio::test]
    async fn a_send_that_fails_leaves_no_call_or_tunnel_behind() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, lines) = unbounded_channel();
        host.connect(tx);
        drop(lines);
        assert!(matches!(host.tunnel("s"), Err(e) if e == LOST));
        assert!(matches!(host.call("x", Value::Null), Answer::Ready(Err(e)) if e == LOST));
        assert!(host.tunnels.borrow().is_empty() && host.waiting.borrow().is_empty());
    }

    #[tokio::test]
    async fn detach_is_a_line_of_its_own() {
        let host = RemoteHost::new(HostInfo::default());
        let (tx, mut lines) = unbounded_channel();
        host.connect(tx);
        assert!(matches!(host.call(super::super::startup::DETACH, Value::Null), Answer::Ready(Ok(_))));
        assert!(matches!(lines.recv().await, Some(ClientLine::Detach)));
    }
}
