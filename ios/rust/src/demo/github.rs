//! In-memory GitHub fixtures for the sample workspace; writes never reach GitHub.

use std::collections::{BTreeMap, BTreeSet};

use mu_front::host::github::model::{
    CheckConclusion, ChecksRollup, MergeMethod, Mergeable, PrDetail, PrState, PrSummary, ReviewDecision, ReviewVerdict,
    ViewedState,
};
use mu_front::host::github::{
    CheckLogArgs, CheckLogReply, DiffArgs, DiffFile, DiffReply, DiffScope, Feed, GITHUB_CHECK_LOG, GITHUB_PR,
    GITHUB_PR_DIFF, GITHUB_PR_SUMMARIES, GITHUB_PRS, GITHUB_STACK, GITHUB_STATUS, GITHUB_VIEWED, GITHUB_WRITE,
    GithubStatus, PrArgs, PrSummariesArgs, PrsArgs, PrsReply, StatusArgs, Verdict, ViewedFile, ViewedReply,
    WriteAction, WriteArgs, WriteReply, stack_reply,
};
use serde_json::{Value, json};

use super::host_settings::Answered;

const REPO: &str = "acme/orders";
const VIEWER: &str = "demo";
/// Small enough that the repository feed has a second page.
const PAGE: usize = 3;
const FAILED_JOB: u64 = 9001;
const FAILED_LOG: &str = "Run cargo test --all\n   Compiling orders-api v0.3.0\nrunning 2 tests\ntest first_page ... ok\ntest page_after_insert ... FAILED\n\nfailures:\n\n---- page_after_insert stdout ----\nassertion failed: page.rows.is_empty()\n\ntest result: FAILED. 1 passed; 1 failed\nError: Process completed with exit code 101.";

pub(super) struct Sample {
    prs: BTreeMap<u64, PrDetail>,
    viewed: BTreeSet<(u64, String)>,
    next: u64,
}

fn summary(number: u64, title: &str, head_ref: &str, base_ref: &str, sha: &str, extra: Value) -> Value {
    let mut v = json!({
        "repo": {"host": "github.com", "owner": "acme", "name": "orders"},
        "number": number, "title": title, "url": format!("https://github.com/{REPO}/pull/{number}"),
        "state": "Open", "head_ref": head_ref, "base_ref": base_ref, "head_sha": sha,
        "checks": "Passing", "review": "Approved", "mergeable": "Clean", "updated_at": "2026-12-20T16:40:00Z"
    });
    if let Value::Object(extra) = extra {
        v.as_object_mut().expect("an object").extend(extra);
    }
    v
}

fn pull(summary: Value, author: &str, extra: Value) -> Value {
    let number = summary["number"].clone();
    let title = summary["title"].clone();
    let options = json!({
        "allow_auto_merge": true, "requires_queue": false, "delete_branch_on_merge": true,
        "head_in_same_repo": true, "head_exists": true, "node_id": format!("PR_{number}"), "head_owner": "acme",
        "merge_commit_title": "MERGE_MESSAGE", "merge_commit_message": "PR_TITLE",
        "squash_merge_commit_title": "PR_TITLE", "squash_merge_commit_message": "PR_BODY", "commit_messages": [],
        "viewer": {"merge": true, "update_branch": true, "edit": true, "close": true, "reopen": true}
    });
    let mut v = json!({
        "viewer_is_author": author == VIEWER, "pending_review": null, "id": format!("PR_{number}"),
        "last_review_commit": null, "summary": summary, "body": "", "author": author,
        "created_at": "2026-12-17T14:00:00Z", "labels": [], "assignees": [], "milestone": null, "closing_issues": [],
        "additions": 3, "deletions": 0, "changed_files": 1, "auto_merge": null, "is_in_merge_queue": false,
        "checks": [check("build", "Success", "Passed", None)], "reviews": [], "requested_reviewers": [],
        "comments": [], "threads": [],
        "commits": [{"sha": "0a1b2c3d4e5f", "headline": title, "author": author, "committed_at": "2026-12-17T13:50:00Z", "checks": "Passing"}],
        "allowed_merge_methods": ["Squash", "Merge", "Rebase"],
        "merge_options": options,
        "omitted": {"comments": 0, "threads": 0, "commits": 0, "checks": 0, "reviews": 0}
    });
    if let Value::Object(extra) = extra {
        v.as_object_mut().expect("an object").extend(extra);
    }
    v
}

