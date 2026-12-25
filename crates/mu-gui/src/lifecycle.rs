//! Session membership (Active or Archived) as the app reads and changes it. This machine's is read and changed through
//! the lifecycle store, which hands an action on a held session to its holder; a remote's goes through its host
//! process or a tile's agent. Everything that touches files blocks: run it off the UI thread.

use mu_base::lifecycle::{
    ActionArgs, ActionReply, ListArgs, Observation, OperationId, PendingFinish, Refusal, Request, RowAction, RowState,
    Scope, SessionId, SessionRow,
};
use mu_common::paths::Home;
use mu_session::session::lifecycle::Store;
use mu_session::session::list::id_of;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// How many archived sessions a listing holds.
pub const ARCHIVED_SCAN: usize = 100;

/// The Active sessions of the profile and, when `archived`, the newest archived ones.
pub fn list(home: &Home, archived: bool) -> Result<Vec<SessionRow>, String> {
    crate::guard::blocking("listing the sessions");
    let store = Store::new(home.clone());
    let mut out = Vec::new();
    let mut read = |scope, enough: usize, pages: usize| -> Result<(), String> {
        let mut cursor = None;
        let start = out.len();
        for _ in 0..pages {
            let page = store.list(&ListArgs { scope, query: String::new(), cursor })?;
            out.extend(page.rows);
            cursor = page.next_cursor;
            if cursor.is_none() || out.len() - start >= enough {
                break;
            }
        }
        Ok(())
    };
    read(Scope::Active, usize::MAX, usize::MAX)?;
    if archived {
        read(Scope::Archived, ARCHIVED_SCAN, ARCHIVED_SCAN)?;
    }
    Ok(out)
}

/// The current rows of the sessions `ids` that have a file.
pub fn rows_of(home: &Home, ids: &[String]) -> Vec<SessionRow> {
    crate::guard::blocking("reading sessions");
    let store = Store::new(home.clone());
    // One walk of the folders for all of `ids`: resolving each by itself walks them again every time.
    let mut files: HashMap<&str, Vec<PathBuf>> = ids.iter().map(|id| (id.as_str(), Vec::new())).collect();
    let buckets = std::fs::read_dir(home.profile_home().join("sessions"));
    for bucket in buckets.into_iter().flatten().flatten() {
        for path in std::fs::read_dir(bucket.path()).into_iter().flatten().flatten().map(|e| e.path()) {
            if path.extension().is_some_and(|x| x == "jsonl")
                && let Some(found) = files.get_mut(id_of(&path).as_str())
            {
                found.push(path);
            }
        }
    }
    // A session with no file yet, such as a new agent's, has no row; nor has an id two files claim.
    ids.iter()
        .filter_map(|id| match files.get(id.as_str())?.as_slice() {
            [path] => store.current_row(path),
            _ => None,
        })
        .collect()
}

pub fn args(session: SessionId, request: Request) -> ActionArgs {
    ActionArgs { session, operation: OperationId(uuid::Uuid::new_v4().to_string()), request }
}

pub fn act(home: &Home, args: &ActionArgs) -> ActionReply {
    crate::guard::blocking("changing a session");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    Store::new(home.clone()).act(args, now)
}

/// The folders a listing depends on, and when each last changed.
pub type Stamp = Vec<(std::path::PathBuf, Result<SystemTime, std::io::ErrorKind>)>;

/// Changes when a record, a holder or a session file is made or removed: what a listing read is then stale. Cheap, so
/// that it can be asked on a timer.
pub fn stamp(home: &Home) -> Stamp {
    crate::guard::blocking("looking at the session folders");
    let profile = home.profile_home();
    let mut dirs = vec![profile.join("session-state"), profile.join("run")];
    let cwd = std::env::current_dir().unwrap_or_else(|_| mu_common::paths::home());
    // gate: allow(swallowed-error) no session folder yet has nothing to watch
    if let Some(Ok(projects)) = home.session_dir(&cwd).parent().map(std::fs::read_dir) {
        dirs.extend(projects.filter_map(Result::ok).map(|e| e.path()));
    }
    dirs.sort();
    dirs.into_iter()
        .map(|d| {
            let at = std::fs::metadata(&d).and_then(|m| m.modified()).map_err(|e| e.kind());
            (d, at)
        })
        .collect()
}

