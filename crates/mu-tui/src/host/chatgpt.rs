//! Sign in with ChatGPT (table row "ChatGPT sign-in"): the flow runs on the host; the URL and the
//! pasted redirect cross the wire. The tokens never do: a finished sign-in waits on the host until
//! `chatgpt_save`, and a signed-out account until `chatgpt_revoke`.

use super::local::{Local, Registry};
use super::{Answer, Pushed, encode, pending, ready};
use mu_provider::auth::chatgpt::{Account, oauth, signin};
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

pub use mu_front::host::chatgpt::{
    CHATGPT_CANCEL, CHATGPT_FORGET, CHATGPT_PASTE, CHATGPT_REVOKE, CHATGPT_SAVE, CHATGPT_SIGN_OUT, CHATGPT_START,
    CHATGPT_STATUS, DONE, Done, Flow, Gone, NOTICE, Notice, Paste, Revoke, Saved, URL, Url,
};

struct Running {
    cancel: CancellationToken,
    paste: UnboundedSender<String>,
}

/// What one host keeps between calls about ChatGPT sign-ins.
#[derive(Default)]
pub(super) struct Held {
    running: RefCell<HashMap<u64, Running>>,
    finished: RefCell<HashMap<u64, Account>>,
    to_revoke: RefCell<HashMap<u64, Account>>,
    next_revoke: Cell<u64>,
    next_flow: Cell<u64>,
}

pub(super) fn register(r: &mut Registry) {
    r.add(CHATGPT_STATUS, status);
    r.add(CHATGPT_START, start);
    r.add(CHATGPT_PASTE, paste);
    r.add(CHATGPT_CANCEL, cancel);
    r.add(CHATGPT_SAVE, save);
    r.add(CHATGPT_SIGN_OUT, sign_out);
    r.add(CHATGPT_FORGET, forget);
    r.add(CHATGPT_REVOKE, revoke);
}

fn push<T: Serialize>(tx: &UnboundedSender<Pushed>, name: &str, data: &T) {
    let _ = tx.send(Pushed { name: name.into(), data: encode(data) });
}

fn status(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(l.providers.store().chatgpt_account().map(|a| a.signed_in())))
}

/// Starts the browser sign-in; the callback listener binds in this process. The sign-in is keyed by an id
/// minted here, which the answer names.
fn start(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let store = l.providers.store().clone();
        let host = store.chatgpt_host_id().map_err(|e| e.to_string())?;
        let endpoints = store.chatgpt_endpoints();
        let known = store.chatgpt_known();
        let flow = l.chatgpt.next_flow.get() + 1;
        l.chatgpt.next_flow.set(flow);
        let cancel = CancellationToken::new();
        let (paste, mut paste_rx) = unbounded_channel();
        l.chatgpt.running.borrow_mut().insert(flow, Running { cancel: cancel.clone(), paste });
        let (tx, l) = (l.push.clone(), l.clone());
        tokio::task::spawn_local(async move {
            let req = oauth::LoginRequest { endpoints: &endpoints, host_id: &host, known, cancel };
            let (url_tx, notice_tx) = (tx.clone(), tx.clone());
            let mut on_url = |url: &str| push(&url_tx, URL, &Url { flow, url: url.to_string() });
            let mut notice = |text: &str| push(&notice_tx, NOTICE, &Notice { flow, text: text.to_string() });
            let r = oauth::login(req, &mut on_url, &mut notice, &mut paste_rx).await;
            l.chatgpt.running.borrow_mut().remove(&flow);
            let error = match r {
                Ok(account) => {
                    l.chatgpt.finished.borrow_mut().insert(flow, account);
                    None
                }
                Err(e) => Some(e.to_string()),
            };
            push(&tx, DONE, &Done { flow, error });
        });
        Ok(Flow { flow })
    })
}

/// The redirect URL typed by the user, for a browser that cannot reach this machine.
fn paste(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Paste| {
        if let Some(f) = l.chatgpt.running.borrow().get(&a.flow) {
            let _ = f.paste.send(a.text);
        }
        Ok(())
    })
}

fn cancel(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Flow| {
        if let Some(f) = l.chatgpt.running.borrow_mut().remove(&a.flow) {
            f.cancel.cancel();
        }
        l.chatgpt.finished.borrow_mut().remove(&a.flow);
        Ok(())
    })
}

/// Saves a finished sign-in by the same rules as `mu auth login`.
fn save(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Flow| {
        let account = l
            .chatgpt
            .finished
            .borrow_mut()
            .remove(&a.flow)
            .ok_or_else(|| "no finished ChatGPT sign-in to save".to_string())?;
        let saved = signin::save(l.providers.store(), account)?;
        Ok(Saved { label: saved.label, plan_usage: saved.plan_usage, welcome: saved.welcome })
    })
}

fn gone(held: &Held, account: Account) -> Gone {
    let label = account.label();
    let revoke = account.signed_in().then(|| {
        let id = held.next_revoke.get() + 1;
        held.next_revoke.set(id);
        held.to_revoke.borrow_mut().insert(id, account);
        id
    });
    Gone { label, revoke }
}

fn sign_out(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(signin::sign_out(l.providers.store())?.map(|a| gone(&l.chatgpt, a))))
}

fn forget(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(signin::forget(l.providers.store())?.map(|a| gone(&l.chatgpt, a))))
}

/// Revokes a dropped account's refresh token at the issuer.
fn revoke(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let store = l.providers.store().clone();
    pending(args, move |a: Revoke| {
        let account = l.chatgpt.to_revoke.borrow_mut().remove(&a.revoke);
        async move {
            match account {
                Some(account) => signin::revoke(&store, &account).await,
                None => Err("no ChatGPT sign-in to revoke".to_string()),
            }
        }
    })
}

/// Puts a finished sign-in where `chatgpt_save` finds it, as a completed `chatgpt_start` does.
#[cfg(test)]
pub(crate) fn finish_for_test(l: &Local, flow: u64, account: Account) {
    l.chatgpt.finished.borrow_mut().insert(flow, account);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_and_pushed_values_survive_the_wire() {
        let done = Done { flow: 3, error: Some("timed out".into()) };
        assert_eq!(serde_json::from_value::<Done>(encode(&done)).unwrap(), done);
        let saved = Saved { label: "me@example.com".into(), plan_usage: true, welcome: false };
        assert_eq!(serde_json::from_value::<Saved>(encode(&saved)).unwrap(), saved);
        let gone = Some(Gone { label: "me".into(), revoke: Some(2) });
        assert_eq!(serde_json::from_value::<Option<Gone>>(encode(&gone)).unwrap(), gone);
        let none: Option<Gone> = None;
        assert_eq!(serde_json::from_value::<Option<Gone>>(encode(&none)).unwrap(), none);
        let url = Url { flow: 1, url: "https://x/?a=b".into() };
        assert_eq!(serde_json::from_value::<Url>(encode(&url)).unwrap(), url);
    }
}
