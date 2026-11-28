//! Session lists and the jobs panel's sources (table rows "/resume, session picker" and "Jobs panel
//! and Sessions tab"): recent sessions, who owns one, the live sessions, a session file followed from
//! an offset, what sessions cost, and messages to or signals for another session.

use mu_base::live::{LiveSession, id_of};
use mu_base::message::Message;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::SystemTime;

pub const RECENT_SESSIONS: &str = "recent_sessions";
pub const SESSION_OWNER: &str = "session_owner";
pub const SESSION_EXISTS: &str = "session_exists";
pub const LIVE_SESSIONS: &str = "live_sessions";
pub const TAIL_READ: &str = "tail_read";
pub const SESSION_COST: &str = "session_cost";
pub const TREE_COST: &str = "tree_cost";
pub const SEND_MESSAGE: &str = "send_message";
pub const STOP_SESSION: &str = "stop_session";
pub const TERMINATE_SESSION: &str = "terminate_session";
pub const REMOTE_ACTION: &str = "remote_action";
pub const NEW_AGENT: &str = "new_agent";

/// The reply of `session_exists`: whether the file is there, and the `--profile` flag a resume hint needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Exists {
    pub exists: bool,
    pub profile_flag: String,
}

/// `live_sessions` arguments: sessions whose title the caller has (not read again), and paths to
/// canonicalise on the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveArgs {
    pub titled: Vec<PathBuf>,
    pub canon: Vec<PathBuf>,
}

/// One live session with what the Sessions tab shows of it, read on the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveRow {
    pub live: LiveSession,
    /// The spawning session's path, canonicalised.
    pub parent: Option<PathBuf>,
    /// When the session file was last written.
    pub modified: Option<SystemTime>,
    /// Its title, else its first prompt; `None` when the caller has it already or there is none.
    pub title: Option<String>,
    /// The machine it runs on, for a row that is not on this host.
    #[serde(default)]
    pub host: Option<String>,
    /// How to open a row that is not on this host, shown in the Sessions tab's status line.
    #[serde(default)]
    pub hint: Option<String>,
    /// A shell command that opens it: `mu --attach` runs it, as a take-over's nested client does.
    #[serde(default)]
    pub attach: Option<String>,
    /// A shell command line that becomes `MU_ATTACH_HELPER` for that attach.
    #[serde(default)]
    pub helper: Option<String>,
    /// The private key file passed as `--state-key` for that attach.
    #[serde(default)]
    pub state_key: Option<String>,
    /// The actions the row offers (`stop`, `cancel`, `notify`, in that order); their commands stay on the host.
    #[serde(default)]
    pub actions: Vec<String>,
}

impl LiveRow {
    /// `here` for a row of this host, else the machine's name.
    pub fn host_label(&self) -> &str {
        self.host.as_deref().unwrap_or("here")
    }

    /// The id commands take: what the source gave for a row of another machine (its file stem, whole),
    /// else the session id.
    pub fn agent_id(&self) -> String {
        match self.host {
            Some(_) => self.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => id_of(&self.live.path),
        }
    }
}

/// What `mu --attach` is started with for a row of another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachTarget {
    pub command: String,
    pub helper: Option<String>,
    pub state_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub rows: Vec<LiveRow>,
    /// Each of `LiveArgs::canon` with its canonical form.
    pub canon: Vec<(PathBuf, PathBuf)>,
    /// A line the tab shows under the list: worker results kept because nobody applied them.
    #[serde(default)]
    pub notice: Option<String>,
    /// The remotes the sources say can start an agent, sorted.
    #[serde(default)]
    pub targets: Vec<String>,
}

/// `tail_read` arguments: the session file, how far the caller has read it, and whether it was caught up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TailArgs {
    pub path: PathBuf,
    pub offset: u64,
    pub caught_up: bool,
    /// False when only the totals are wanted.
    pub messages: bool,
}

/// What was appended to a session file since `from`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TailDelta {
    /// The offset the read started from, as the caller sent it.
    pub from: u64,
    /// The file shrank: everything before is void and `messages` and the totals start from the top.
    pub reset: bool,
    pub messages: Vec<Message>,
    /// Where the next read starts.
    pub offset: u64,
    pub cost: f64,
    pub tokens: u64,
    pub caught_up: bool,
}

/// What the subagents of the root session have spent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    pub total: f64,
    pub costs: Vec<(PathBuf, f64)>,
}

/// A subagent this session started, as its jobs list knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentRef {
    pub path: PathBuf,
    pub running: bool,
}

/// `tree_cost` arguments: the root session and the subagents it started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeArgs {
    pub root: Option<PathBuf>,
    pub children: Vec<SubagentRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageArgs {
    pub session: PathBuf,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StopArgs {
    pub session: PathBuf,
    pub pid: u32,
    pub started: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerminateArgs {
    pub session: PathBuf,
    pub pid: u32,
    pub started: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteActionArgs {
    pub host: String,
    pub id: String,
    pub action: String,
    pub text: Option<String>,
}

/// `new_agent` arguments: the remote, and the words typed after its name, which go to the source's command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewAgentArgs {
    pub remote: String,
    pub args: Vec<String>,
}
