//! `mu session list`, `archive` and `unarchive` (which of this profile's sessions are Active or Archived),
//! and `handoff`.

use anyhow::Result;
use mu_base::lifecycle::{
    ActionArgs, ActionReply, ListArgs, Observation, OperationId, PendingFinish, Refusal, Request, RowState, Scope,
    SessionRow, TOOL_REFUSAL, tool_invoked,
};
use mu_common::paths::Home;
use mu_session::session::lifecycle::Store;
use mu_session::session::list;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// List sessions, newest first, one per line: id, state, directory, title. Active ones unless a flag says otherwise.
    List {
        /// Only sessions whose id, title or directory contain every word of this.
        query: Option<String>,
        /// Archived sessions.
        #[arg(long, conflicts_with = "all")]
        archived: bool,
        /// Active and archived sessions.
        #[arg(long)]
        all: bool,
        /// One JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Open a session in the terminal UI. One that no process holds is only read until you send a message.
    /// It stays Active or Archived.
    Open {
        /// Session id (prefix).
        id: String,
    },
    /// File a session away. History, files and running processes are left alone. A busy session is refused.
    /// Exit codes: 0 done or already so, 1 refused.
    Archive {
        /// Session id (prefix).
        id: String,
        /// Archive a busy session once its current work succeeds. An idle one is refused.
        #[arg(long, conflicts_with = "cancel")]
        when_finished: bool,
        /// Cancel a pending --when-finished.
        #[arg(long)]
        cancel: bool,
    },
    /// Make an archived session Active again, without starting an agent. Exit codes: 0 done or already so, 1 refused.
    Unarchive {
        /// Session id (prefix).
        id: String,
    },
    /// Print a brief of a session to start a fresh one with. The session is only read.
    Handoff {
        /// Session id (prefix).
        id: String,
        /// Build it from the session file, without a model (the only kind there is).
        #[arg(long, required = true)]
        local: bool,
    },
}

pub fn handoff(id: &str) -> Result<i32> {
    let brief = std::env::current_dir()
        .map_err(anyhow::Error::from)
        .and_then(|cwd| mu_session::session::handoff::brief(&list::find_id(&cwd, id)?));
    match brief {
        Ok(Some(brief)) => print!("{brief}"),
        Ok(None) => {
            eprintln!("mu session handoff: no recorded task to hand off");
            return Ok(1);
        }
        Err(e) => {
            eprintln!("mu session handoff: {e:#}");
            return Ok(1);
        }
    }
    Ok(0)
}

#[derive(Clone, Copy)]
pub enum Change {
    Archive,
    WhenFinished,
    Cancel,
    Unarchive,
}

fn store() -> Store {
    Store::new(Home::from_env())
}

pub fn list(scope: Scope, query: String, json: bool) -> Result<i32> {
    let store = store();
    let mut args = ListArgs { scope, query, cursor: None };
    let mut any = false;
    loop {
        let page = match store.list(&args) {
            Ok(page) => page,
            Err(e) => {
                eprintln!("mu session list: {e}");
                return Ok(1);
            }
        };
        for row in &page.rows {
            any = true;
            if json {
                println!("{}", serde_json::to_string(row)?);
            } else {
                let title = row.title.split_whitespace().collect::<Vec<_>>().join(" ");
                println!("{}  {}  {}  {title}", row.id.0, state_label(row), row.cwd);
            }
        }
        match page.next_cursor {
            Some(cursor) => args.cursor = Some(cursor),
            None => break,
        }
    }
    if !any && !json {
        println!("no sessions");
    }
    Ok(0)
}

fn state_label(row: &SessionRow) -> &'static str {
    let Observation::Current { row } = &row.observation else { return "unavailable" };
    match row {
        RowState::NeedsYou { .. } => "needs you",
        RowState::Idle { .. } => "idle",
        RowState::Working { pending: Some((_, PendingFinish::UserArchive)), .. } => "working (archive when finished)",
        RowState::Working { .. } => "working",
        RowState::Archived { .. } => "archived",
    }
}

