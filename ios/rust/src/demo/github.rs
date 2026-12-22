//! The sample workspace's GitHub: two pull requests held in memory. A confirmed write changes this state and
//! nothing else; no socket opens and no token exists, so nothing here can reach GitHub.

use std::collections::BTreeMap;

use mu_front::host::github::model::{PrDetail, PrSummary};
use mu_front::host::github::{
    DiffFile, DiffReply, Feed, GITHUB_PR, GITHUB_PR_DIFF, GITHUB_PRS, GITHUB_STATUS, GITHUB_WRITE, GithubStatus,
    PrArgs, PrsArgs, PrsReply, StatusArgs, Verdict, WriteAction, WriteArgs, WriteReply,
};
use serde_json::{Value, json};

use super::host_settings::Answered;

const REPO: &str = "acme/orders";
const VIEWER: &str = "demo";

pub(super) struct Sample {
    prs: BTreeMap<u64, PrDetail>,
    next: u64,
}

fn summary(number: u64, title: &str, head_ref: &str, sha: &str, checks: &str, review: &str) -> Value {
    json!({
        "repo": {"host": "github.com", "owner": "acme", "name": "orders"},
        "number": number, "title": title, "url": format!("https://github.com/{REPO}/pull/{number}"),
        "state": "Open", "head_ref": head_ref, "base_ref": "main", "head_sha": sha,
        "checks": checks, "review": review, "mergeable": "Clean", "updated_at": "2026-12-20T16:40:00Z"
    })
}

fn pr_review_requested() -> Value {
    let checks = json!([
        {"name": "test", "workflow": "CI", "conclusion": "Failure", "url": null, "summary": "1 test failed: page_after_insert", "started_at": "2026-12-20T16:10:00Z", "required": true, "completed_at": "2026-12-20T16:14:00Z"},
        {"name": "lint", "workflow": "CI", "conclusion": "Pending", "url": null, "summary": "Running", "started_at": "2026-12-20T16:10:00Z", "required": false, "completed_at": ""},
        {"name": "build", "workflow": "CI", "conclusion": "Success", "url": null, "summary": "Passed", "started_at": "2026-12-20T16:10:00Z", "required": true, "completed_at": "2026-12-20T16:12:00Z"}
    ]);
    let threads = json!([{
        "id": "PRRT_1", "path": "src/orders/list.rs", "line": 14, "original_line": 14, "side": "Right",
        "is_resolved": false, "is_outdated": false, "diff_hunk": "@@ -10,7 +10,13 @@",
        "comments": [
            {"id": "PRRC_1", "database_id": 11, "author": "kenji", "created_at": "2026-12-19T11:00:00Z", "body": "What happens when the cursor is stale?", "path": "src/orders/list.rs", "line": 14, "is_outdated": false},
            {"id": "PRRC_2", "database_id": 12, "author": "mira", "created_at": "2026-12-19T12:30:00Z", "body": "It returns an empty page and a fresh cursor.", "path": "src/orders/list.rs", "line": 14, "is_outdated": false}
        ],
        "omitted_comments": 0
    }]);
    let commits = json!([
        {"sha": "9f8e7d6c5b4a", "headline": "Add Cursor type", "author": "mira", "committed_at": "2026-12-18T09:00:00Z", "checks": "Passing"},
        {"sha": "a1b2c3d4e5f6", "headline": "Page /orders by cursor", "author": "mira", "committed_at": "2026-12-20T16:05:00Z", "checks": "Failing"}
    ]);
    json!({
        "viewer_is_author": false, "pending_review": null, "id": "PR_318", "last_review_commit": null,
        "summary": summary(318, "Cursor pagination for /orders", "mira/cursor-pagination", "a1b2c3d4e5f6", "Failing", "ReviewRequired"),
        "body": "Replaces offset paging on `/orders` with an opaque cursor, so a page no longer skips rows inserted while a client is reading.\n\nCloses #301.",
        "author": "mira", "created_at": "2026-12-18T09:12:00Z",
        "labels": [{"name": "api", "color": "0e8a16"}], "assignees": [], "milestone": null, "closing_issues": [],
        "additions": 24, "deletions": 6, "changed_files": 2, "auto_merge": null, "is_in_merge_queue": false,
        "checks": checks,
        "reviews": [{"author": "kenji", "verdict": "Commented", "submitted_at": "2026-12-19T11:00:00Z", "body": "A few questions on the cursor shape."}],
        "requested_reviewers": [VIEWER],
        "comments": [{"id": "IC_1", "database_id": 1, "author": "mira", "created_at": "2026-12-18T09:20:00Z", "body": "The cursor is the last `(created_at, id)` pair, base64 encoded.", "path": null, "line": null, "is_outdated": false}],
        "threads": threads,
        "commits": commits,
        "allowed_merge_methods": ["Squash"],
        "omitted": {"comments": 0, "threads": 0, "commits": 0, "checks": 0, "reviews": 0}
    })
}

