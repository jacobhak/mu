use super::*;
use mu_github::fake::{Fake, Resp};
use mu_github::{PrFile, Token};
use serde_json::json;

fn client(fake: &Fake) -> Client {
    Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap()
}

fn args(action: WriteAction, confirm: bool) -> WriteArgs {
    WriteArgs { repo: "acme/widget".into(), number: 7, head_sha: Some("abc".into()), action, confirm }
}

/// Answers the detail read with one open pull request at `abc`; anything else is recorded as a write.
fn host() -> impl Fn(&mu_github::fake::Req) -> Resp + Send + Sync + 'static {
    |req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("viewerLatestReview") {
            return Resp::ok(
                &json!({"data":{"viewer":{"login":"me"},"repository":{"pullRequest":{
                    "number":7,"state":"OPEN","id":"PR_7","headRefOid":"abc",
                    "reviewThreads":{"nodes":[{"id":"thread","path":"a.rs","line":3,"diffSide":"RIGHT","isResolved":false,"comments":{"nodes":[]}}]}
                }}}})
                .to_string(),
            );
        }
        Resp::ok(
            r#"{"data":{"addPullRequestReview":{"clientMutationId":null},"addPullRequestReviewThreadReply":{"clientMutationId":null},"submitPullRequestReview":{"clientMutationId":null},"resolveReviewThread":{"clientMutationId":null}}}"#,
        )
    }
}

fn writes(fake: &Fake) -> Vec<String> {
    fake.requests()
        .into_iter()
        .filter(|r| r.method != "POST" || r.path != "/graphql" || !r.body.contains("viewerLatestReview"))
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[tokio::test]
async fn nothing_is_written_until_the_client_confirms() {
    let fake = Fake::start(host()).await;
    let c = client(&fake);
    let actions = [
        WriteAction::Comment { body: "hello".into() },
        WriteAction::LineComment {
            path: "a.rs".into(),
            line: 3,
            side: Side::Right,
            start_line: None,
            body: "x".into(),
        },
        WriteAction::ReplyThread { thread: "thread".into(), body: "r".into() },
        WriteAction::ResolveThread { thread: "thread".into(), resolved: true },
        WriteAction::SubmitReview { verdict: Verdict::Approve, body: String::new() },
        WriteAction::DiscardPending,
    ];
    for action in actions {
        let reply = write(&c, args(action, false)).await.unwrap();
        assert!(!reply.done, "{reply:?}");
        assert!(reply.summary.contains("acme/widget#7"), "{reply:?}");
    }
    assert!(fake.requests().is_empty(), "an unconfirmed call reached GitHub: {:?}", fake.requests());
}

#[tokio::test]
async fn a_confirmed_write_checks_the_head_and_the_thread_before_it_writes() {
    let fake = Fake::start(host()).await;
    let c = client(&fake);
    let mut stale = args(WriteAction::Comment { body: "hello".into() }, true);
    stale.head_sha = Some("old".into());
    assert!(write(&c, stale).await.unwrap_err().contains("new commits"));
    let missing = args(WriteAction::ResolveThread { thread: "gone".into(), resolved: true }, true);
    assert!(write(&c, missing).await.unwrap_err().contains("not on this pull request"));
    assert_eq!(writes(&fake), Vec::<String>::new(), "a refused write must not reach GitHub");

    let done = write(&c, args(WriteAction::Comment { body: " hello ".into() }, true)).await.unwrap();
    assert!(done.done);
    write(&c, args(WriteAction::ReplyThread { thread: "thread".into(), body: "r".into() }, true)).await.unwrap();
    write(&c, args(WriteAction::SubmitReview { verdict: Verdict::RequestChanges, body: "fix it".into() }, true))
        .await
        .unwrap();
    let w = writes(&fake);
    assert_eq!(w.len(), 3, "{w:?}");
    assert_eq!(w[0], "POST /repos/acme/widget/issues/7/comments");
    let comment = fake.requests().into_iter().find(|r| r.path.ends_with("/comments")).unwrap();
    assert_eq!(comment.json(), json!({"body":"hello"}));
    let review = fake.requests().into_iter().last().unwrap().json();
    assert_eq!(review["variables"]["input"]["event"], "REQUEST_CHANGES");
    assert_eq!(review["variables"]["input"]["pullRequestId"], "PR_7");
}

#[test]
fn arguments_are_checked_for_shape_before_anything_is_sent() {
    let ok = |a: WriteAction| args(a, true).validated();
    assert!(ok(WriteAction::Comment { body: "  ".into() }).is_err());
    assert!(ok(WriteAction::Comment { body: "x".repeat(BODY_MAX + 1) }).is_err());
    assert!(ok(WriteAction::Comment { body: "a\u{7}b".into() }).is_err());
    assert!(ok(WriteAction::SubmitReview { verdict: Verdict::RequestChanges, body: "".into() }).is_err());
    assert!(ok(WriteAction::SubmitReview { verdict: Verdict::Approve, body: "".into() }).is_ok());
    let line = |line, start_line| WriteAction::LineComment {
        path: "a.rs".into(),
        line,
        side: Side::Left,
        start_line,
        body: "b".into(),
    };
    assert!(ok(line(0, None)).is_err());
    assert!(ok(line(4, Some(5))).is_err());
    assert!(ok(line(4, Some(2))).is_ok());
    for repo in ["", "a", "a/", "/b", "a/b/c", "a b/c", "a/b;c", "../x"] {
        assert!(parse_slug(repo).is_err(), "{repo:?}");
    }
    assert_eq!(parse_slug("acme/my-repo.rs").unwrap().slug(), "acme/my-repo.rs");
    let mut zero = args(WriteAction::DiscardPending, true);
    zero.number = 0;
    assert!(zero.validated().is_err());
    let feed = |q: &str| PrsArgs { feed: Feed::Search { query: q.into() }, cwd: None, limit: Some(500) };
    assert_eq!(feed("is:pr x").validated().unwrap().limit, Some(LIST_MAX));
    assert!(feed("a\nb").validated().is_err());
}

#[test]
fn large_patches_are_cut_at_a_line_and_say_so() {
    let (kept, cut) = clip_patch("@@ -1 +1 @@\n-a\n+bb\n+ccc", 20);
    assert!(cut);
    assert_eq!(kept, "@@ -1 +1 @@\n-a\n+bb");
    assert_eq!(clip_patch("short", 20), ("short".into(), false));
    let (kept, cut) = clip_patch("é\nééé", 4);
    assert!(cut && kept == "é", "{kept:?}");

    let file = |name: &str, patch: Option<String>| PrFile {
        filename: name.into(),
        previous_filename: None,
        additions: 1,
        deletions: 0,
        patch,
        blob_url: String::new(),
    };
    let big = "+x\n".repeat(PATCH_FILE_MAX);
    let files = PrFiles {
        files: (0..12).map(|i| file(&format!("f{i}"), Some(big.clone()))).chain([file("bin", None)]).collect(),
        truncated: false,
    };
    let reply = diff_reply("abc".into(), files);
    assert!(reply.truncated);
    assert!(reply.files[0].patch_truncated && reply.files[0].patch.as_ref().unwrap().len() <= PATCH_FILE_MAX);
    let total: usize = reply.files.iter().filter_map(|f| f.patch.as_ref()).map(String::len).sum();
    assert!(total <= PATCH_TOTAL_MAX, "{total}");
    assert!(reply.files[11].patch_truncated);
    assert!(reply.files[12].patch.is_none() && !reply.files[12].patch_truncated);
}