fn check(name: &str, conclusion: &str, summary: &str, url: Option<String>) -> Value {
    json!({"name": name, "workflow": "CI", "conclusion": conclusion, "url": url, "summary": summary,
        "started_at": "2026-12-20T16:10:00Z", "required": true, "completed_at": "2026-12-20T16:14:00Z"})
}

fn pr_review_requested() -> Value {
    let url = format!("https://github.com/{REPO}/actions/runs/900/job/{FAILED_JOB}");
    let comment = |id: &str, database_id: u64, author: &str, at: &str, body: &str| {
        json!({"id": id, "database_id": database_id, "author": author, "created_at": at, "body": body,
            "path": "src/orders/list.rs", "line": 14, "is_outdated": false})
    };
    let thread = |id: &str, path: &str, line: u32, resolved: bool, comments: Value| {
        json!({"id": id, "path": path, "line": line, "original_line": line, "side": "Right",
            "is_resolved": resolved, "is_outdated": false, "diff_hunk": "", "comments": comments, "omitted_comments": 0})
    };
    pull(
        summary(
            318,
            "Cursor pagination for /orders",
            "mira/cursor-pagination",
            "main",
            "a1b2c3d4e5f6",
            json!({"checks": "Failing", "review": "ReviewRequired", "mergeable": "Blocked"}),
        ),
        "mira",
        json!({
            "last_review_commit": "9f8e7d6c5b4a",
            "body": "## Summary\n- **Cursor paging** on `/orders` (`src/orders/list.rs`): replaces offset paging with an opaque `(created_at, id)` cursor so pages never skip inserted rows.\n- **Backwards compatibility**: falls back to the first page when `cursor` is omitted.\n\n```rust\nlet page = orders.list(cursor, limit)?;\n```\n\nCloses #301.",
            "created_at": "2026-12-18T09:12:00Z", "labels": [{"name": "api", "color": "0e8a16"}],
            "additions": 25, "deletions": 7, "changed_files": 3,
            "checks": [
                check("test", "Failure", "1 test failed: page_after_insert", Some(url)),
                check("lint", "Pending", "Running", None),
                check("build", "Success", "Passed", None)
            ],
            "reviews": [{"database_id": 401, "viewer_can_dismiss": false, "author": "kenji", "verdict": "Commented", "submitted_at": "2026-12-19T11:00:00Z", "body": "A few questions on the cursor shape."}],
            "requested_reviewers": [VIEWER],
            "comments": [{"id": "IC_1", "database_id": 1, "author": "mira", "created_at": "2026-12-18T09:20:00Z", "body": "The cursor is the last `(created_at, id)` pair, base64 encoded.", "path": null, "line": null, "is_outdated": false}],
            "threads": [
                thread("PRRT_1", "src/orders/list.rs", 14, false, json!([
                    comment("PRRC_1", 11, "kenji", "2026-12-19T11:00:00Z", "What happens when the cursor is stale?"),
                    comment("PRRC_2", 12, "mira", "2026-12-19T12:30:00Z", "It returns an empty page and a fresh cursor.")
                ])),
                thread("PRRT_2", "tests/orders_page.rs", 4, true, json!([
                    comment("PRRC_3", 13, "kenji", "2026-12-19T11:05:00Z", "Name the stale case in the test.")
                ]))
            ],
            "commits": [
                {"sha": "9f8e7d6c5b4a", "headline": "Add Cursor type", "author": "mira", "committed_at": "2026-12-18T09:00:00Z", "checks": "Passing"},
                {"sha": "a1b2c3d4e5f6", "headline": "Page /orders by cursor", "author": "mira", "committed_at": "2026-12-20T16:05:00Z", "checks": "Failing"}
            ]
        }),
    )
}

