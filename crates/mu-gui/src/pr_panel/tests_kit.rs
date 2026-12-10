//! The pull request the panel's tests and scenes show: a PR of a three-PR stack with a failing check and changes
//! requested, the same as a draft and as merged, and the stack's rows.
use crate::views::pr_panel::StackRow;
use mu_front::github::{ChecksRollup, Mergeable, PrState, PrSummary, Repo, ReviewDecision};
use mu_github::{CheckConclusion, CheckItem, Comment, Commit, MergeMethod, PrDetail, Review, ReviewVerdict};

pub fn repo() -> Repo {
    Repo::github("acme", "mu")
}

pub fn summary(n: u64, title: &str, head: &str, base: &str, state: PrState) -> PrSummary {
    PrSummary {
        repo: repo(),
        number: n,
        title: title.into(),
        url: format!("https://github.com/acme/mu/pull/{n}"),
        state,
        head_ref: head.into(),
        base_ref: base.into(),
        head_sha: format!("{n:040x}"),
        checks: ChecksRollup::Passing,
        review: ReviewDecision::None,
        mergeable: Mergeable::Clean,
        updated_at: "2026-12-09T10:00:00Z".into(),
    }
}

fn check(name: &str, workflow: &str, conclusion: CheckConclusion, summary: &str, started: &str) -> CheckItem {
    CheckItem {
        name: name.into(),
        workflow: Some(workflow.into()),
        conclusion,
        url: Some(format!("https://github.com/acme/mu/actions/runs/{}", name.len())),
        summary: summary.into(),
        started_at: started.into(),
    }
}

/// #214 of the stack: open, one check failing and one running, changes requested, behind its base.
pub fn open() -> PrDetail {
    let mut s = summary(
        214,
        "Draw PR and issue references as chips in the transcript",
        "jh/pr-chips",
        "jh/gh-poll",
        PrState::Open,
    );
    s.checks = ChecksRollup::Failing;
    s.review = ReviewDecision::ChangesRequested;
    s.mergeable = Mergeable::Behind;
    let at = "2026-12-09T09:00:00Z";
    PrDetail {
        summary: s,
        body: "Chips for `#n` and `owner/repo#n`.".into(),
        checks: vec![
            check(
                "ci-checks",
                "macos",
                CheckConclusion::Failure,
                "attach::reconnect_takes_over panicked at tests/agent.rs:212",
                at,
            ),
            check("gui-checks", "gui-linux", CheckConclusion::Pending, "", at),
            check("lint", "ci", CheckConclusion::Success, "", at),
            check("fmt", "ci", CheckConclusion::Success, "", at),
            check("build", "ci", CheckConclusion::Success, "", at),
            check("test", "ci", CheckConclusion::Success, "", at),
        ],
        reviews: vec![
            Review { author: "mara-k".into(), verdict: ReviewVerdict::ChangesRequested, submitted_at: "2026-12-09T08:00:00Z".into() },
            Review { author: "tomas-l".into(), verdict: ReviewVerdict::Approved, submitted_at: "2026-12-08T16:00:00Z".into() },
        ],
        requested_reviewers: vec!["sven-r".into()],
        comments: vec![
            Comment {
                author: "mara-k".into(),
                created_at: "2026-12-09T08:00:00Z".into(),
                body: "Also resolve `owner/repo#n`, not only `#n`:\n\n- compare the repo name without case\n- remember a miss for a minute".into(),
                path: Some("src/chips.rs".into()),
                line: Some(48),
            },
            Comment {
                author: "tomas-l".into(),
                created_at: "2026-12-08T16:00:00Z".into(),
                body: "Glyphs look right. Nit: **commit** chips should use the mono font.".into(),
                path: None,
                line: None,
            },
        ],
        commits: vec![
            Commit { sha: "a1b2c3d4e5f6".into(), headline: "Parse #n and owner/repo#n in prose".into() },
            Commit { sha: "4e5f6a7b8c9d".into(), headline: "Draw references as chips".into() },
            Commit { sha: "9f3e2d1c0b0a".into(), headline: "Keep chips in the line height of wrapped prose".into() },
        ],
        allowed_merge_methods: vec![MergeMethod::Squash, MergeMethod::Rebase],
    }
}

/// #215: a draft with nothing run yet.
pub fn draft() -> PrDetail {
    let mut s =
        summary(215, "Show a session's PRs on its sidebar card", "jh/pr-sidebar", "jh/pr-chips", PrState::Draft);
    s.checks = ChecksRollup::None;
    PrDetail {
        summary: s,
        body: String::new(),
        checks: Vec::new(),
        reviews: Vec::new(),
        requested_reviewers: Vec::new(),
        comments: Vec::new(),
        commits: vec![Commit { sha: "1234567890ab".into(), headline: "Draw the card's PR glyph".into() }],
        allowed_merge_methods: vec![MergeMethod::Squash],
    }
}

/// #212: merged.
pub fn merged() -> PrDetail {
    let mut s = summary(212, "Poll GitHub for the PRs of a session's branch", "jh/gh-poll", "main", PrState::Merged);
    s.review = ReviewDecision::Approved;
    PrDetail {
        summary: s,
        body: String::new(),
        checks: vec![check("ci-checks", "macos", CheckConclusion::Success, "", "2026-12-08T09:00:00Z")],
        reviews: vec![Review {
            author: "tomas-l".into(),
            verdict: ReviewVerdict::Approved,
            submitted_at: "2026-12-08T16:00:00Z".into(),
        }],
        requested_reviewers: Vec::new(),
        comments: Vec::new(),
        commits: vec![Commit { sha: "abcdef012345".into(), headline: "Poll for the PRs of a branch".into() }],
        allowed_merge_methods: vec![MergeMethod::Squash],
    }
}

/// The stack #212 › #214 › #215, with #214 the PR the panel shows.
pub fn stack() -> Vec<StackRow> {
    let row =
        |n: u64, title: &str, head: &str, base: &str, state, mergeable, checks, review, depth, current| StackRow {
            number: n,
            title: title.into(),
            state,
            mergeable,
            checks,
            review,
            head: head.into(),
            base: base.into(),
            depth,
            current,
        };
    vec![
        row(
            212,
            "Poll GitHub for the PRs of a session's branch",
            "jh/gh-poll",
            "main",
            PrState::Open,
            Mergeable::Clean,
            ChecksRollup::Passing,
            ReviewDecision::Approved,
            0,
            false,
        ),
        row(
            214,
            "Draw PR and issue references as chips in the transcript",
            "jh/pr-chips",
            "jh/gh-poll",
            PrState::Open,
            Mergeable::Behind,
            ChecksRollup::Failing,
            ReviewDecision::ChangesRequested,
            1,
            true,
        ),
        row(
            215,
            "Show a session's PRs on its sidebar card",
            "jh/pr-sidebar",
            "jh/pr-chips",
            PrState::Draft,
            Mergeable::Conflicts,
            ChecksRollup::Pending,
            ReviewDecision::ReviewRequired,
            2,
            false,
        ),
    ]
}
