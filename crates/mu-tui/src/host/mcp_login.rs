//! Signing in to an OAuth MCP server (table row "MCP"): the flow runs on the host, in the `mu-mcp-http`
//! bridge; the sign-in URL and the pasted redirect cross the wire, the tokens never do.

use super::local::{Local, Registry};
use super::{Answer, Pushed, encode, ready};
use mu_tools::plugin::McpLoginEvent;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

pub use mu_front::host::mcp_login::{
    DONE, Done, Flow, MCP_LOGIN_CANCEL, MCP_LOGIN_PASTE, MCP_LOGIN_START, NOTICE, Notice, Paste, Start, URL, Url,
};

struct Running {
    cancel: CancellationToken,
    paste: UnboundedSender<String>,
}

/// The logins this host has running, by flow.
#[derive(Default)]
pub(super) struct Held {
    running: RefCell<HashMap<u64, Running>>,
    next_flow: Cell<u64>,
}

pub(super) fn register(r: &mut Registry) {
    r.add(MCP_LOGIN_START, start);
    r.add(MCP_LOGIN_PASTE, paste);
    r.add(MCP_LOGIN_CANCEL, cancel);
}

fn push<T: Serialize>(tx: &UnboundedSender<Pushed>, name: &str, data: &T) {
    let _ = tx.send(Pushed { name: name.into(), data: encode(data) });
}

/// Starts a login; the login is keyed by an id minted here, which the answer names.
fn start(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Start| {
        let Start { name } = a;
        let flow = l.mcp_login.next_flow.get() + 1;
        l.mcp_login.next_flow.set(flow);
        let cancel = CancellationToken::new();
        let (paste, paste_rx) = unbounded_channel();
        let (events, mut events_rx) = unbounded_channel();
        l.mcp_login.running.borrow_mut().insert(flow, Running { cancel: cancel.clone(), paste });
        let (plugins, tx, l) = (l.plugins.clone(), l.push.clone(), l.clone());
        tokio::task::spawn_local(async move {
            let forward = {
                let tx = tx.clone();
                tokio::task::spawn_local(async move {
                    while let Some(e) = events_rx.recv().await {
                        match e {
                            McpLoginEvent::Url(url) => push(&tx, URL, &Url { flow, url }),
                            McpLoginEvent::Notice(text) => push(&tx, NOTICE, &Notice { flow, text }),
                        }
                    }
                })
            };
            let r = plugins.mcp_login(&name, events, paste_rx, cancel).await;
            // The events end with the login; deliver them before its result.
            let _ = forward.await;
            l.mcp_login.running.borrow_mut().remove(&flow);
            push(&tx, DONE, &Done { flow, error: r.err() });
        });
        Ok(Flow { flow })
    })
}

/// The redirect URL typed by the user, for a browser that cannot reach this machine.
fn paste(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Paste| {
        if let Some(f) = l.mcp_login.running.borrow().get(&a.flow) {
            let _ = f.paste.send(a.text);
        }
        Ok(())
    })
}

fn cancel(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Flow| {
        if let Some(f) = l.mcp_login.running.borrow_mut().remove(&a.flow) {
            f.cancel.cancel();
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_and_pushed_values_survive_the_wire() {
        let done = Done { flow: 3, error: Some("timed out".into()) };
        assert_eq!(serde_json::from_value::<Done>(encode(&done)).unwrap(), done);
        let url = Url { flow: 1, url: "https://x/?a=b".into() };
        assert_eq!(serde_json::from_value::<Url>(encode(&url)).unwrap(), url);
        let start = Start { name: "srv".into() };
        assert_eq!(serde_json::from_value::<Start>(encode(&start)).unwrap(), start);
    }
}
