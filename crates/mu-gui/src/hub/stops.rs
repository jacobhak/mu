//! Only identities survive a relaunch. The command must come from a listing requested after Stop Agent.

use super::{Hub, HubEvent};
use crate::{guard, ux, watch};
use gpui::{Context, Task};
use mu_common::fs::{FileLock, write_atomic};
use mu_common::paths::Home;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::sync::oneshot;

type Name = (String, String);

#[derive(Default)]
pub(super) struct Stops {
    pending: BTreeMap<Name, Stop>,
    loaded: bool,
    loading: bool,
    load_error: Option<String>,
}

#[derive(Default)]
struct Stop {
    requested: Option<Instant>,
    running: bool,
    // If removing the record fails, retry the write, not the command.
    confirmed: bool,
    error: Option<String>,
}

impl Hub {
    pub fn stop_error(&self) -> Option<&str> {
        self.stops.load_error.as_deref().or_else(|| self.stops.pending.values().find_map(|e| e.error.as_deref()))
    }

    pub fn pending_stop(&self, name: &Name) -> bool {
        self.stops.pending.contains_key(name)
    }

    /// The caller can close the tile once the request is durable, even if the host is offline.
    pub fn queue_stop(&mut self, name: Name, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        if self.pending_stop(&name) {
            return Task::ready(Ok(()));
        }
        let requested = Instant::now();
        let path = file(&self.home);
        let key = name.clone();
        let write = guard::spawn(cx.background_executor(), move || change(&path, &key, true));
        let (reply, result) = oneshot::channel();
        // Closing the initiating window must not cancel the profile's request.
        cx.spawn(async move |this, cx| {
            let done = write.await;
            if done.is_ok() {
                ux::gone::update(&this, cx, |h, cx| {
                    h.stops.pending.entry(name).or_insert(Stop { requested: Some(requested), ..Stop::default() });
                    cx.emit(HubEvent::Changed);
                    h.poll(cx);
                });
            }
            ux::gone::reply(reply.send(done));
        })
        .detach();
        cx.background_executor().spawn(async move { result.await.unwrap_or_else(|e| Err(e.to_string())) })
    }

    pub(super) fn load_stops(&mut self, cx: &mut Context<Self>) {
        if self.stops.loaded || self.stops.loading {
            return;
        }
        self.stops.loading = true;
        let path = file(&self.home);
        let load = guard::spawn(cx.background_executor(), move || read(&path));
        cx.spawn(async move |this, cx| {
            let names = load.await;
            ux::gone::update(&this, cx, |h, cx| {
                h.stops.loading = false;
                match names {
                    Ok(names) => {
                        h.stops.loaded = true;
                        if h.stops.load_error.take().is_none() && names.is_empty() {
                            return;
                        }
                        for name in names {
                            h.stops.pending.entry(name).or_default();
                        }
                        h.poll(cx);
                    }
                    Err(why) => h.stops.load_error = Some(why),
                }
                cx.emit(HubEvent::Changed);
            });
        })
        .detach();
    }

    /// Acts on the queued stops against the sources' rows, asked for at `asked`.
    pub(super) fn reconcile_stops(&mut self, checked: &super::Checked, cx: &mut Context<Self>) {
        if !self.stops.loaded {
            return;
        }
        let mut recheck = false;
        for (name, entry) in &mut self.stops.pending {
            if entry.running || checked.hosts.as_ref().is_some_and(|hosts| !hosts.contains(&name.0)) {
                continue;
            }
            // Recovery after a failed refresh can be an unsolicited delta on the pre-stop listing.
            if entry.requested.is_some_and(|at| checked.asked < at) {
                recheck = true;
                continue;
            }
            let listed = self.roster.remote.iter().any(|r| watch::remote_key(r) == *name);
            let argv = if entry.confirmed {
                None
            } else if listed {
                let Some(argv) = self.roster.actions.get(name).and_then(|a| a.argv("stop").cloned()) else {
                    let why = format!("{}/{} is not stopped yet: its row offers no stop", name.0, name.1);
                    if entry.error.as_ref() != Some(&why) {
                        entry.error = Some(why);
                        cx.emit(HubEvent::Changed);
                    }
                    continue;
                };
                Some(argv)
            } else if self.roster.complete_hosts.contains(&name.0)
                && !self.roster.remote_unlisted.iter().any(|r| watch::remote_key(r) == *name)
            {
                None
            } else {
                continue;
            };
            entry.running = true;
            let home = self.home.clone();
            let key = name.clone();
            let job = guard::spawn(cx.background_executor(), move || {
                if let Some(argv) = argv
                    // gate: allow(destructive-without-confirmed) an explicit Stop Agent preserves the conversation
                    && let Err(why) = crate::shell::run_blocking(&home, &argv)
                {
                    return Err((false, format!("{}/{} is not stopped yet: {why}", key.0, key.1)));
                }
                change(&file(&home), &key, false).map_err(|why| (true, why))
            });
            let name = name.clone();
            cx.spawn(async move |this, cx| {
                let done = job.await;
                ux::gone::update(&this, cx, |h, cx| {
                    match done {
                        Ok(()) => {
                            h.stops.pending.remove(&name);
                            h.refresh_sources();
                        }
                        Err((confirmed, why)) => {
                            if let Some(entry) = h.stops.pending.get_mut(&name) {
                                entry.running = false;
                                entry.confirmed = confirmed;
                                entry.error = Some(why);
                            }
                        }
                    }
                    cx.emit(HubEvent::Changed);
                });
            })
            .detach();
        }
        if recheck {
            self.confirm_stream(false, cx);
        }
    }
}

fn file(home: &Home) -> PathBuf {
    home.profile_home().join("gui").join("remote-stops.json")
}

fn read(path: &Path) -> Result<BTreeSet<Name>, String> {
    guard::blocking("reading the queued stops");
    let why = |e: &dyn std::fmt::Display| format!("Queued stops could not be read ({}): {e}", path.display());
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| why(&e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(why(&e)),
    }
}

fn change(path: &Path, name: &Name, add: bool) -> Result<(), String> {
    guard::blocking("writing the queued stops");
    let why = |e: std::io::Error| format!("Queued stops could not be saved ({}): {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(why)?;
    }
    let _lock = FileLock::exclusive(&path.with_extension("json.lock")).map_err(why)?;
    let mut names = read(path)?;
    let changed = if add { names.insert(name.clone()) } else { names.remove(name) };
    if changed {
        let text = serde_json::to_vec(&names).map_err(|e| why(e.into()))?;
        write_atomic(path, &text).map_err(why)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
