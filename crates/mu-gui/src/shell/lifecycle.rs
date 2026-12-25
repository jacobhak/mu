//! Archiving from the window: the sidebar's rows, the tiles, the status bar's Undo, and the stored sessions that are
//! read without an agent.
//!
//! A request is made against the state the user was shown, so a stale one is refused rather than applied to later
//! work. An archive the user asks for here closes the tiles that showed the session, keeping their unsent text for when
//! it is opened again (the window's last tile becomes a draft); one that happens elsewhere, or on its own, closes
//! nothing.

use super::*;
use crate::lifecycle::{self, Intent};
use mu_base::lifecycle::{
    ActionReply, Group, ListArgs, ListPage, Observation, Request, RowState, SESSION_ACTION, SESSION_LIST, Scope,
    SessionId, SessionRow,
};
use mu_front::host::{decode, encode};

/// Pages of a remote's sessions read at most for its listed agents (40 rows each): the Active ones, then the newest
/// archived ones for those not among them.
const REMOTE_ACTIVE_PAGES: usize = 25;
const REMOTE_ARCHIVED_PAGES: usize = 3;

/// A session by where it lives: this machine's (`remote` is `None`) or a remote's.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    remote: Option<String>,
    id: String,
}

/// What is asked: an intent to read against the session's state, or the request itself (Undo).
enum Ask {
    Intent(Intent),
    Request(Request),
}

/// The status bar's Undo, offered while its note is the one shown.
pub(super) struct Undo {
    pub(super) note: Sentence,
    at: Place,
    request: Request,
}

fn remote_of(view: &SessionView) -> Option<String> {
    match view.target() {
        Some(Target::Remote { host, .. }) => Some(host.clone()),
        _ => None,
    }
}

fn host_error(e: String) -> String {
    if e.contains("has no call") || e.contains("requires wire") {
        "This host cannot archive sessions: update mu there.".into()
    } else {
        e
    }
}

async fn row_of(host: &HostProxy, id: &str) -> Result<Option<SessionRow>, String> {
    let args = ListArgs { scope: Scope::All, query: id.to_string(), cursor: None };
    let page: ListPage = decode(host.call(SESSION_LIST, encode(&args)).await).map_err(host_error)?;
    Ok(page.rows.into_iter().find(|r| r.id.0 == id))
}

