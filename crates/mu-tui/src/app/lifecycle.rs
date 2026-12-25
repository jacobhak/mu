//! `/archive`, `/unarchive` and what the terminal shows of a session's membership. Everything goes
//! through the host, so it works the same against a remote one.

use super::*;
use mu_base::lifecycle::{
    ActionArgs, ActionReply, Group, ListArgs, ListPage, Observation, OperationId, PendingFinish, Refusal, Request,
    RowState, SESSION_ACTION, SESSION_LIST, Scope, SessionId, SessionRow,
};
use mu_session::session::list::{SessionInfo, id_of};
use std::collections::HashSet;
use std::path::Path;

/// Most pages of archived sessions read to mark the resume picker.
const MARK_PAGES: usize = 10;

/// When a session's membership is looked at unasked.
#[derive(Clone, Copy, PartialEq)]
enum Moment {
    Opened,
    TurnEnded,
}

/// A host without the calls; stopping the agent is never a substitute.
fn host_error(e: String) -> String {
    if e.contains("has no call") || e.contains("requires wire") {
        "this host cannot archive sessions: update mu there".into()
    } else {
        e
    }
}

fn title_of(row: &SessionRow) -> String {
    let title = row.title.lines().next().unwrap_or_default().trim();
    if title.is_empty() { "this session".into() } else { trunc(title, 60) }
}

/// Ends the detail of an archived session in the picker.
pub(super) const ARCHIVED_MARK: &str = " · archived";

fn archived_notice(row: &SessionRow) -> String {
    format!("Archived {} · /unarchive to undo", title_of(row))
}

impl App {
    /// The conversation on screen: the one being read, else the agent's.
    fn session_id(&self) -> Option<SessionId> {
        let path = match &self.cold {
            Some(c) => c.path.as_path(),
            None => Path::new(self.agent.status.session_path.as_deref()?),
        };
        Some(SessionId(id_of(path)))
    }

    /// The host's row of the session `id`; `None` while it has none (nothing sent yet).
    fn with_row(&mut self, id: SessionId, then: impl FnOnce(&mut App, Result<Option<SessionRow>, String>) + 'static) {
        let args = ListArgs { scope: Scope::All, query: id.0.clone(), cursor: None };
        self.host_call(SESSION_LIST, &args, move |app, r: Result<ListPage, String>| {
            then(app, r.map(|page| page.rows.into_iter().find(|row| row.id == id)).map_err(host_error))
        });
    }

    /// Runs `then` with the current state of this session, or says why there is none.
    fn with_state(&mut self, then: impl FnOnce(&mut App, RowState) + 'static) {
        const NOTHING: &str = "nothing to archive yet: send a message first";
        let Some(id) = self.session_id() else { return self.error(NOTHING) };
        let asked = id.clone();
        self.with_row(id, move |app, row| {
            // Another session is on screen by now: the command was not about it.
            if app.session_id() != Some(asked) {
                return;
            }
            match row {
                Ok(Some(row)) => match row.observation {
                    Observation::Current { row } => then(app, row),
                    Observation::Unavailable { reason } => app.error(&reason.to_string()),
                },
                Ok(None) => app.error(NOTHING),
                Err(e) => app.error(&e),
            }
        });
    }

    pub(super) fn cmd_archive(&mut self, arg: &str) {
        const NEEDS_YOU: &str = "answer the pending request first";
        const ARCHIVED: &str = "already archived · /unarchive to restore it";
        match arg.trim() {
            "" => self.with_state(|app, state| match state {
                RowState::Idle { offer: Some(offer), .. } => app.lifecycle_action(Request::Accept { offer }),
                RowState::Idle { revision, .. } => app.lifecycle_action(Request::ArchiveNow { revision }),
                RowState::Working { pending: Some((_, PendingFinish::UserArchive)), .. } => {
                    app.notice("already set to archive when finished · /archive cancel")
                }
                RowState::Working { .. } => {
                    app.error("the session is busy: /archive when-finished archives it once it finishes")
                }
                RowState::NeedsYou { .. } => app.error(NEEDS_YOU),
                RowState::Archived { .. } => app.notice(ARCHIVED),
            }),
            "when-finished" => self.with_state(|app, state| match state {
                RowState::Working { pending: Some((_, PendingFinish::UserArchive)), .. } => {
                    app.notice("already set to archive when finished · /archive cancel")
                }
                RowState::Working { work, .. } => app.lifecycle_action(Request::ArchiveAfter { work }),
                RowState::Idle { .. } => app.error("the session is not busy: /archive archives it now"),
                RowState::NeedsYou { .. } => app.error(NEEDS_YOU),
                RowState::Archived { .. } => app.notice(ARCHIVED),
            }),
            "cancel" => self.with_state(|app, state| match state {
                RowState::Working {
                    pending: Some((pending, PendingFinish::UserArchive | PendingFinish::AgentArchive)),
                    ..
                } => app.lifecycle_action(Request::CancelArchive { pending }),
                _ => app.notice("no archive is pending"),
            }),
            _ => self.error("usage: /archive [when-finished|cancel]"),
        }
    }

