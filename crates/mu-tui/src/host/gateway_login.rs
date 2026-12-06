//! Signing in to the providers a gateway plugin serves (omp's or pi's). The plugin names the program; this
//! host runs it in a hidden pty and pushes its steps to the connection that asked. When it exits the host
//! seals what it wrote and pushes the result.

use super::local::{Local, Registry};
use super::{Answer, Pushed, encode, pending, ready};
use std::cell::RefCell;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

pub use mu_front::host::gateway_login::{
    GATEWAY_LOGIN, GATEWAY_LOGIN_CANCEL, GATEWAY_LOGIN_INPUT, GATEWAY_LOGINS, GATEWAY_STEP, GatewayStep, Input,
    LoginRow,
};

struct Running {
    input: UnboundedSender<String>,
    cancel: Option<oneshot::Sender<()>>,
}

/// The sign-in this host runs; one at a time.
#[derive(Default)]
pub(super) struct Held {
    running: RefCell<Option<Running>>,
}

pub(super) fn register(r: &mut Registry) {
    r.add(GATEWAY_LOGINS, logins);
    r.add(GATEWAY_LOGIN, login);
    r.add(GATEWAY_LOGIN_INPUT, input);
    r.add(GATEWAY_LOGIN_CANCEL, cancel);
}

/// `()`: the providers to offer. A plugin that does not answer is no reason to break `/login`, so a
/// failure is an empty list.
fn logins(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    if !l.plugins.has_gateway_plugin() {
        return ready(args, |(): ()| Ok(Vec::<LoginRow>::new()));
    }
    pending(args, |(): ()| {
        let plugins = l.plugins.clone();
        async move {
            let rows = plugins.gateway_logins().await.unwrap_or_default();
            Ok(rows.into_iter().map(|r| LoginRow { id: r.id, label: r.label }).collect::<Vec<_>>())
        }
    })
}

/// `provider`: starts the program that signs in to it (or the plugin's own choice for `None`). Its steps
/// follow as pushed `GATEWAY_STEP`s; the reply says only whether it started.
fn login(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let l = l.clone();
    pending(args, move |provider: Option<String>| async move {
        if l.gateway.running.borrow().is_some() {
            return Err("a sign-in is already running".to_string());
        }
        let c = l.plugins.gateway_login(provider.as_deref()).await?;
        let (input, input_rx) = unbounded_channel();
        let (cancel, cancelled) = oneshot::channel();
        *l.gateway.running.borrow_mut() = Some(Running { input, cancel: Some(cancel) });
        let (push, cwd) = (l.push.clone(), l.cwd());
        let l = l.clone();
        tokio::task::spawn_local(async move {
            let r =
                mu_front::host::gateway_login::drive(&c.argv, &c.env, &cwd, input_rx, cancelled, |s| step(&push, s))
                    .await;
            let sealed = l.plugins.gateway_login_done().await;
            l.providers.invalidate_gateway_models();
            l.gateway.running.borrow_mut().take();
            let outcome = match (r, sealed) {
                (Err(e), _) => Err(e),
                (Ok(()), Err(e)) => Err(format!("the gateway could not keep the sign-in: {e}")),
                (Ok(()), Ok(())) => Ok(()),
            };
            step(&push, GatewayStep::Done(outcome));
        });
        Ok(())
    })
}

/// The answer to the prompt the program asked.
fn input(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Input| match l.gateway.running.borrow().as_ref() {
        Some(r) => {
            let _ = r.input.send(a.text.expose().to_string());
            Ok(())
        }
        None => Err("no sign-in is waiting for an answer".to_string()),
    })
}

/// Stops the program; what it wrote is sealed when it exits.
fn cancel(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        if let Some(tx) = l.gateway.running.borrow_mut().as_mut().and_then(|r| r.cancel.take()) {
            let _ = tx.send(());
        }
        Ok(())
    })
}

fn step(push: &UnboundedSender<Pushed>, s: GatewayStep) {
    let _ = push.send(Pushed { name: GATEWAY_STEP.into(), data: encode(&s) });
}
