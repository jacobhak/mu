//! The pull request the panel's tests and scenes show: a PR of a three-PR stack with a failing check and changes
//! requested, the same as a draft and as merged, and the stack's rows.
use crate::views::pr_panel::StackRow;
use mu_front::github::{ChecksRollup, Mergeable, PrState, PrSummary, Repo, ReviewDecision};
use mu_github::{
    CheckConclusion, CheckItem, ClosingIssue, Comment, Commit, DiffSide, IssueState, Label, MergeMethod, Omitted,
    PrDetail, Review, ReviewVerdict, Thread,
};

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
        required: matches!(name, "ci-checks" | "gui-checks"),
        annotations: Vec::new(),
        completed_at: if conclusion == CheckConclusion::Pending {
            String::new()
        } else {
            "2026-12-09T09:02:24Z".into()
        },
    }
}

pub fn commit(sha: impl Into<String>, headline: &str, checks: ChecksRollup) -> Commit {
    Commit {
        sha: sha.into(),
        headline: headline.into(),
        author: "jacob".into(),
        committed_at: "2026-12-09T08:30:00Z".into(),
        checks,
    }
}

fn details(summary: PrSummary) -> PrDetail {
    PrDetail {
        id: format!("PR_{}", summary.number),
        last_review_commit: None,
        viewer_is_author: true,
        pending_review: None,
        summary,
        body: String::new(),
        author: "jacob".into(),
        created_at: "2026-12-07T10:00:00Z".into(),
        labels: vec![],
        assignees: vec![],
        milestone: None,
        closing_issues: vec![],
        additions: 42,
        deletions: 7,
        changed_files: 3,
        auto_merge: None,
        merge_options: mu_github::MergeOptions {
            allow_auto_merge: true,
            head_exists: true,
            head_in_same_repo: true,
            node_id: "PR_214".into(),
            ..Default::default()
        },
        is_in_merge_queue: false,
        checks: vec![],
        reviews: vec![],
        requested_reviewers: vec![],
        comments: vec![],
        threads: vec![],
        commits: vec![],
        allowed_merge_methods: vec![MergeMethod::Squash],
        omitted: Omitted::default(),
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
        body: "Chips for `#n` and `owner/repo#n`.\n\nResolve them lazily while the transcript scrolls.\n\nUnknown references keep their original text.".into(),
        labels: vec![Label { name: "desktop".into(), color: "daeafb".into() }],
        assignees: vec!["jacob".into()],
        milestone: Some("Desktop preview".into()),
        closing_issues: vec![ClosingIssue { number: 198, title: "Link references in prose".into(), state: IssueState::Open, url: "https://github.com/acme/mu/issues/198".into() }],
        auto_merge: Some(MergeMethod::Squash),
        omitted: Omitted { threads: 2, ..Omitted::default() },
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
            Review { database_id: Some(31), viewer_can_dismiss: false, author: "mara-k".into(), verdict: ReviewVerdict::ChangesRequested, submitted_at: "2026-12-09T08:00:00Z".into(), body: "Please handle **cross-repo** references too.".into() },
            Review { database_id: Some(32), viewer_can_dismiss: false, author: "tomas-l".into(), verdict: ReviewVerdict::Approved, submitted_at: "2026-12-08T16:00:00Z".into(), body: String::new() },
        ],
        requested_reviewers: vec!["sven-r".into()],
        comments: vec![Comment {
            id: "comment-1".into(), database_id: Some(1), author: "tomas-l".into(), created_at: at.into(),
            body: "Glyphs look right. **Commit** chips should use the mono font.".into(),
            path: None, line: None, is_outdated: false,
            viewer_can_update: false, viewer_can_delete: false,
        }],
        threads: vec![fixture_thread("current", false, false, 48, at), fixture_thread("old", true, true, 12, at)],
        commits: vec![
            commit("a1b2c3d4e5f6", "Parse #n and owner/repo#n in prose", ChecksRollup::Passing),
            commit("4e5f6a7b8c9d", "Draw references as chips", ChecksRollup::Pending),
            commit("9f3e2d1c0b0a", "Keep chips in the line height of wrapped prose", ChecksRollup::Failing),
        ],
        allowed_merge_methods: vec![MergeMethod::Squash, MergeMethod::Rebase],
        ..details(s)
    }
}

fn fixture_thread(id: &str, is_resolved: bool, is_outdated: bool, line: u32, at: &str) -> Thread {
    let path = "src/chips.rs";
    Thread {
        id: id.into(),
        path: path.into(),
        side: DiffSide::Right,
        line: (!is_outdated).then_some(line),
        original_line: Some(line),
        is_resolved,
        is_outdated,
        omitted_comments: 0,
        diff_hunk: "@@ -48,2 +48,2 @@\n- parse_issue(text)\n+ parse_reference(text)".into(),
        comments: [("mara-k", "Compare the repository name without case."), ("jacob", "I'll add a test for that.")]
            .into_iter()
            .enumerate()
            .map(|(i, (author, body))| Comment {
                id: format!("{id}-{i}"),
                database_id: None,
                author: author.into(),
                body: body.into(),
                created_at: at.into(),
                path: Some(path.into()),
                line: Some(line),
                is_outdated,
                viewer_can_update: false,
                viewer_can_delete: false,
            })
            .collect(),
    }
}

/// #215: a draft with nothing run yet.
pub fn draft() -> PrDetail {
    let mut s =
        summary(215, "Show a session's PRs on its sidebar card", "jh/pr-sidebar", "jh/pr-chips", PrState::Draft);
    s.checks = ChecksRollup::None;
    PrDetail { commits: vec![commit("1234567890ab", "Draw the card's PR glyph", ChecksRollup::None)], ..details(s) }
}

/// #212: merged.
pub fn merged() -> PrDetail {
    let mut s = summary(212, "Poll GitHub for the PRs of a session's branch", "jh/gh-poll", "main", PrState::Merged);
    s.review = ReviewDecision::Approved;
    PrDetail {
        checks: vec![check("ci-checks", "macos", CheckConclusion::Success, "", "2026-12-09T09:00:00Z")],
        reviews: vec![Review {
            database_id: Some(32),
            viewer_can_dismiss: false,
            author: "tomas-l".into(),
            verdict: ReviewVerdict::Approved,
            submitted_at: "2026-12-08T16:00:00Z".into(),
            body: String::new(),
        }],
        commits: vec![commit("abcdef012345", "Poll for the PRs of a branch", ChecksRollup::Passing)],
        ..details(s)
    }
}

/// The stack #212 › #214 › #215, with #214 the PR the panel shows.
pub fn stack() -> Vec<StackRow> {
    let row =
        |n: u64, title: &str, head: &str, base: &str, state, mergeable, checks, review, depth, current| StackRow {
            repo: Repo::github("acme", "mu"),
            number: n,
            show_repo: false,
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