fn pr_authored() -> Value {
    json!({
        "viewer_is_author": true, "pending_review": null, "id": "PR_305", "last_review_commit": null,
        "summary": summary(305, "Retry flaky webhook delivery", "demo/webhook-retry", "0a1b2c3d4e5f", "Passing", "Approved"),
        "body": "Retries a webhook delivery with backoff, three times, before it is marked failed.",
        "author": VIEWER, "created_at": "2026-12-17T14:00:00Z",
        "labels": [], "assignees": [VIEWER], "milestone": null, "closing_issues": [],
        "additions": 9, "deletions": 1, "changed_files": 1, "auto_merge": null, "is_in_merge_queue": false,
        "checks": [{"name": "build", "workflow": "CI", "conclusion": "Success", "url": null, "summary": "Passed", "started_at": "2026-12-20T10:00:00Z", "required": true, "completed_at": "2026-12-20T10:03:00Z"}],
        "reviews": [{"author": "mira", "verdict": "Approved", "submitted_at": "2026-12-19T15:00:00Z", "body": "Looks good."}],
        "requested_reviewers": [], "comments": [], "threads": [],
        "commits": [{"sha": "0a1b2c3d4e5f", "headline": "Retry webhook delivery", "author": VIEWER, "committed_at": "2026-12-17T13:50:00Z", "checks": "Passing"}],
        "allowed_merge_methods": ["Squash"],
        "omitted": {"comments": 0, "threads": 0, "commits": 0, "checks": 0, "reviews": 0}
    })
}

const LIST_PATCH: &str = "@@ -10,7 +10,13 @@ pub fn list(db: &Db, after: Option<Cursor>) -> Page {\n     let mut query = db.orders();\n-    if let Some(offset) = offset {\n-        query = query.skip(offset);\n+    if let Some(cursor) = after {\n+        query = query.after(cursor.created_at, cursor.id);\n     }\n-    let rows = query.limit(PAGE).fetch();\n-    Page { rows, next: offset + PAGE }\n+    let rows = query.limit(PAGE + 1).fetch();\n+    let next = rows.get(PAGE).map(Cursor::of);\n+    Page { rows: rows.into_iter().take(PAGE).collect(), next }\n }";
const TEST_PATCH: &str = "@@ -1,4 +1,9 @@\n use orders::list;\n \n+#[test]\n+fn page_after_insert() {\n+    let page = list(&db(), Some(stale_cursor()));\n+    assert!(page.rows.is_empty());\n+}\n+\n #[test]\n fn first_page() {";
const RETRY_PATCH: &str = "@@ -20,5 +20,13 @@ fn deliver(hook: &Hook) -> Result<()> {\n-    send(hook)\n+    for attempt in 0..3 {\n+        if send(hook).is_ok() {\n+            return Ok(());\n+        }\n+        sleep(backoff(attempt));\n+    }\n+    Err(Failed)\n }";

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