/// What to do about one row: a request to send, or nothing because it is already so.
fn request_for(change: Change, row: &RowState) -> Result<Result<Request, &'static str>, String> {
    Ok(match (change, row) {
        (Change::Archive | Change::WhenFinished, RowState::Archived { .. }) => Err("is already archived"),
        (Change::Archive, RowState::Idle { revision, .. }) => Ok(Request::ArchiveNow { revision: *revision }),
        (Change::WhenFinished, RowState::Idle { .. }) => {
            return Err("the session is not busy: archive it without --when-finished".into());
        }
        (Change::Archive | Change::WhenFinished, RowState::NeedsYou { .. }) => {
            return Err(Refusal::NeedsInput.to_string());
        }
        (Change::Archive, RowState::Working { .. }) => return Err(Refusal::Busy.to_string()),
        (Change::WhenFinished, RowState::Working { work, .. }) => Ok(Request::ArchiveAfter { work: work.clone() }),
        (Change::Cancel, RowState::Working { pending: Some((token, PendingFinish::UserArchive)), .. }) => {
            Ok(Request::CancelArchive { pending: token.clone() })
        }
        (Change::Cancel, _) => return Err("no archive is pending".into()),
        (Change::Unarchive, RowState::Archived { archive, .. }) => Ok(Request::Unarchive { archive: *archive }),
        (Change::Unarchive, _) => Err("is not archived"),
    })
}

pub fn change(id: &str, change: Change) -> Result<i32> {
    let verb = match change {
        Change::Unarchive => "unarchive",
        _ => "archive",
    };
    let applied = if tool_invoked() { Err(TOOL_REFUSAL.to_string()) } else { apply(id, change) };
    match applied {
        Ok(done) => {
            println!("{done}");
            Ok(0)
        }
        Err(e) => {
            eprintln!("mu session {verb}: {e}");
            Ok(1)
        }
    }
}

fn apply(id: &str, change: Change) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let path = list::find_id(&cwd, id).map_err(|e| e.to_string())?;
    let store = store();
    // Before reading: without the upgrade boundary, old history would read as Active.
    store.initialize().map_err(|e| format!("cannot set up session state: {e}"))?;
    let row = store.current_row(&path).ok_or_else(|| {
        format!("{id} is not a listed session (a subagent's or print run's, or one with nothing sent)")
    })?;
    let full = row.id.0.clone();
    let state = match &row.observation {
        Observation::Current { row } => row,
        Observation::Unavailable { reason } => return Err(reason.to_string()),
    };
    let busy_hint = |refusal: String| match change {
        Change::Archive if refusal == Refusal::Busy.to_string() => {
            format!("{refusal}; `mu session archive {full} --when-finished` archives it when its work is done")
        }
        _ => refusal,
    };
    let request = match request_for(change, state).map_err(busy_hint)? {
        Ok(request) => request,
        Err(already) => return Ok(format!("{full} {already}")),
    };
    let done = match &request {
        Request::ArchiveAfter { .. } => "will be archived when its work finishes",
        Request::CancelArchive { .. } => "stays active: the pending archive is cancelled",
        Request::Unarchive { .. } => "unarchived",
        _ => "archived",
    };
    let args =
        ActionArgs { session: row.id.clone(), operation: OperationId(uuid::Uuid::new_v4().to_string()), request };
    match store.act(&args, jiff::Timestamp::now().as_second()) {
        ActionReply::Done { .. } => Ok(format!("{full} {done}")),
        ActionReply::Refused { refusal, .. } => Err(busy_hint(refusal.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::lifecycle::{ArchiveToken, Quiet, Revision, WorkToken};

    #[test]
    fn a_busy_session_is_archived_only_when_finished() {
        let work = WorkToken { revision: Revision(1), runtime: "r".into(), work: "w".into() };
        let row = RowState::Working { work: work.clone(), pending: None };
        assert_eq!(request_for(Change::Archive, &row), Err(Refusal::Busy.to_string()));
        assert_eq!(request_for(Change::WhenFinished, &row), Ok(Ok(Request::ArchiveAfter { work })));
        assert!(request_for(Change::Cancel, &row).is_err(), "nothing is pending");
    }

    #[test]
    fn when_finished_is_refused_for_an_idle_session() {
        let idle = RowState::Idle { revision: Revision(3), holder: Quiet::Dormant, offer: None };
        assert!(request_for(Change::WhenFinished, &idle).is_err());
    }

    #[test]
    fn a_session_already_in_the_wanted_state_sends_nothing() {
        let archived = RowState::Archived { holder: Quiet::Dormant, archive: ArchiveToken(Revision(2)) };
        assert!(matches!(request_for(Change::Archive, &archived), Ok(Err(_))));
        let idle = RowState::Idle { revision: Revision(3), holder: Quiet::Dormant, offer: None };
        assert!(matches!(request_for(Change::Unarchive, &idle), Ok(Err(_))));
    }
}