    pub(super) fn cmd_unarchive(&mut self, arg: &str) {
        if !arg.trim().is_empty() {
            return self.error("usage: /unarchive");
        }
        self.with_state(|app, state| match state {
            RowState::Archived { archive, .. } => app.lifecycle_action(Request::Unarchive { archive }),
            _ => app.notice("this session is not archived"),
        });
    }

    fn lifecycle_action(&mut self, request: Request) {
        let Some(session) = self.session_id() else { return };
        let operation = OperationId(uuid::Uuid::new_v4().to_string());
        let args = ActionArgs { session: session.clone(), operation, request: request.clone() };
        self.acting = Some(session.clone());
        self.host_call(SESSION_ACTION, &args, move |app, r: Result<ActionReply, String>| {
            if app.acting.as_ref() == Some(&session) {
                app.acting = None;
            }
            let current = app.session_id().as_ref() == Some(&session);
            match r {
                Ok(ActionReply::Done { row }) => {
                    if current {
                        app.membership = Some((session, row.group == Group::Archived));
                    }
                    let said = match request {
                        Request::ArchiveNow { .. } | Request::Accept { .. } => archived_notice(&row),
                        Request::ArchiveAfter { .. } if row.group == Group::Archived => archived_notice(&row),
                        Request::ArchiveAfter { .. } => {
                            format!("will archive {} when it finishes · /archive cancel", title_of(&row))
                        }
                        Request::CancelArchive { .. } => "archive cancelled".into(),
                        Request::Unarchive { .. } => format!("Unarchived {}", title_of(&row)),
                        Request::Dismiss { .. } => return,
                    };
                    app.notice(&said);
                }
                // A refusal about a session no longer on screen would read as one about this one.
                _ if !current => {}
                Ok(ActionReply::Refused { refusal: Refusal::Changed, .. }) => {
                    app.error("the session has changed: try again")
                }
                Ok(ActionReply::Refused { refusal: Refusal::Busy, .. }) => {
                    app.error("the session is busy: /archive when-finished archives it once it finishes")
                }
                Ok(ActionReply::Refused { refusal, .. }) => app.error(&refusal.to_string()),
                Err(e) => app.error(&host_error(e)),
            }
        });
    }

    /// The held session's state changed somewhere: looks its row up. A turn's end says for itself.
    pub(super) fn refresh_membership(&mut self) {
        if self.agent.running || self.cold.is_some() {
            return;
        }
        let Some(id) = self.session_id() else { return };
        self.with_row(id, |app, row| {
            if let Ok(Some(row)) = row {
                app.membership_changed(&row);
            }
        });
    }

    /// A row that changed, maybe from another device.
    pub(super) fn membership_changed(&mut self, row: &SessionRow) {
        let Observation::Current { row: state } = &row.observation else { return };
        let archived = matches!(state, RowState::Archived { .. });
        if let Some(Overlay::Session { pick }) = &mut self.dialogs.shown
            && let Some(item) = pick.item_mut(|path| id_of(path) == row.id.0)
        {
            let age = item.detail.strip_suffix(ARCHIVED_MARK).unwrap_or(&item.detail);
            item.detail = if archived { format!("{age}{ARCHIVED_MARK}") } else { age.to_string() };
        }
        // Not recorded while a turn runs, so that its end still says what it settled into.
        if self.agent.running || self.session_id().as_ref() != Some(&row.id) {
            return;
        }
        let before = self.membership.replace((row.id.clone(), archived));
        let was = before.is_some_and(|(id, archived)| id == row.id && archived);
        if was == archived || self.acting.as_ref() == Some(&row.id) {
            return;
        }
        if archived {
            self.notice(&archived_notice(row));
        } else {
            self.notice(&format!("Unarchived {}", title_of(row)));
        }
    }