/// The rows of the sessions `wanted`, as far as the host's listings within the page limits hold them.
async fn rows_on(host: &HostProxy, mut wanted: BTreeSet<String>) -> Result<Vec<SessionRow>, String> {
    let mut rows = Vec::new();
    for (scope, pages) in [(Scope::Active, REMOTE_ACTIVE_PAGES), (Scope::Archived, REMOTE_ARCHIVED_PAGES)] {
        let mut cursor = None;
        for _ in 0..pages {
            if wanted.is_empty() {
                return Ok(rows);
            }
            let args = ListArgs { scope, query: String::new(), cursor };
            let page: ListPage = decode(host.call(SESSION_LIST, encode(&args)).await).map_err(host_error)?;
            rows.extend(page.rows.into_iter().filter(|r| wanted.remove(&r.id.0)));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
    }
    Ok(rows)
}

impl Shell {
    /// The list's row `key` is filed or restored: its one action.
    pub(super) fn archive_row(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if key.starts_with(watch::DRAFT_KEY) {
            self.note = Some("A draft has nothing to archive yet.".into());
            return;
        }
        let remote = self.roster.remote.iter().chain(&self.roster.remote_unlisted).find(|r| watch::row_key(r) == key);
        let at = match remote.map(watch::remote_key) {
            Some((host, id)) => Place { remote: Some(host), id },
            None => Place { remote: None, id: key.to_string() },
        };
        let tile = self.session_of_row(key, cx);
        self.ask_lifecycle(at, Ask::Intent(Intent::Toggle), tile, window, cx);
    }

    /// The tile `key` asks for its session.
    pub(super) fn archive_tile(
        &mut self,
        key: SessionKey,
        intent: Intent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_tile(key, Ask::Intent(intent), window, cx);
    }

    /// The tile `key` asks for the request one of its controls was drawn with.
    pub(super) fn request_tile(
        &mut self,
        key: SessionKey,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_tile(key, Ask::Request(request), window, cx);
    }

    fn ask_tile(&mut self, key: SessionKey, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.sessions.get(&key) else { return };
        let view = view.read(cx);
        let Some(id) = view.session_id() else {
            self.note = Some("Nothing to archive yet: send a message first.".into());
            return;
        };
        let at = Place { remote: remote_of(view), id };
        self.ask_lifecycle(at, ask, Some(key), window, cx);
    }

    pub(super) fn undo_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.take() else { return };
        self.note = None;
        self.ask_lifecycle(undo.at, Ask::Request(undo.request), None, window, cx);
    }

    fn held_row(&self, at: &Place) -> Option<SessionRow> {
        match &at.remote {
            Some(host) => self.roster.remote_stored.get(&(host.clone(), at.id.clone())).cloned(),
            None => self.roster.stored.iter().find(|r| r.id.0 == at.id).cloned(),
        }
    }

    fn ask_lifecycle(
        &mut self,
        at: Place,
        ask: Ask,
        tile: Option<SessionKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second press before the first is answered would be made against the same state.
        if self.acting.contains(&at) {
            return;
        }
        let tile = tile.and_then(|k| self.sessions.get(&k)).map(|v| v.read(cx));
        let shown = tile.and_then(|v| v.membership().cloned()).or_else(|| self.held_row(&at));
        let attached = tile.and_then(|v| v.host());
        let host = match at.remote.clone() {
            Some(name) => match attached.or_else(|| self.remote_host(&name, window, cx)) {
                Some(host) => Some(host),
                None => {
                    self.note = Some(format!("Cannot archive on {name} from here: open the session first.").into());
                    return;
                }
            },
            None => None,
        };
        self.acting.insert(at.clone());
        let (home, generation) = (self.home.clone(), self.profile_generation);
        cx.spawn_in(window, async move |this, cx| {
            let row = match (shown, &host) {
                (Some(row), _) => Ok(Some(row)),
                (None, Some(host)) => row_of(host, &at.id).await,
                (None, None) => {
                    let (home, id) = (home.clone(), at.id.clone());
                    let read = guard::spawn(cx.background_executor(), move || lifecycle::rows_of(&home, &[id]));
                    Ok(read.await.pop())
                }
            };
            let request = row.and_then(|row| {
                let row = row.ok_or_else(|| "Nothing to archive yet: send a message first.".to_string())?;
                match ask {
                    Ask::Request(request) => Ok(request),
                    Ask::Intent(intent) => lifecycle::request(lifecycle::state(&row)?, intent).map_err(str::to_string),
                }
            });
            let reply = match request {
                Err(why) => Err(why),
                Ok(request) => {
                    let args = lifecycle::args(SessionId(at.id.clone()), request.clone());
                    let reply = match host {
                        Some(host) => decode(host.call(SESSION_ACTION, encode(&args)).await).map_err(host_error),
                        None => Ok(guard::spawn(cx.background_executor(), move || lifecycle::act(&home, &args)).await),
                    };
                    reply.map(|reply| (request, reply))
                }
            };
            ux::gone::update_in(&this, cx, |this, window, cx| {
                this.acting.remove(&at);
                if this.profile_generation != generation {
                    return;
                }
                this.lifecycle_answered(at, reply, window, cx);
            });
        })
        .detach();
    }

    fn lifecycle_answered(
        &mut self,
        at: Place,
        reply: Result<(Request, ActionReply), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.undo = None;
        match reply {
            Err(why) => self.note = Some(why.into()),
            Ok((_, ActionReply::Refused { refusal, row })) => {
                if let Some(row) = row {
                    self.take_row(&at, row, cx);
                }
                self.note = Some(lifecycle::sentence(refusal).into());
            }
            Ok((request, ActionReply::Done { row })) => {
                self.take_row(&at, row.clone(), cx);
                let name = lifecycle::named(&row);
                let filed = row.group == Group::Archived;
                match request {
                    Request::ArchiveNow { .. } | Request::Accept { .. } | Request::ArchiveAfter { .. } if filed => {
                        let note: Sentence = format!("Archived {name}").into();
                        if let Observation::Current { row: RowState::Archived { archive, .. } } = &row.observation {
                            let request = Request::Unarchive { archive: *archive };
                            self.undo = Some(Undo { note: note.clone(), at: at.clone(), request });
                        }
                        self.note = Some(note);
                        self.close_filed(&at, window, cx);
                    }
                    Request::ArchiveAfter { .. } => {
                        self.note = Some(format!("Scheduled {name} for archive").into());
                    }
                    Request::CancelArchive { .. } => self.note = Some("Archive cancelled".into()),
                    Request::Unarchive { .. } => self.note = Some(format!("Unarchived {name}").into()),
                    _ => {}
                }
            }
        }
        cx.notify();
        self.after_change(window, cx);
    }

    fn views_of(&self, at: &Place, cx: &App) -> Vec<SessionKey> {
        self.sessions
            .iter()
            .filter(|(_, v)| {
                let v = v.read(cx);
                v.session_id().as_deref() == Some(at.id.as_str()) && remote_of(v) == at.remote
            })
            .map(|(k, _)| *k)
            .collect()
    }

    fn take_row(&mut self, at: &Place, row: SessionRow, cx: &mut Context<Self>) {
        for key in self.views_of(at, cx) {
            if let Some(view) = self.sessions.get(&key) {
                view.update(cx, |v, cx| v.set_membership(row.clone(), cx));
            }
        }
        self.hub.update(cx, |h, cx| h.apply_row(at.remote.clone(), row, cx));
    }

    /// The tiles of a session the user filed here close, their unsent text kept as a detached tile's is; the window's
    /// last tile becomes a draft. One whose first message is still on its way stays.
    fn close_filed(&mut self, at: &Place, window: &mut Window, cx: &mut Context<Self>) {
        for key in self.views_of(at, cx) {
            if self.sessions.get(&key).is_some_and(|v| v.read(cx).is_sending()) {
                continue;
            }
            if self.float == Some(key) {
                self.float = None;
            }
            let kind = ViewKind::Session(key);
            let found = self
                .tabs
                .iter()
                .enumerate()
                .find_map(|(i, t)| t.tiles.iter().find(|(_, k)| **k == kind).map(|(id, _)| (i, *id)));
            let Some((i, id)) = found else { continue };
            if self.tabs[i].tiles.len() > 1 {
                let tab = &mut self.tabs[i];
                let focus = tab.focus;
                tab.set_focus(Focus::Tile(id));
                // A tab with more than one tile can always close one.
                if tab.close_tile().is_ok() && focus != Focus::Tile(id) {
                    tab.set_focus(focus);
                }
            } else if self.tabs.len() > 1 {
                self.tabs.remove(i);
                if self.active > i || self.active >= self.tabs.len() {
                    self.active -= 1;
                }
                self.share_left_bar();
            } else {
                let draft = self.new_draft(window, cx);
                let focus = self.tabs[i].focus;
                self.replace_tile(id, ViewKind::Session(draft), cx);
                if focus != Focus::Tile(id) {
                    self.tabs[i].set_focus(focus);
                }
            }
        }
    }

    /// Opens the stored session `row`, which no agent runs, to be read.
    pub(super) fn open_stored(&mut self, row: &SessionRow, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let session = self.new_session(window, cx);
        self.read_in(session, row, window, cx);
        self.restore_composer_draft(session, &row.id.0, window, cx);
        session
    }

    pub(super) fn read_in(&mut self, key: SessionKey, row: &SessionRow, window: &mut Window, cx: &mut Context<Self>) {
        self.opened.insert(key, row.id.0.clone());
        let host = self.local_host(window, cx);
        if let Some(view) = self.sessions.get(&key) {
            view.update(cx, |v, cx| v.read_stored(row, host, window, cx));
        }
        let id = row.id.0.clone();
        if let Some(view) = self.sessions.get(&key).map(Entity::downgrade) {
            self.hub.update(cx, |h, cx| h.hold_row(view, id, cx));
        }
    }

    /// A new listing: read tiles take their rows, or attach to an agent that now runs their session. `local` is when
    /// this machine's agents were asked for, when the listing brings them.
    pub(super) fn follow_stored(
        &mut self,
        local: Option<Instant>,
        remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let views: Vec<(SessionKey, Entity<SessionView>)> =
            self.sessions.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (key, view) in views {
            let v = view.read(cx);
            let Some(id) = v.session_id() else { continue };
            let at = Place { remote: remote_of(v), id };
            let since = v.reading_since();
            // An attached tile hears from its agent.
            let attached = since.is_none() && v.phase().connected() && v.membership().is_some();
            let listed = local
                .zip(since)
                .filter(|_| !self.starting.contains_key(&key) && self.roster.local.iter().any(|a| a.id == at.id));
            match listed {
                Some((asked, since)) if asked >= since => {
                    let mu = self.mu();
                    self.attach(key, at.id, false, &mu, window, cx);
                    continue;
                }
                // The agent named may have stopped before the tile began to read: ask again.
                Some(_) => {
                    let target = Target::Local { id: at.id.clone() };
                    self.hub.update(cx, |h, cx| h.confirm(&target, cx));
                }
                None => {}
            }
            if !attached && let Some(row) = self.held_row(&at) {
                view.update(cx, |v, cx| v.set_membership(row, cx));
            }
        }
        if remote {
            self.learn_remote(false, window, cx);
        }
    }

    /// Reads from each remote's host what the sessions of its listed agents are: when its listing changed or its last
    /// read failed, and, with `again`, whether or not either did.
    pub(super) fn learn_remote(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut listed: BTreeMap<String, Vec<(String, i64)>> = BTreeMap::new();
        for r in &self.roster.remote {
            let (host, id) = watch::remote_key(r);
            if self.roster.host_commands.contains_key(&host) {
                listed.entry(host).or_default().push((id, r.modified.map_or(0, watch::unix)));
            }
        }
        for (name, mut agents) in listed {
            agents.sort();
            if self.reading.contains(&name) || (!again && self.asked.get(&name) == Some(&agents)) {
                continue;
            }
            let Some(host) = self.remote_host(&name, window, cx) else { continue };
            self.reading.insert(name.clone());
            let generation = self.profile_generation;
            cx.spawn(async move |this, cx| {
                let wanted = agents.iter().map(|(id, _)| id.clone()).collect();
                let rows = rows_on(&host, wanted).await;
                ux::gone::update(&this, cx, |this, cx| {
                    if this.profile_generation != generation {
                        return;
                    }
                    this.reading.remove(&name);
                    match rows {
                        Ok(rows) => {
                            this.unread_hosts.remove(&name);
                            this.asked.insert(name.clone(), agents);
                            for row in rows {
                                this.hub.update(cx, |h, cx| h.apply_row(Some(name.clone()), row, cx));
                            }
                        }
                        Err(why) => {
                            this.asked.remove(&name);
                            if this.unread_hosts.insert(name.clone()) {
                                this.show_note(format!("Cannot read the sessions of {name}: {why}"), cx);
                            }
                        }
                    }
                });
            })
            .detach();
        }
    }

    /// The spend of each session on screen, by id.
    pub(crate) fn session_costs(&self, cx: &App) -> Vec<(String, f64)> {
        self.sessions
            .values()
            .filter_map(|v| {
                let v = v.read(cx);
                Some((v.session_id()?, v.agent().status.cost)).filter(|(_, cost)| *cost > 0.0)
            })
            .collect()
    }
}