impl Default for Sample {
    fn default() -> Self {
        let prs = [pr_review_requested(), pr_authored()]
            .into_iter()
            .map(|v| serde_json::from_value::<PrDetail>(v).expect("the sample pull request decodes"))
            .map(|d| (d.summary.number, d))
            .collect();
        Self { prs, next: 1000 }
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

    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        let result = match name {
            GITHUB_STATUS => {
                decode::<StatusArgs>(args).map(|_| json!(GithubStatus { signed_in: true, repo: Some(REPO.into()) }))
            }
            GITHUB_PRS => decode::<PrsArgs>(args).and_then(PrsArgs::validated).map(|a| json!(self.list(a))),
            GITHUB_PR => decode::<PrArgs>(args)
                .and_then(PrArgs::validated)
                .and_then(|a| Ok(json!(self.pr(&a.repo, a.number)?.clone()))),
            GITHUB_PR_DIFF => decode::<PrArgs>(args).and_then(PrArgs::validated).and_then(|a| {
                let head = self.pr(&a.repo, a.number)?.summary.head_sha.clone();
                let files = match a.number {
                    318 => vec![
                        file("src/orders/list.rs", 8, 5, LIST_PATCH),
                        file("tests/orders_page.rs", 5, 0, TEST_PATCH),
                    ],
                    _ => vec![file("src/webhook.rs", 9, 1, RETRY_PATCH)],
                };
                Ok(json!(DiffReply { head_sha: head, files, truncated: false }))
            }),
            GITHUB_WRITE => decode::<WriteArgs>(args).and_then(WriteArgs::validated).and_then(|a| self.write(a)),
            _ => return None,
        };
        Some(match result {
            Ok(v) => Answered::ok(v),
            Err(e) => Answered::err(e),
        })
    }

    fn list(&self, a: PrsArgs) -> PrsReply {
        let all = || self.prs.values().map(|d| d.summary.clone());
        let mine = |s: &PrSummary| self.prs[&s.number].viewer_is_author;
        let (repo, mut prs): (Option<String>, Vec<PrSummary>) = match a.feed {
            Feed::Authored => (None, all().filter(mine).collect()),
            Feed::ReviewRequested => (None, all().filter(|s| !mine(s)).collect()),
            Feed::Repo { .. } => (Some(REPO.into()), all().collect()),
            Feed::Search { query } => {
                let q = query.to_lowercase();
                (None, all().filter(|s| s.title.to_lowercase().contains(&q) || s.number.to_string() == q).collect())
            }
        };
        prs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.number.cmp(&b.number)));
        PrsReply { repo, prs }
    }

    fn write(&mut self, a: WriteArgs) -> Result<Value, String> {
        let summary = a.summary();
        if !a.confirm {
            return Ok(json!(WriteReply { done: false, summary }));
        }
        let (comment_id, pending_id) = (self.id("IC"), self.id("PRRC"));
        let pr = self.pr(&a.repo, a.number)?;
        if a.head_sha.as_deref().is_some_and(|h| h != pr.summary.head_sha) {
            return Err("The pull request has new commits since you opened it. Refresh it and review again.".into());
        }
        match a.action {
            WriteAction::Comment { body } => pr.comments.push(comment(&comment_id, &body, None)),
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
                let t = pr
                    .threads
                    .iter_mut()
                    .find(|t| t.id == thread)
                    .ok_or("That thread is not on this pull request any more. Refresh it.")?;
                t.comments.push(comment(&comment_id, &body, Some(&t.path)));
            }
            WriteAction::ResolveThread { thread, resolved } => {
                let t = pr
                    .threads
                    .iter_mut()
                    .find(|t| t.id == thread)
                    .ok_or("That thread is not on this pull request any more. Refresh it.")?;
                t.is_resolved = resolved;
            }
            WriteAction::SubmitReview { verdict, body } => {
                if verdict != Verdict::Comment && pr.viewer_is_author {
                    return Err("You cannot approve or request changes on your own pull request.".into());
                }
                if verdict == Verdict::Comment && body.is_empty() && pr.pending_review.is_none() {
                    return Err("A comment-only review needs a note or pending comments".into());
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
            WriteAction::DiscardPending => {
                pr.pending_review.take().ok_or("You have no pending review on this pull request")?;
            }
        }
        Ok(json!(WriteReply { done: true, summary }))
    }
}

fn comment(id: &str, body: &str, path: Option<&str>) -> mu_front::host::github::model::Comment {
    serde_json::from_value(json!({
        "id": id, "database_id": null, "author": "you", "created_at": "2026-12-21T12:00:00Z", "body": body,
        "path": path, "line": null, "is_outdated": false
    }))
    .expect("a comment")
}