/// What the user asks of a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent {
    /// The one contextual action: the row's key and button, the menu, the offer's button.
    Toggle,
    /// `/archive`.
    Archive,
    /// `/archive when-finished`.
    WhenFinished,
    /// `/archive cancel`.
    Cancel,
    /// `/unarchive`.
    Unarchive,
}

const NEEDS_YOU: &str = "Answer the pending request first.";

/// The request `intent` makes against `state`, or why there is none.
pub fn request(state: &RowState, intent: Intent) -> Result<Request, &'static str> {
    use RowState::*;
    let user_pending = matches!(state, Working { pending: Some((_, PendingFinish::UserArchive)), .. });
    match (intent, state) {
        (_, NeedsYou { .. }) => Err(NEEDS_YOU),
        (Intent::Toggle | Intent::Archive, Idle { offer: Some(offer), .. }) => {
            Ok(Request::Accept { offer: offer.clone() })
        }
        (Intent::Toggle, _) => Ok(match state.action().ok_or(NEEDS_YOU)? {
            RowAction::Archive(r)
            | RowAction::ArchiveWhenFinished(r)
            | RowAction::CancelArchive(r)
            | RowAction::Unarchive(r) => r,
        }),
        (Intent::Archive, Idle { revision, .. }) => Ok(Request::ArchiveNow { revision: *revision }),
        (Intent::Archive | Intent::WhenFinished, _) if user_pending => {
            Err("Already set to archive when finished: /archive cancel.")
        }
        (Intent::Archive, Working { .. }) => {
            Err("The session is busy: /archive when-finished archives it once it finishes.")
        }
        (Intent::WhenFinished, Working { work, .. }) => Ok(Request::ArchiveAfter { work: work.clone() }),
        (Intent::WhenFinished, Idle { .. }) => Err("The session is not busy: /archive archives it now."),
        (Intent::Archive | Intent::WhenFinished, Archived { .. }) => Err("Already archived: /unarchive restores it."),
        (Intent::Cancel, Working { pending: Some((token, finish)), .. }) if *finish != PendingFinish::AgentOffer => {
            Ok(Request::CancelArchive { pending: token.clone() })
        }
        (Intent::Cancel, _) => Err("No archive is pending."),
        (Intent::Unarchive, Archived { archive, .. }) => Ok(Request::Unarchive { archive: *archive }),
        (Intent::Unarchive, _) => Err("This session is not archived."),
    }
}

/// The current state of `row`, which alone allows an action.
pub fn state(row: &SessionRow) -> Result<&RowState, String> {
    match &row.observation {
        Observation::Current { row } => Ok(row),
        Observation::Unavailable { reason } => Err(sentence(*reason)),
    }
}

/// The menu's label of the contextual action; `None` while a request waits.
pub fn label(state: &RowState) -> Option<&'static str> {
    Some(match state.action()? {
        RowAction::Archive(_) => "Archive Session",
        RowAction::ArchiveWhenFinished(_) => "Archive When Finished",
        RowAction::CancelArchive(_) => "Cancel Archive",
        RowAction::Unarchive(_) => "Unarchive Session",
    })
}

/// The menu's item for `row`: its label and the request a press on it makes, against the state the label shows.
/// `None` while nothing can be asked of it.
pub fn shown_action(row: &SessionRow) -> Option<(&'static str, Request)> {
    let Observation::Current { row: state } = &row.observation else { return None };
    match (label(state), request(state, Intent::Toggle)) {
        (Some(label), Ok(request)) => Some((label, request)),
        _ => None,
    }
}

/// The row is to be archived when its work finishes.
pub fn pending(row: &SessionRow) -> bool {
    matches!(
        row.observation,
        Observation::Current { row: RowState::Working { pending: Some((_, PendingFinish::UserArchive)), .. } }
    )
}

