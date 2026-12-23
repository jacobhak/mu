//! GitHub for mu: credentials, a batched GraphQL/REST client, and the pure logic over PRs and
//! references (stacks, badges, reference parsing). No UI and no polling: the front-end drives it.
mod client;
/// A local server answering from a handler: the tests of this crate and of the front ends that talk to GitHub.
#[cfg(any(test, feature = "fake"))]
pub mod fake;
mod refs;
mod repo;
mod stack;
mod token;
mod types;

pub use client::{Client, Error, Result};
pub use refs::{RefKind, RefRepo, RefSpan, UrlTarget, parse_references};
pub use repo::{Repo, origin_repo, parse_remote_url};
pub use stack::{StackEntry, badge_state, current_pr, derive_stacks, merge_title, rebase_prompt};
pub use token::Token;
pub use types::*;