/// Approved and green: the one that can be merged.
fn pr_authored() -> Value {
    pull(
        summary(305, "Retry flaky webhook delivery", "demo/webhook-retry", "main", "0a1b2c3d4e5f", Value::Null),
        VIEWER,
        json!({
            "body": "Retries a webhook delivery with backoff, three times, before it is marked failed.",
            "assignees": [VIEWER], "additions": 9, "deletions": 1,
            "reviews": [{"database_id": 501, "viewer_can_dismiss": true, "author": "mira", "verdict": "Approved", "submitted_at": "2026-12-19T15:00:00Z", "body": "Looks good."}],
            "comments": [{"id": "IC_2", "database_id": 2, "author": VIEWER, "created_at": "2026-12-19T16:00:00Z", "body": "Backoff is 1 s, 2 s, then 4 s.", "path": null, "line": null, "is_outdated": false, "viewer_can_update": true, "viewer_can_delete": true}],
        }),
    )
}

/// The bottom (#321) and top (#322) of a stack; the top is behind its base.
fn stacked() -> [Value; 2] {
    let older = |mergeable: &str| json!({"mergeable": mergeable, "updated_at": "2026-12-15T10:00:00Z"});
    [
        pull(
            summary(321, "Add an outbox table", "demo/outbox-table", "main", "b2c3d4e5f6a1", older("Clean")),
            VIEWER,
            json!({}),
        ),
        pull(
            summary(
                322,
                "Relay outbox events",
                "demo/outbox-relay",
                "demo/outbox-table",
                "c3d4e5f6a1b2",
                older("Behind"),
            ),
            VIEWER,
            json!({}),
        ),
    ]
}

const LIST_PATCH: &str = "@@ -10,7 +10,13 @@ pub fn list(db: &Db, after: Option<Cursor>) -> Page {\n     let mut query = db.orders();\n-    if let Some(offset) = offset {\n-        query = query.skip(offset);\n+    if let Some(cursor) = after {\n+        query = query.after(cursor.created_at, cursor.id);\n     }\n-    let rows = query.limit(PAGE).fetch();\n-    Page { rows, next: offset + PAGE }\n+    let rows = query.limit(PAGE + 1).fetch();\n+    let next = rows.get(PAGE).map(Cursor::of);\n+    Page { rows: rows.into_iter().take(PAGE).collect(), next }\n }";
const TEST_PATCH: &str = "@@ -1,4 +1,9 @@\n use orders::list;\n \n+#[test]\n+fn page_after_insert() {\n+    let page = list(&db(), Some(stale_cursor()));\n+    assert!(page.rows.is_empty());\n+}\n+\n #[test]\n fn first_page() {";
const SPACE_PATCH: &str = "@@ -1,3 +1,3 @@\n mod cursor;\n-mod  list;\n+mod list;\n pub use list::list;";
const RETRY_PATCH: &str = "@@ -20,5 +20,13 @@ fn deliver(hook: &Hook) -> Result<()> {\n-    send(hook)\n+    for attempt in 0..3 {\n+        if send(hook).is_ok() {\n+            return Ok(());\n+        }\n+        sleep(backoff(attempt));\n+    }\n+    Err(Failed)\n }";
const OUTBOX_PATCH: &str = "@@ -0,0 +1,3 @@\n+CREATE TABLE outbox (\n+    id bigserial PRIMARY KEY\n+);";

fn file(name: &str, add: u32, del: u32, patch: &str) -> DiffFile {
    DiffFile {
        filename: name.into(),
        previous_filename: None,
        additions: add,
        deletions: del,
        patch: Some(patch.into()),
        patch_truncated: false,
    }
}

fn files(number: u64) -> Vec<DiffFile> {
    match number {
        318 => vec![
            file("src/orders/list.rs", 8, 5, LIST_PATCH),
            file("tests/orders_page.rs", 5, 0, TEST_PATCH),
            file("src/orders/mod.rs", 1, 1, SPACE_PATCH),
        ],
        305 => vec![file("src/webhook.rs", 9, 1, RETRY_PATCH)],
        _ => vec![file("migrations/outbox.sql", 3, 0, OUTBOX_PATCH)],
    }
}

impl Default for Sample {
    fn default() -> Self {
        let [bottom, top] = stacked();
        let prs = [pr_review_requested(), pr_authored(), bottom, top]
            .into_iter()
            .map(|v| serde_json::from_value::<PrDetail>(v).expect("the sample pull request decodes"))
            .map(|d| (d.summary.number, d))
            .collect();
        Self { prs, viewed: BTreeSet::from([(318, "tests/orders_page.rs".to_owned())]), next: 1000 }
    }
}