    /// Another session came on screen: says if it is archived or offers to be.
    pub(super) fn note_opened_session(&mut self) {
        if self.agent.status.session_path == self.seen_session {
            return;
        }
        self.seen_session.clone_from(&self.agent.status.session_path);
        if !self.agent.running {
            self.note_membership(Moment::Opened);
        }
    }

    /// The turn may have settled into an offer or an archive.
    pub(super) fn note_turn_end(&mut self) {
        // A turn of the agent's session says nothing about another one being read.
        if self.cold.as_ref().is_none_or(|c| c.claiming()) {
            self.note_membership(Moment::TurnEnded);
        }
    }

    /// A stored conversation came on screen without the agent taking it.
    pub(super) fn note_read_session(&mut self) {
        self.note_membership(Moment::Opened);
    }

    /// Silent when the host cannot say: nothing was asked for.
    fn note_membership(&mut self, moment: Moment) {
        let Some(id) = self.session_id() else { return };
        if moment == Moment::Opened {
            self.membership = None;
        }
        let asked = id.clone();
        self.with_row(id, move |app, row| {
            let Ok(Some(row)) = row else { return };
            if app.session_id() != Some(asked) || app.agent.running {
                return;
            }
            let Observation::Current { row: state } = &row.observation else { return };
            let now = (row.id.clone(), matches!(state, RowState::Archived { .. }));
            let told = app.membership.replace(now.clone()) == Some(now);
            match state {
                RowState::Archived { .. } if told => {}
                RowState::Archived { .. } if moment == Moment::TurnEnded => app.notice(&archived_notice(&row)),
                RowState::Archived { .. } => app.notice("Archived · /unarchive to restore it, or send a message"),
                RowState::Idle { offer: Some(_), .. } => app.notice("archive offered · /archive accepts it"),
                _ => {}
            }
        });
    }

    /// Calls `then` with `list` and the ids of those of them that are archived (none if the host
    /// cannot say).
    pub(super) fn with_archived(
        &mut self,
        list: Vec<SessionInfo>,
        then: impl FnOnce(&mut App, Vec<SessionInfo>, HashSet<String>) + 'static,
    ) {
        if list.is_empty() {
            return then(self, list, HashSet::new());
        }
        self.archived_page(list, HashSet::new(), None, 1, then);
    }

