//! Session membership (Active or Archived), as hosts store it and clients see it.
//! Membership says nothing about whether a process is alive.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Host calls.
pub const SESSION_LIST: &str = "session_list";
pub const SESSION_ACTION: &str = "session_action";
/// The name of the pushed value that carries a `SessionRow` whose state changed.
pub const SESSION_CHANGED: &str = "session_lifecycle";
/// The first wire with the calls above.
pub const LIFECYCLE_WIRE: u32 = 53;
/// Set in the commands an agent's tools run, and inherited by what those start. A lifecycle change asked
/// from there is the agent's, which only its `archive` tool and that tool's grant allow. It guards
/// against ordinary use; it is no sandbox against a process of the same OS user.
pub const TOOL_ENV: &str = "MU_TOOL_CALL";
pub const TOOL_REFUSAL: &str = "not allowed from an agent's tool call: only the user changes which sessions are \
     archived (an agent uses its `archive` tool on its own session)";

/// Whether this process was started by an agent's tool, as `TOOL_ENV` says.
pub fn tool_invoked() -> bool {
    std::env::var_os(TOOL_ENV).is_some_and(|v| !v.is_empty())
}

macro_rules! ids {
    ($($name:ident),*) => {$(
        #[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self(s.to_string())
            }
        }
    )*};
}
ids!(SessionId, ReplyId, RuntimeId, WorkId, RequestId, OperationId);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(pub u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Sequence(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Actor {
    User,
    Agent,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ArchiveOrigin {
    /// History that existed before this profile first used lifecycle state.
    Imported,
    /// `at` is Unix time in seconds.
    Filed { at: i64, by: Actor },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Membership {
    /// `offer` is the final reply an agent offered to archive under.
    Active {
        offer: Option<ReplyId>,
    },
    Archived {
        origin: ArchiveOrigin,
        reply: Option<ReplyId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub revision: Revision,
    pub membership: Membership,
}

impl Record {
    pub fn active() -> Self {
        Self { revision: Revision::default(), membership: Membership::Active { offer: None } }
    }

    pub fn imported() -> Self {
        Self {
            revision: Revision::default(),
            membership: Membership::Archived { origin: ArchiveOrigin::Imported, reply: None },
        }
    }

    pub fn is_archived(&self) -> bool {
        matches!(self.membership, Membership::Archived { .. })
    }
}

/// The argument of the agent's `archive` tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentAction {
    Offer,
    Archive,
}

/// What happens when the current work settles successfully.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingFinish {
    UserArchive,
    AgentArchive,
    AgentOffer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkToken {
    pub revision: Revision,
    pub runtime: RuntimeId,
    pub work: WorkId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingToken {
    pub work: WorkToken,
    pub sequence: Sequence,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferToken {
    pub revision: Revision,
    pub reply: ReplyId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveToken(pub Revision);

/// What a client asks. Every variant names the state it was made against, so a stale button is refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    ArchiveNow {
        revision: Revision,
    },
    /// Archive when finished.
    ArchiveAfter {
        work: WorkToken,
    },
    CancelArchive {
        pending: PendingToken,
    },
    /// Accept an agent's offer.
    Accept {
        offer: OfferToken,
    },
    /// Keep active.
    Dismiss {
        offer: OfferToken,
    },
    /// Also Undo.
    Unarchive {
        archive: ArchiveToken,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// The session is no longer in the state the request was made against.
    Changed,
    Busy,
    NeedsInput,
    /// The session's state cannot be read or reached.
    Unavailable,
    /// The process holding the session predates lifecycle state.
    Unsupported,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Changed => "the session has changed",
            Self::Busy => "the session is busy",
            Self::NeedsInput => "the session needs your answer first",
            Self::Unavailable => "the session state is unavailable",
            Self::Unsupported => "the running agent is too old: restart it",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "runtime", content = "id", rename_all = "snake_case")]
pub enum Quiet {
    Dormant,
    Warm(RuntimeId),
}

/// The one four-way state all clients show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RowState {
    NeedsYou { runtime: RuntimeId, request: RequestId },
    Idle { revision: Revision, holder: Quiet, offer: Option<OfferToken> },
    Working { work: WorkToken, pending: Option<(PendingToken, PendingFinish)> },
    Archived { holder: Quiet, archive: ArchiveToken },
}

/// Display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    NeedsYou,
    Idle,
    Working,
    Archived,
}

impl RowState {
    pub fn group(&self) -> Group {
        match self {
            Self::NeedsYou { .. } => Group::NeedsYou,
            Self::Idle { .. } => Group::Idle,
            Self::Working { .. } => Group::Working,
            Self::Archived { .. } => Group::Archived,
        }
    }
}

/// The one action a row or conversation menu offers. Offers additionally show `Request::Accept` and
/// `Request::Dismiss` under their reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowAction {
    Archive(Request),
    ArchiveWhenFinished(Request),
    CancelArchive(Request),
    Unarchive(Request),
}

impl RowState {
    /// `None` while a request waits for an answer.
    pub fn action(&self) -> Option<RowAction> {
        Some(match self {
            Self::NeedsYou { .. } => return None,
            Self::Idle { revision, .. } => RowAction::Archive(Request::ArchiveNow { revision: *revision }),
            Self::Working { pending: Some((token, PendingFinish::UserArchive)), .. } => {
                RowAction::CancelArchive(Request::CancelArchive { pending: token.clone() })
            }
            Self::Working { work, .. } => RowAction::ArchiveWhenFinished(Request::ArchiveAfter { work: work.clone() }),
            Self::Archived { archive, .. } => RowAction::Unarchive(Request::Unarchive { archive: *archive }),
        })
    }
}

/// Why a host or holder refuses a lifecycle call outright; `None` to serve it.
pub fn call_error(call: &str, wire: u32, controlling: bool) -> Option<String> {
    if call != SESSION_LIST && call != SESSION_ACTION {
        None
    } else if wire < LIFECYCLE_WIRE {
        Some(format!("session lifecycle requires wire {LIFECYCLE_WIRE}"))
    } else if call == SESSION_ACTION && !controlling {
        Some("only a controlling attachment can archive or unarchive".into())
    } else {
        None
    }
}

/// Only `Current` enables mutations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "observation", rename_all = "snake_case")]
pub enum Observation {
    Current { row: RowState },
    Unavailable { reason: Refusal },
}

/// What the process holding a session publishes about it in its owner record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Published {
    pub session: SessionId,
    pub runtime: RuntimeId,
    /// The record revision the holder last wrote, so a change of membership alone is visible.
    pub revision: Revision,
    pub work: Option<WorkId>,
    pub pending: Option<(Sequence, PendingFinish)>,
    pub waiting: Option<RequestId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Active,
    Archived,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListArgs {
    pub scope: Scope,
    #[serde(default)]
    pub query: String,
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: SessionId,
    /// On the host; `history_page` reads it without starting an agent.
    pub path: PathBuf,
    pub title: String,
    pub cwd: String,
    /// Unix time in seconds of the last write to the conversation.
    pub modified: i64,
    pub group: Group,
    pub observation: Observation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListPage {
    pub rows: Vec<SessionRow>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionArgs {
    pub session: SessionId,
    /// Unique per user action; a retry reuses it.
    pub operation: OperationId,
    pub request: Request,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ActionReply {
    Done { row: SessionRow },
    Refused { refusal: Refusal, row: Option<SessionRow> },
}