fn decode<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| format!("bad arguments: {e}"))
}

impl Sample {
    fn pr(&mut self, repo: &str, number: u64) -> Result<&mut PrDetail, String> {
        if repo != REPO {
            return Err("not found on GitHub".into());
        }
        self.prs.get_mut(&number).ok_or_else(|| "not found on GitHub".to_owned())
    }

    fn id(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}_{}", self.next)
    }

    fn summaries(&self) -> Vec<PrSummary> {
        self.prs.values().map(|d| d.summary.clone()).collect()
    }

    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        let result = match name {
            GITHUB_STATUS => {
                decode::<StatusArgs>(args).map(|_| json!(GithubStatus { signed_in: true, repo: Some(REPO.into()) }))
            }
            GITHUB_PRS => decode::<PrsArgs>(args).and_then(PrsArgs::validated).map(|a| json!(self.list(a))),
            GITHUB_PR => decode::<PrArgs>(args)
                .and_then(PrArgs::validated)
                .and_then(|a| Ok(json!(self.pr(&a.repo, a.number)?.clone()))),
            GITHUB_PR_SUMMARIES => decode::<PrSummariesArgs>(args).and_then(PrSummariesArgs::validated).map(|a| {
                let rows: Vec<_> = a
                    .links
                    .into_iter()
                    .filter(|link| link.repo.eq_ignore_ascii_case(REPO))
                    .filter_map(|link| self.prs.get(&link.number).map(|d| &d.summary))
                    .collect();
                json!(rows)
            }),
            GITHUB_PR_DIFF => decode::<DiffArgs>(args).and_then(DiffArgs::validated).and_then(|a| self.diff(a)),
            GITHUB_CHECK_LOG => decode::<CheckLogArgs>(args).and_then(CheckLogArgs::validated).and_then(|a| {
                if a.repo != REPO || a.job_id != FAILED_JOB {
                    return Err("not found on GitHub".into());
                }
                Ok(json!(CheckLogReply { log: FAILED_LOG.into(), truncated: true }))
            }),
            GITHUB_VIEWED => decode::<PrArgs>(args).and_then(PrArgs::validated).and_then(|a| {
                self.pr(&a.repo, a.number)?;
                let files = files(a.number)
                    .into_iter()
                    .map(|f| {
                        let seen = self.viewed.contains(&(a.number, f.filename.clone()));
                        let state = if seen { ViewedState::Viewed } else { ViewedState::Unviewed };
                        ViewedFile { path: f.filename, state }
                    })
                    .collect();
                Ok(json!(ViewedReply { files }))
            }),
            GITHUB_STACK => decode::<PrArgs>(args).and_then(PrArgs::validated).and_then(|a| {
                let summaries = self.summaries();
                Ok(json!(stack_reply(&summaries, a.number, self.pr(&a.repo, a.number)?)))
            }),
            GITHUB_WRITE => decode::<WriteArgs>(args).and_then(WriteArgs::validated).and_then(|a| self.write(a)),
            _ => return None,
        };
        Some(match result {
            Ok(v) => Answered::ok(v),
            Err(e) => Answered::err(e),
        })
    }

    fn diff(&mut self, a: DiffArgs) -> Result<Value, String> {
        let pr = self.pr(&a.repo, a.number)?;
        let head = pr.summary.head_sha.clone();
        let mut files = files(a.number);
        // The first commit of #318 wrote the code, the later one its test.
        let test_only = |f: &DiffFile| f.filename.starts_with("tests/");
        match a.scope {
            None | Some(DiffScope::Whole) => {}
            Some(DiffScope::Commit { sha }) => {
                let at = pr.commits.iter().position(|c| c.sha == sha).ok_or("not found on GitHub")?;
                if pr.commits.len() > 1 {
                    files.retain(|f| test_only(f) == (at > 0));
                }
            }
            Some(DiffScope::Compare { .. }) => files.retain(test_only),
        }
        Ok(json!(DiffReply { head_sha: head, files, truncated: false }))
    }

    fn list(&self, a: PrsArgs) -> PrsReply {
        let all = || self.summaries().into_iter();
        let mine = |s: &PrSummary| self.prs[&s.number].viewer_is_author;
        let open = |s: &PrSummary| s.state.is_live();
        let (repo, mut prs): (Option<String>, Vec<PrSummary>) = match a.feed {
            Feed::Authored => (None, all().filter(open).filter(mine).collect()),
            Feed::ReviewRequested => (None, all().filter(open).filter(|s| !mine(s)).collect()),
            Feed::Repo { .. } => (Some(REPO.into()), all().filter(open).collect()),
            Feed::Search { query } => {
                let q = query.to_lowercase();
                (None, all().filter(|s| s.title.to_lowercase().contains(&q) || s.number.to_string() == q).collect())
            }
        };
        prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.number.cmp(&b.number)));
        let from = a.cursor.and_then(|c| c.parse().ok()).unwrap_or(0).min(prs.len());
        let to = (from + PAGE.min(a.limit.map_or(PAGE, |l| l as usize))).min(prs.len());
        let next_cursor = (to < prs.len()).then(|| to.to_string());
        PrsReply { repo, prs: prs[from..to].to_vec(), next_cursor }
    }

    fn merged(pr: &mut PrDetail, delete_branch: bool) {
        pr.summary.state = PrState::Merged;
        pr.summary.mergeable = Mergeable::Unknown;
        pr.auto_merge = None;
        if delete_branch {
            pr.merge_options.head_exists = false;
        }
    }

    fn merge_stack(&mut self, a: &WriteArgs) -> Result<(), String> {
        let summaries = self.summaries();
        let stack = stack_reply(&summaries, a.number, self.pr(&a.repo, a.number)?);
        let base = stack.base.clone();
        for p in a.check_stack(&stack)? {
            let pr = self.pr(&a.repo, p.number)?;
            pr.summary.base_ref.clone_from(&base);
            Self::merged(pr, false);
        }
        Ok(())
    }

    fn write(&mut self, a: WriteArgs) -> Result<Value, String> {
        let summary = a.summary();
        if !a.confirm {
            return Ok(json!(WriteReply { done: false, summary, partial: false }));
        }
        let (comment_id, pending_id) = (self.id("IC"), self.id("PRRC"));
        a.check(self.pr(&a.repo, a.number)?)?;
        if matches!(a.action, WriteAction::MergeStack { .. }) {
            self.merge_stack(&a)?;
        }
        if let WriteAction::SetViewed { path, viewed } = &a.action {
            let key = (a.number, path.clone());
            if *viewed {
                self.viewed.insert(key);
            } else {
                self.viewed.remove(&key);
            }
        }
        let database_id = self.next;
        let pr = self.pr(&a.repo, a.number)?;
        match a.action {
            WriteAction::Comment { body } => pr.comments.push(comment(&comment_id, database_id, &body, None)),
            WriteAction::LineComment { path, line, side, start_line, body } => {
                let side = match side {
                    mu_front::host::github::Side::Left => "Left",
                    mu_front::host::github::Side::Right => "Right",
                };
                let anchor =
                    json!({"path": path, "line": line, "side": side, "start": start_line.map(|l| json!([l, side]))});
                let pending = json!({"id": pending_id, "anchor": anchor, "body": body});
                let review = pr.pending_review.get_or_insert_with(|| {
                    serde_json::from_value(json!({"id": "PRR_draft", "comments": []})).expect("a pending review")
                });
                review.comments.push(serde_json::from_value(pending).map_err(|e| e.to_string())?);
            }
            WriteAction::ReplyThread { thread, body } => {
                if let Some(t) = pr.threads.iter_mut().find(|t| t.id == thread) {
                    t.comments.push(comment(&comment_id, database_id, &body, Some(&t.path)));
                }
            }
            WriteAction::ResolveThread { thread, resolved } => {
                if let Some(t) = pr.threads.iter_mut().find(|t| t.id == thread) {
                    t.is_resolved = resolved;
                }
            }
            WriteAction::SubmitReview { verdict, body } => {
                if verdict != Verdict::Comment && pr.viewer_is_author {
                    return Err("You cannot approve or request changes on your own pull request.".into());
                }
                let pending = pr.pending_review.take().map(|p| p.comments).unwrap_or_default();
                for c in pending {
                    let thread = json!({
                        "id": format!("PRRT_{}", c.id), "path": c.anchor.path, "line": c.anchor.line, "original_line": c.anchor.line,
                        "side": c.anchor.side, "is_resolved": false, "is_outdated": false, "diff_hunk": "",
                        "comments": [{"id": c.id, "database_id": null, "author": "you", "created_at": "2026-12-21T12:00:00Z", "body": c.body, "path": c.anchor.path, "line": c.anchor.line, "is_outdated": false}],
                        "omitted_comments": 0
                    });
                    pr.threads.push(serde_json::from_value(thread).map_err(|e| e.to_string())?);
                }
                let verdict = match verdict {
                    Verdict::Approve => "Approved",
                    Verdict::RequestChanges => "ChangesRequested",
                    Verdict::Comment => "Commented",
                };
                pr.reviews.retain(|r| r.author != "you");
                pr.reviews.push(
                    serde_json::from_value(json!({"author": "you", "verdict": verdict, "submitted_at": "2026-12-21T12:00:00Z", "body": body}))
                        .map_err(|e| e.to_string())?,
                );
            }
            WriteAction::DiscardPending => pr.pending_review = None,
            WriteAction::Merge { delete_branch, .. } => {
                if let Some(why) = pr.merge_blocker() {
                    return Err(why);
                }
                Self::merged(pr, delete_branch);
            }
            WriteAction::EnableAutoMerge { method, .. } => pr.auto_merge = Some(method),
            WriteAction::DisableAutoMerge => pr.auto_merge = None::<MergeMethod>,
            WriteAction::Enqueue => pr.is_in_merge_queue = true,
            WriteAction::UpdateBranch => {
                pr.summary.mergeable = Mergeable::Clean;
                pr.summary.head_sha = format!("{database_id:012x}");
            }
            WriteAction::DeleteBranch => pr.merge_options.head_exists = false,
            WriteAction::MergeStack { .. } | WriteAction::SetViewed { .. } => {}
            WriteAction::Close => pr.summary.state = PrState::Closed,
            WriteAction::Reopen | WriteAction::MarkReady => pr.summary.state = PrState::Open,
            WriteAction::ConvertToDraft => pr.summary.state = PrState::Draft,
            WriteAction::Edit { title, body } => {
                pr.summary.title = title;
                pr.body = body;
            }
            WriteAction::EditComment { id, body } => {
                if let Some(c) = pr.comments.iter_mut().find(|c| c.database_id == Some(id)) {
                    c.body = body;
                }
            }
            WriteAction::DeleteComment { id } => pr.comments.retain(|c| c.database_id != Some(id)),
            WriteAction::EditPendingComment { id, body } => {
                for c in pr.pending_review.iter_mut().flat_map(|p| &mut p.comments).filter(|c| c.id == id) {
                    c.body.clone_from(&body);
                }
            }
            WriteAction::DeletePendingComment { id } => {
                if let Some(review) = &mut pr.pending_review {
                    review.comments.retain(|c| c.id != id);
                }
            }
            WriteAction::DismissReview { review, .. } => {
                for r in pr.reviews.iter_mut().filter(|r| r.database_id == Some(review)) {
                    r.verdict = ReviewVerdict::Dismissed;
                    r.viewer_can_dismiss = false;
                }
                pr.summary.review = ReviewDecision::ReviewRequired;
            }
            WriteAction::RerunFailedChecks => {
                for c in pr.checks.iter_mut().filter(|c| c.conclusion.is_failure()) {
                    c.conclusion = CheckConclusion::Pending;
                    c.summary = "Running".into();
                }
                pr.summary.checks = ChecksRollup::Pending;
            }
        }
        Ok(json!(WriteReply { done: true, summary, partial: false }))
    }
}

fn comment(id: &str, database_id: u64, body: &str, path: Option<&str>) -> mu_front::host::github::model::Comment {
    serde_json::from_value(json!({
        "id": id, "database_id": database_id, "author": "you", "created_at": "2026-12-21T12:00:00Z", "body": body,
        "path": path, "line": null, "is_outdated": false, "viewer_can_update": true, "viewer_can_delete": true
    }))
    .expect("a comment")
}
