//! Stored history by page (`history_page`): a client that holds only the tail of a conversation reads what came
//! before it from the host that stores it, so no front end has to keep a whole transcript.

use mu_base::events::AgentEvent;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Answers `Page`.
pub const HISTORY_PAGE: &str = "history_page";

/// The most a page may be asked to hold, in bytes of wire lines.
pub const PAGE_MAX: usize = 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PageArgs {
    /// The session file (a child's too).
    pub session: PathBuf,
    /// The page ends with the messages up to and including this session entry; `None` is the end of the file.
    pub upto: Option<String>,
    /// Roughly how much the page holds, in bytes of wire lines: it goes on to the start of the turn it stopped in.
    pub budget: usize,
    /// Include the usage lines; a client that cannot read them leaves this out.
    #[serde(default)]
    pub usage: bool,
    /// Ordinary tool results go as stubs, each naming the entry to ask for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
    /// A call id: answer with the result the entry `upto` stores for it, instead of a page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

/// The events that show the messages of the page, with a `TurnMark` before each turn, and where the history before
/// the page ends (`None` when the page starts the conversation): pass it as the next `upto`.
#[derive(Serialize, Deserialize)]
pub struct Page {
    pub events: Vec<AgentEvent>,
    pub earlier: Option<String>,
}
