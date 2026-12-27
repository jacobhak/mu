//! The `Add Remote…` form of a draft's host pop-up. It saves through this machine's host process (`remote_set`),
//! then checks that the remote answers (`remote_check`) and that its `mu` speaks this app's protocol. The entry is
//! saved before it is checked, so a remote that fails a check stays in `config.toml`.

use super::*;
use crate::views::setup::{self, Common, Hit};
use gpui::{Action, Global, KeyBinding, Task};
use mu_front::host::completion::COMPLETIONS;
use mu_front::host::encode;
use mu_front::host::remotes::{CheckRemote, CheckReply, REMOTE_CHECK, REMOTE_SET, REMOTES, Remotes, SetRemote};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Action)]
#[action(namespace = add_remote, no_json)]
struct FormKey(Motion);

#[derive(Clone, Copy, PartialEq)]
enum Motion {
    /// Tab and Shift+Tab: with two fields, both go to the other one.
    Step,
    Dismiss,
}

struct KeysInstalled;
impl Global for KeysInstalled {}

fn install_keys(cx: &mut App) {
    if cx.has_global::<KeysInstalled>() {
        return;
    }
    cx.set_global(KeysInstalled);
    // At Input's depth, so its own Tab and Escape do not take these keys first.
    let scope = Some("AddRemote > Input");
    cx.bind_keys([
        KeyBinding::new("tab", FormKey(Motion::Step), scope),
        KeyBinding::new("shift-tab", FormKey(Motion::Step), scope),
        KeyBinding::new("escape", FormKey(Motion::Dismiss), scope),
    ]);
}

enum State {
    Editing,
    Saving,
    Checking(String),
    Failed(String),
}

pub(super) struct AddRemote {
    /// The draft the new remote is for.
    pub(super) session: SessionKey,
    pub(super) name: Entity<Line>,
    pub(super) host: Entity<Line>,
    _subs: [Subscription; 2],
    state: State,
    /// The name this form saved, which it may save again.
    saved: Option<String>,
    task: Option<Task<()>>,
}

async fn save(host: &HostProxy, remote: &SetRemote, resubmit: bool) -> Result<(), String> {
    let known: Remotes = decode(host.call(REMOTES, Value::Null).await)?;
    if !resubmit && known.entries.iter().any(|e| e.name == remote.name) {
        return Err(format!("`{}` is already a remote", remote.name));
    }
    decode(host.call(REMOTE_SET, encode(remote)).await)
}

/// That `name` answers over ssh, and that a host stream to it connects: the handshake refuses a `mu` whose
/// protocol this app does not speak.
async fn verify(host: &HostProxy, name: &str, link: Link) -> Result<(), String> {
    let args = CheckRemote { name: name.to_string() };
    let reply: CheckReply = decode(host.call(REMOTE_CHECK, encode(&args)).await)?;
    if !reply.ok {
        return Err(reply.summary);
    }
    // `_output` lives as long as the call: the connection ends when nothing reads it.
    let (conn, _output) = HostConn::start(link).map_err(|e| e.to_string())?;
    decode::<Value>(conn.proxy.call(COMPLETIONS, Value::Null).await).map(drop)
}

impl Shell {
    pub(super) fn open_add_remote(&mut self, session: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        install_keys(cx);
        let t = self.theme.clone();
        let name = cx.new(|cx| Line::new(&t, "devbox", "", window, cx));
        let host = cx.new(|cx| Line::new(&t, "user@host or an ssh config name", "", window, cx));
        let subs = [&name, &host].map(|line| {
            cx.subscribe_in(line, window, |this, _, ev: &LineEvent, window, cx| {
                if matches!(ev, LineEvent::Enter) {
                    this.submit_add_remote(window, cx);
                }
            })
        });
        name.update(cx, |l, cx| l.focus(window, cx));
        self.added_remote = None;
        self.add_remote =
            Some(AddRemote { session, name, host, _subs: subs, state: State::Editing, saved: None, task: None });
        self.after_change(window, cx);
    }

