//! What the pull-request scenes share (`mu-gui --shots`): a session's PR as the agent list's row and the session bar
//! carry it. The PR panel's own fixtures are `pr_panel::tests_kit`.
use crate::views::pr::PrMark;
use mu_front::github::{ChecksRollup, PrState, ReviewDecision};

/// A session's PR as the agent list's row and the session bar carry it: `n`'s place in `stack`.
pub fn mark(n: u64, state: PrState, checks: ChecksRollup, review: ReviewDecision, stack: &[u64]) -> PrMark {
    PrMark {
        number: n,
        state,
        badge: state,
        checks,
        review,
        title: String::new(),
        url: format!("https://github.com/acme/mu/pull/{n}"),
        stack: stack.to_vec(),
        at: stack.iter().position(|s| *s == n).unwrap_or(0),
        other: 0,
        other_prs: Vec::new(),
    }
}
