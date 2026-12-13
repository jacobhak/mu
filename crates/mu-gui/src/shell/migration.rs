//! Move the tile's bound session, never a user-supplied attach command.
use super::*;
use crate::ux::{Alert, Confirmed};
use mu_front::migration;

struct Move {
    target: Target,
    source: String,
    id: String,
    destination: String,
    client: String,
}

impl Move {
    fn new(view: &SessionView, roster: &Roster, destination: &str) -> ux::Outcome<Self> {
        let target = view.target().ok_or_else(|| Refusal::new("Open a local or named remote session to move it"))?;
        let (source, id) = match target {
            Target::Local { id } => ("local", id),
            Target::Remote { host, id, .. } if host != "local" => (host.as_str(), id),
            Target::Remote { .. } => return Err(Refusal::new("Open a local or named remote session to move it")),
        };
        migration::validate(source, id, destination).map_err(|why| Refusal::new(format!("Cannot move: {why}")))?;
        for name in [source, destination] {
            if name != "local" && !roster.trusted_hosts.contains(name) {
                return Err(Refusal::new(format!("No trusted remote named {name} is available")));
            }
        }
        let client = view.move_client()?;
        Ok(Self {
            target: target.clone(),
            source: source.into(),
            id: id.clone(),
            destination: destination.into(),
            client: client.into(),
        })
    }

    fn still_matches(&self, view: &SessionView, roster: &Roster) -> ux::Outcome {
        if view.target() != Some(&self.target) || view.move_client()? != self.client.as_str() {
            return Err(Refusal::new("The connection changed while confirming. Try /move again."));
        }
        for name in [&self.source, &self.destination] {
            if name != "local" && !roster.trusted_hosts.contains(name) {
                return Err(Refusal::new(format!("No trusted remote named {name} is available")));
            }
        }
        Ok(())
    }
}

impl Shell {
    pub(super) fn confirm_move(
        &mut self,
        key: SessionKey,
        destination: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.sessions.get(&key).cloned() else { return };
        let request = match Move::new(view.read(cx), &self.roster, destination) {
            Ok(request) => request,
            Err(why) => {
                return view.update(cx, |v, cx| {
                    v.say(why.reason());
                    cx.notify();
                });
            }
        };
        let Move { source, destination, .. } = &request;
        let alert = Alert::new(
            format!("Move this session to {destination}?"),
            format!(
                "This stops the agent on {source} and sends the conversation history and Git workspace, including \
                 untracked files, to {destination}. The original session is archived only after the agent starts there."
            ),
            "Move Session",
        );
        ux::confirm(window, cx, alert, move |this, yes, window, cx| {
            this.move_session(key, request, yes, window, cx);
        });
    }

    fn move_session(
        &mut self,
        key: SessionKey,
        request: Move,
        yes: Confirmed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.sessions.get(&key).cloned() else { return };
        let session = view.update(cx, |v, cx| {
            request
                .still_matches(v, &self.roster)
                .and_then(|()| v.begin_move(request.destination.clone(), yes, window, cx))
        });
        let session = match session {
            Ok(session) => session,
            Err(why) => {
                return view.update(cx, |v, cx| {
                    v.say(why.reason());
                    cx.notify();
                });
            }
        };
        let home = self.home.clone();
        let generation = self.profile_generation;
        let Move { source, id, destination, .. } = request;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let from = source.clone();
        let to = destination.clone();
        let started = crate::io::connect(move || async move {
            let result = if tokio::time::timeout(ACTION_WAIT, session.closed()).await.is_ok() {
                drop(session);
                migration::relocate(home, from, id, to).await.map_err(|why| format!("{why:#}"))
            } else {
                Err("The source connection did not close in time".into())
            };
            ux::gone::reply(tx.send(result));
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match started {
                Ok(()) => rx.await.unwrap_or_else(|_| Err("The move ended without a result".into())),
                Err(why) => Err(why.to_string()),
            };
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.profile_generation == generation {
                    this.finish_move(key, &source, &destination, result, window, cx);
                }
            });
        })
        .detach();
    }

    fn finish_move(
        &mut self,
        key: SessionKey,
        source: &str,
        destination: &str,
        result: Result<LiveRow, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.poll(cx);
        let Some(view) = self.sessions.get(&key).cloned() else {
            self.note = Some(
                match result {
                    Ok(_) => format!("Session moved to {destination}. Open it from the agent list."),
                    Err(why) => move_failure(source, destination, &why),
                }
                .into(),
            );
            cx.notify();
            return;
        };
        view.update(cx, |v, _| v.end_move());
        match result {
            Ok(row) => {
                self.opened.remove(&key);
                view.update(cx, |v, _| v.moved_to(&row));
                if row.host.is_none() {
                    let id = row.agent_id();
                    let link = launch::link_to(&self.mu(), &id);
                    self.attach_link(key, Some(id), link, Role::Control, window, cx);
                } else if let Err(why) = self.attach_started(key, row, Actions::default(), window, cx) {
                    self.failed(
                        key,
                        format!(
                            "Session moved to {destination}, but could not open it: {why}. Open it from the agent list."
                        ),
                        window,
                        cx,
                    );
                }
                self.after_change(window, cx);
            }
            Err(why) => view.update(cx, |v, cx| v.restart_failed(move_failure(source, destination, &why), window, cx)),
        }
    }
}

fn move_failure(source: &str, destination: &str, why: &str) -> String {
    format!(
        "Move did not complete: {why}. Check the agent list on {destination} first. If the session is not running there, resume it on {source}."
    )
}