    fn close_add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_remote = None;
        window.focus(&self.focus, cx);
        self.after_change(window, cx);
        self.focus_default(window, cx);
    }

    fn submit_add_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.add_remote else { return };
        if form.task.is_some() {
            return;
        }
        let remote = SetRemote {
            name: form.name.read(cx).text(cx),
            host: form.host.read(cx).text(cx),
            state_key: None,
            scope: None,
            allow_shadow: false,
        };
        let remote = match remote.validated() {
            Ok(remote) => remote,
            Err(why) => return self.set_add_remote_state(State::Failed(why), cx),
        };
        let resubmit = form.saved.as_deref() == Some(remote.name.as_str());
        let proxy = self.local_host(window, cx);
        let link = launch::remote_host_link(&self.mu(), &remote.name);
        let task = cx.spawn_in(window, async move |this, cx| {
            let mut done = save(&proxy, &remote, resubmit).await;
            if done.is_ok() {
                ux::gone::update(&this, cx, |this, cx| {
                    if let Some(form) = &mut this.add_remote {
                        form.saved = Some(remote.name.clone());
                    }
                    this.set_add_remote_state(State::Checking(remote.host.clone()), cx);
                });
                done = verify(&proxy, &remote.name, link)
                    .await
                    .map_err(|why| format!("Saved {}, but it cannot be used: {why}", remote.name));
            }
            ux::gone::update_in(&this, cx, |this, window, cx| match done {
                Ok(()) => this.add_remote_done(remote.name, window, cx),
                Err(why) => {
                    if let Some(form) = &mut this.add_remote {
                        form.task = None;
                    }
                    this.set_add_remote_state(State::Failed(why), cx);
                }
            });
        });
        if let Some(form) = &mut self.add_remote {
            form.task = Some(task);
            form.state = State::Saving;
        }
        cx.notify();
    }

    fn set_add_remote_state(&mut self, state: State, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.add_remote {
            form.state = state;
            cx.notify();
        }
    }

    /// The remote is saved and answers: the list is read again, and the draft moves to it once it is listed.
    fn add_remote_done(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.add_remote else { return };
        let session = form.session;
        self.note = Some(format!("Added the remote {name}").into());
        self.added_remote = Some((session, name));
        self.close_add_remote(window, cx);
        self.hub.update(cx, |h, cx| {
            h.reload_config(cx);
            h.refresh_sources();
        });
        self.select_added_remote(window, cx);
    }

    /// Moves the draft that added a remote to it, once a listing offers to start agents there.
    pub(super) fn select_added_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, name)) = self.added_remote.clone() else { return };
        if !self.roster.targets.contains_key(&name) {
            return;
        }
        self.added_remote = None;
        let Some(view) = self.sessions.get(&key).cloned() else { return };
        if !view.read(cx).is_draft() || view.read(cx).is_sending() {
            return;
        }
        let host = DraftHost::Remote(name);
        self.hub.update(cx, |hub, _| hub.last_used_host = host.clone());
        view.update(cx, |v, cx| v.set_draft_host(host.clone(), None, cx));
        let proxy = self.host_for(&host, window, cx);
        view.update(cx, |v, cx| v.set_host(proxy, window, cx));
    }

    fn add_remote_key(&mut self, key: FormKey, window: &mut Window, cx: &mut Context<Self>) {
        match key.0 {
            Motion::Dismiss => self.close_add_remote(window, cx),
            Motion::Step => {
                let Some(form) = &self.add_remote else { return };
                let name = form.name.read(cx).focus_handle(cx);
                let next = if name.is_focused(window) { form.host.read(cx).focus_handle(cx) } else { name };
                window.focus(&next, cx);
            }
        }
    }

    pub(super) fn render_add_remote(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.add_remote.as_ref()?;
        let c = self.view_ctx(true, false);
        let t = &self.theme;
        let weak: WeakEntity<Self> = cx.weak_entity();
        let click: setup::Click = Rc::new(move |hit, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |this, cx| match hit {
                Hit::Primary => this.submit_add_remote(window, cx),
                Hit::Leading(_) | Hit::Row(_) => this.close_add_remote(window, cx),
            });
        });
        let mut body = setup::body();
        body = match &form.state {
            State::Editing => body,
            State::Saving => body.child(setup::status(t, Icon::Loader, t.accent, &"Saving…".into())),
            State::Checking(host) => {
                body.child(setup::status(t, Icon::Loader, t.accent, &format!("Checking {host}…").into()))
            }
            State::Failed(why) => body.child(setup::status(t, Icon::CircleX, t.err, &Sentence::new(why))),
        };
        let body = body
            .child(setup::note(t, "mu connects with your own ssh setup. The host needs mu installed."))
            .child(setup::live_field(t, "Name", &form.name))
            .child(setup::live_field(t, "SSH host", &form.host))
            .child(setup::buttons(t, &["Cancel"], Some("Add Remote"), Default::default(), Some(&click)));
        let common = Common { title: "Add Remote".into(), ..Common::default() };
        let view = ux::press::swallow_down(div()).child(setup::panel(&c, &common, body)).into_any_element();
        Some(
            div()
                .key_context("AddRemote")
                .absolute()
                .inset_0()
                .on_action(cx.listener(|this, key: &FormKey, window, cx| this.add_remote_key(*key, window, cx)))
                .child(floating::layer(t, view))
                .into_any_element(),
        )
    }

    /// The open form's name, SSH host and error (the tests).
    #[cfg(test)]
    pub(crate) fn add_remote_form(&self, cx: &App) -> Option<(String, String, Option<String>)> {
        self.add_remote.as_ref().map(|f| {
            let error = match &f.state {
                State::Failed(why) => Some(why.clone()),
                _ => None,
            };
            (f.name.read(cx).text(cx), f.host.read(cx).text(cx), error)
        })
    }
}