    fn archived_page(
        &mut self,
        list: Vec<SessionInfo>,
        mut found: HashSet<String>,
        cursor: Option<String>,
        page: usize,
        then: impl FnOnce(&mut App, Vec<SessionInfo>, HashSet<String>) + 'static,
    ) {
        let args = ListArgs { scope: Scope::Archived, query: self.cwd.to_string_lossy().into_owned(), cursor };
        self.host_call(SESSION_LIST, &args, move |app, r: Result<ListPage, String>| {
            let Ok(reply) = r else { return then(app, list, found) };
            let oldest = list
                .iter()
                .filter_map(|s| s.modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .min()
                .unwrap_or_default();
            // Both lists are newest first.
            let past = reply.rows.last().is_some_and(|r| r.modified < oldest);
            found.extend(reply.rows.into_iter().map(|r| r.id.0));
            match reply.next_cursor {
                Some(next) if !past && page < MARK_PAGES => app.archived_page(list, found, Some(next), page + 1, then),
                _ => then(app, list, found),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::{in_local, test_app_with_commands, transcript_text};
    use super::*;
    use crate::host::{Answer, HostInfo, Pushed};
    use crate::widgets::overlay::Overlay;
    use mu_base::lifecycle::{Group, Quiet, Revision, WorkToken};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use tokio::sync::mpsc::UnboundedReceiver;

    type Calls = Rc<RefCell<Vec<(String, Value)>>>;

    struct Fake {
        info: HostInfo,
        calls: Calls,
        replies: HashMap<&'static str, Result<Value, String>>,
        /// Holds back the next answer until it is sent on.
        gate: RefCell<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    impl Host for Fake {
        fn info(&self) -> &HostInfo {
            &self.info
        }

        fn call(&self, name: &str, args: Value) -> Answer {
            self.calls.borrow_mut().push((name.to_string(), args));
            let reply = self.replies.get(name).cloned().unwrap_or_else(|| Err(format!("the host has no call {name}")));
            match self.gate.borrow_mut().take() {
                Some(gate) => Answer::Pending(Box::pin(async move {
                    let _ = gate.await;
                    reply
                })),
                None => Answer::Ready(reply),
            }
        }

        fn pushed(&self) -> Option<UnboundedReceiver<Pushed>> {
            None
        }
    }

    fn row(state: RowState) -> SessionRow {
        SessionRow {
            id: "abc".into(),
            path: "/s/2026-01-01_abc.jsonl".into(),
            title: "Retry dropped streams".into(),
            cwd: "/w".into(),
            modified: 0,
            group: state.group(),
            observation: Observation::Current { row: state },
        }
    }

    fn idle(offer: bool) -> RowState {
        RowState::Idle {
            revision: Revision(3),
            holder: Quiet::Dormant,
            offer: offer.then(|| mu_base::lifecycle::OfferToken { revision: Revision(3), reply: "r".into() }),
        }
    }

    fn working() -> RowState {
        RowState::Working {
            work: WorkToken { revision: Revision(3), runtime: "rt".into(), work: "w".into() },
            pending: None,
        }
    }

    fn app_with(state: Option<RowState>) -> (App, Calls) {
        let history = std::env::temp_dir().join(format!("mu-archive-{}", uuid::Uuid::new_v4())).join("h.jsonl");
        let (mut app, _cmds) = test_app_with_commands(history);
        let calls = Calls::default();
        let mut replies = HashMap::new();
        if let Some(state) = state {
            let page = ListPage { rows: vec![row(state.clone())], next_cursor: None };
            replies.insert(SESSION_LIST, Ok(serde_json::to_value(page).unwrap()));
            let done = ActionReply::Done { row: row(state) };
            replies.insert(SESSION_ACTION, Ok(serde_json::to_value(done).unwrap()));
        }
        app.host = Rc::new(Fake { info: HostInfo::default(), calls: calls.clone(), replies, gate: Default::default() });
        app.agent.status.session_path = Some("/s/2026-01-01_abc.jsonl".into());
        (app, calls)
    }

    fn requests(calls: &Calls) -> Vec<Value> {
        calls.borrow().iter().filter(|(n, _)| n == SESSION_ACTION).map(|(_, a)| a["request"].clone()).collect()
    }

    #[test]
    fn archive_files_an_idle_session_and_names_the_way_back() {
        let (mut app, calls) = app_with(Some(idle(false)));
        app.submit("/archive".into(), false);
        assert_eq!(requests(&calls), [json!({"op": "archive_now", "revision": 3})]);
        assert_eq!(calls.borrow()[0].1, json!({"scope": "all", "query": "abc", "cursor": null}));
        assert!(transcript_text(&app).contains("Archived Retry dropped streams · /unarchive to undo"));
    }

    #[test]
    fn archive_accepts_a_pending_offer() {
        let (mut app, calls) = app_with(Some(idle(true)));
        app.submit("/archive".into(), false);
        assert_eq!(requests(&calls)[0]["op"], "accept");
    }

    #[test]
    fn a_busy_session_is_only_archived_when_finished() {
        let (mut app, calls) = app_with(Some(working()));
        app.agent.running = true;
        app.submit("/archive".into(), false);
        assert!(requests(&calls).is_empty());
        assert!(transcript_text(&app).contains("/archive when-finished"));
        app.submit("/archive when-finished".into(), false);
        assert_eq!(requests(&calls)[0]["op"], "archive_after");
    }

    #[test]
    fn an_older_host_is_reported_and_nothing_else_is_asked_of_it() {
        let (mut app, calls) = app_with(None);
        app.submit("/archive".into(), false);
        assert!(transcript_text(&app).contains("this host cannot archive sessions"));
        assert_eq!(calls.borrow().iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(), [SESSION_LIST]);
    }

    #[test]
    fn a_turn_that_ends_with_an_offer_hints_at_archive() {
        let (mut app, calls) = app_with(Some(idle(true)));
        app.on_agent(AgentEvent::TurnEnd { aborted: false });
        assert!(transcript_text(&app).contains("/archive accepts it"));
        assert!(requests(&calls).is_empty());
    }

    #[test]
    fn opening_an_archived_session_says_so_and_changes_nothing() {
        let state =
            RowState::Archived { holder: Quiet::Dormant, archive: mu_base::lifecycle::ArchiveToken(Revision(3)) };
        assert_eq!(state.group(), Group::Archived);
        let (mut app, calls) = app_with(Some(state));
        app.note_opened_session();
        assert!(transcript_text(&app).contains("Archived · /unarchive"));
        assert!(requests(&calls).is_empty());
    }

    fn archived() -> RowState {
        RowState::Archived { holder: Quiet::Dormant, archive: mu_base::lifecycle::ArchiveToken(Revision(3)) }
    }

    fn push(app: &mut App, row: SessionRow) {
        app.on_pushed(Pushed { name: mu_base::lifecycle::SESSION_CHANGED.into(), data: json!(row) });
    }

    #[test]
    fn a_change_from_elsewhere_is_said_once() {
        let (mut app, calls) = app_with(None);
        push(&mut app, SessionRow { id: "other".into(), ..row(archived()) });
        assert!(!transcript_text(&app).contains("Archived"));
        push(&mut app, row(archived()));
        push(&mut app, row(archived()));
        assert_eq!(transcript_text(&app).matches("Archived Retry dropped streams").count(), 1);
        push(&mut app, row(idle(false)));
        assert!(transcript_text(&app).contains("Unarchived Retry dropped streams"));
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn a_change_in_the_held_session_looks_its_row_up() {
        let (mut app, calls) = app_with(Some(archived()));
        app.on_agent(AgentEvent::Lifecycle);
        assert!(transcript_text(&app).contains("Archived Retry dropped streams"));
        assert!(requests(&calls).is_empty());
    }

    #[test]
    fn a_change_from_elsewhere_marks_the_open_picker() {
        let (mut app, _calls) = app_with(None);
        let item = crate::widgets::select::Item { label: "abc".into(), detail: "1h".into() };
        let pick = crate::widgets::picker::Picker::from_rows(
            vec![(item, std::path::PathBuf::from("/s/2026-01-01_abc.jsonl"))],
            |i| crate::widgets::select::Select::new("t", i),
        );
        app.dialogs.shown = Some(Overlay::Session { pick });
        for (state, detail) in [(archived(), "1h · archived"), (idle(false), "1h")] {
            push(&mut app, row(state));
            let Some(Overlay::Session { pick }) = &app.dialogs.shown else { panic!("no picker") };
            assert_eq!(pick.sel.items[0].detail, detail);
        }
    }

    #[test]
    fn an_answer_that_arrives_over_another_session_acts_on_nothing() {
        let (mut app, calls) = app_with(Some(idle(false)));
        let (release, gate) = tokio::sync::oneshot::channel();
        let page = ListPage { rows: vec![row(idle(false))], next_cursor: None };
        app.host = Rc::new(Fake {
            info: HostInfo::default(),
            calls: calls.clone(),
            replies: HashMap::from([(SESSION_LIST, Ok(json!(page)))]),
            gate: RefCell::new(Some(gate)),
        });
        let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
        app.ui_tx = ui_tx;
        in_local(async {
            app.submit("/archive".into(), false);
            app.agent.status.session_path = Some("/s/2026-01-01_next.jsonl".into());
            release.send(()).unwrap();
            app.on_ui(ui_rx.recv().await.unwrap());
        });
        assert!(requests(&calls).is_empty());
    }

    #[test]
    fn the_resume_picker_marks_archived_sessions() {
        let state =
            RowState::Archived { holder: Quiet::Dormant, archive: mu_base::lifecycle::ArchiveToken(Revision(3)) };
        let (mut app, _calls) = app_with(Some(state));
        let session = |name: &str| SessionInfo {
            path: format!("/s/2026-01-01_{name}.jsonl").into(),
            title: Some(name.into()),
            first_prompt: String::new(),
            modified: std::time::UNIX_EPOCH,
            cwd: None,
            prs: Default::default(),
        };
        let pick = crate::widgets::picker::Picker::placeholder(vec![], |i| crate::widgets::select::Select::new("t", i));
        app.dialogs.shown = Some(Overlay::Session { pick });
        app.with_archived(vec![session("abc"), session("def")], |app, list, archived| {
            app.show_sessions(list, &archived)
        });
        let Some(Overlay::Session { pick }) = &app.dialogs.shown else { panic!("no picker") };
        let details: Vec<_> = pick.sel.items.iter().map(|i| i.detail.ends_with("· archived")).collect();
        assert_eq!(details, [true, false]);
    }
}
