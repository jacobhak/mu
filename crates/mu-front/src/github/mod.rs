//! GitHub for the front ends: session pull requests, on-demand PR actions, and links for references in text.
pub mod actions;
pub mod linker;
mod service;
mod state;
#[cfg(test)]
mod tests;

pub use linker::{RefInfo, RefKey, RefKind, RefLink, RefSource, RefState, link_references};
pub use mu_github::{ChecksRollup, IssueState, Mergeable, PrState, PrSummary, Repo, ReviewDecision, StackEntry};
pub use service::{PrService, RefScope};
pub use state::{Availability, Core, PrNotice, SessionPrInput, SessionPrs, StackRow};
