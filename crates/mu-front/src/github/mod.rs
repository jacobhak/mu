//! GitHub for the front ends: the PR service (what the sessions' pull requests are, polled off the UI thread) and the
//! linker that turns references in text into links. Both are shared by the terminal and the desktop app.
pub mod linker;
mod service;
mod state;
#[cfg(test)]
mod tests;

pub use linker::{RefInfo, RefKey, RefKind, RefLink, RefSource, RefState, link_references};
pub use mu_github::{ChecksRollup, IssueState, Mergeable, PrState, PrSummary, Repo, ReviewDecision, StackEntry};
pub use service::{PrService, RefScope};
pub use state::{Availability, Core, PrNotice, SessionPrInput, SessionPrs};