pub fn sentence(refusal: Refusal) -> String {
    match refusal {
        Refusal::Changed => "The session has changed: try again.".into(),
        Refusal::Busy => "The session is busy: archive it again to archive when it finishes.".into(),
        other => crate::ux::copy::sentence(&other.to_string()).into_owned(),
    }
}

/// A title short enough for a line of the status bar.
pub fn named(row: &SessionRow) -> String {
    let title = crate::watch::plain_line(&row.title);
    if title.is_empty() {
        "this session".into()
    } else if title.chars().count() > 60 {
        format!("“{}…”", title.chars().take(59).collect::<String>())
    } else {
        format!("“{title}”")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::lifecycle::{ArchiveToken, OfferToken, PendingToken, Quiet, Revision, Sequence, WorkToken};

    fn work() -> WorkToken {
        WorkToken { revision: Revision(3), runtime: "r".into(), work: "w".into() }
    }

    #[test]
    fn every_active_session_is_listed_however_many_and_rows_are_read_by_id() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        // What is older than the first set-up of the lifecycle state reads as archived: set it up first, and name the
        // files as written after it.
        assert!(list(&home, false).unwrap().is_empty());
        let sessions = home.session_dir(dir.path());
        std::fs::create_dir_all(&sessions).unwrap();
        let count = 1_001;
        for n in 0..count {
            let header = format!(r#"{{"type":"session","version":3,"id":"s{n}","cwd":"/w"}}"#);
            let user = r#"{"type":"message","id":"e1","parentId":null,"message":{"role":"user","content":"hi","timestamp":1}}"#;
            std::fs::write(sessions.join(format!("9999-01-01_s{n}.jsonl")), format!("{header}\n{user}\n")).unwrap();
        }
        assert_eq!(list(&home, false).unwrap().len(), count);
        let found = rows_of(&home, &["s0".into(), "s1000".into(), "gone".into()]);
        assert_eq!(found.iter().map(|r| r.id.0.as_str()).collect::<Vec<_>>(), ["s0", "s1000"]);
    }

    #[test]
    fn the_one_action_follows_the_state_and_an_offer_is_accepted() {
        let idle = RowState::Idle { revision: Revision(2), holder: Quiet::Dormant, offer: None };
        assert_eq!(request(&idle, Intent::Toggle), Ok(Request::ArchiveNow { revision: Revision(2) }));
        assert_eq!(label(&idle), Some("Archive Session"));
        let offer = OfferToken { revision: Revision(2), reply: "m1".into() };
        let offered = RowState::Idle { revision: Revision(2), holder: Quiet::Dormant, offer: Some(offer.clone()) };
        assert_eq!(request(&offered, Intent::Toggle), Ok(Request::Accept { offer }));
        let busy = RowState::Working { work: work(), pending: None };
        assert_eq!(request(&busy, Intent::Toggle), Ok(Request::ArchiveAfter { work: work() }));
        assert!(request(&busy, Intent::Archive).unwrap_err().contains("when-finished"), "never silently deferred");
        let pending = PendingToken { work: work(), sequence: Sequence(1) };
        let waiting = RowState::Working { work: work(), pending: Some((pending.clone(), PendingFinish::UserArchive)) };
        assert_eq!(request(&waiting, Intent::Toggle), Ok(Request::CancelArchive { pending }));
        assert_eq!(label(&waiting), Some("Cancel Archive"));
        let archived = RowState::Archived { holder: Quiet::Dormant, archive: ArchiveToken(Revision(4)) };
        assert_eq!(request(&archived, Intent::Toggle), Ok(Request::Unarchive { archive: ArchiveToken(Revision(4)) }));
        let asking = RowState::NeedsYou { runtime: "r".into(), request: "q".into() };
        assert_eq!(request(&asking, Intent::Toggle), Err(NEEDS_YOU));
        assert_eq!(label(&asking), None);
    }
}
