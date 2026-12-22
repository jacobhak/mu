use super::*;
use crate::MobileClient;

const REPO: &str = "acme/orders";

fn host() -> std::sync::Arc<HostChannel> {
    MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap()
}

fn write(
    h: &HostChannel,
    n: u64,
    head: Option<&str>,
    w: GithubWrite,
    confirm: bool,
) -> Result<GithubWriteResult, MobileError> {
    h.github_write(REPO.into(), n, head.map(Into::into), w, confirm)
}

#[test]
fn feeds_list_the_viewers_pull_requests_and_the_ones_waiting_for_them() {
    let h = host();
    let status = h.github_status(None).unwrap();
    assert!(status.signed_in);
    let list = |feed| h.github_pull_requests(feed, None, None).unwrap().rows;
    let mine = list(PrFeed::Authored);
    assert_eq!(mine.iter().map(|r| r.number).collect::<Vec<_>>(), [305]);
    let waiting = list(PrFeed::ReviewRequested);
    assert_eq!(
        (waiting[0].number, waiting[0].checks, waiting[0].review),
        (318, PrChecks::Failing, PrReviewState::ReviewRequired)
    );
    let repo = h.github_pull_requests(PrFeed::Repository { repo: None }, Some("/work/orders".into()), None).unwrap();
    assert_eq!((repo.repo.as_deref(), repo.rows.len()), (Some(REPO), 2));
    assert_eq!(list(PrFeed::Search { query: "webhook".into() })[0].number, 305);
    assert!(h.github_pull_requests(PrFeed::Search { query: "a\nb".into() }, None, None).is_err());
}

#[test]
fn a_pull_request_shows_its_checks_reviews_threads_and_commits() {
    let h = host();
    let d = h.github_pull_request(REPO.into(), 318).unwrap();
    assert_eq!((d.summary.title.as_str(), d.author.as_str()), ("Cursor pagination for /orders", "mira"));
    assert_eq!(
        d.checks.iter().map(|c| c.state).collect::<Vec<_>>(),
        [PrCheckState::Failure, PrCheckState::Pending, PrCheckState::Success]
    );
    assert_eq!(d.threads[0].comments.len(), 2);
    assert_eq!((d.threads[0].line, d.threads[0].side, d.threads[0].resolved), (Some(14), PrSide::Right, false));
    assert_eq!(d.commits.len(), 2);
    assert!(d.pending.is_empty() && d.omitted.is_none());
    assert!(h.github_pull_request(REPO.into(), 9999).unwrap_err().to_string().contains("not found"));
    assert!(h.github_pull_request("nope".into(), 1).is_err());
}

#[test]
fn a_diff_gives_each_row_the_line_numbers_a_comment_needs() {
    let diff = host().github_pull_request_diff(REPO.into(), 318).unwrap();
    let list = &diff.files[0];
    assert_eq!(list.filename, "src/orders/list.rs");
    let added: Vec<_> =
        list.rows.iter().filter(|r| r.kind == DiffRowKind::Added).map(|r| (r.new_line.unwrap(), r.old_line)).collect();
    assert_eq!(added[0], (11, None));
    let removed = list.rows.iter().find(|r| r.kind == DiffRowKind::Removed).unwrap();
    assert_eq!((removed.old_line, removed.new_line), (Some(11), None));
    let context = list.rows.iter().find(|r| r.kind == DiffRowKind::Context).unwrap();
    assert_eq!((context.old_line, context.new_line), (Some(10), Some(10)));
    assert_eq!(list.rows[0].kind, DiffRowKind::Hunk);
    assert!(!list.no_patch && diff.head_sha == "a1b2c3d4e5f6");
}

#[test]
fn hunk_headers_without_counts_and_no_newline_notes_parse() {
    let rows = diff_rows("@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file");
    assert_eq!(rows[1].old_line, Some(1));
    assert_eq!(rows[2].new_line, Some(1));
    assert_eq!((rows[3].kind, rows[3].old_line, rows[3].new_line), (DiffRowKind::Note, None, None));
    assert_eq!(hunk_starts(" -12,3 +40,6 @@ fn x"), (12, 40));
}

#[test]
fn a_write_changes_nothing_until_it_is_confirmed_and_then_only_the_sample_state() {
    let h = host();
    let before = h.github_pull_request(REPO.into(), 318).unwrap();
    let head = Some(before.summary.head_sha.as_str());
    let preview = write(&h, 318, head, GithubWrite::Comment { body: "Thanks!".into() }, false).unwrap();
    assert!(!preview.done && preview.summary.contains("acme/orders#318"));
    assert_eq!(h.github_pull_request(REPO.into(), 318).unwrap(), before);

    assert!(write(&h, 318, head, GithubWrite::Comment { body: "Thanks!".into() }, true).unwrap().done);
    let line = GithubWrite::LineComment {
        path: "src/orders/list.rs".into(),
        line: 11,
        side: PrSide::Right,
        start_line: None,
        body: "Why PAGE + 1?".into(),
    };
    write(&h, 318, head, line, true).unwrap();
    write(&h, 318, head, GithubWrite::ReplyThread { thread: "PRRT_1".into(), body: "Makes sense.".into() }, true)
        .unwrap();
    write(&h, 318, head, GithubWrite::ResolveThread { thread: "PRRT_1".into(), resolved: true }, true).unwrap();
    let mid = h.github_pull_request(REPO.into(), 318).unwrap();
    assert_eq!(mid.comments.last().unwrap().body, "Thanks!");
    assert_eq!((mid.pending.len(), mid.pending[0].line), (1, 11));
    assert_eq!((mid.threads[0].comments.len(), mid.threads[0].resolved), (3, true));

    let submitted = write(
        &h,
        318,
        head,
        GithubWrite::SubmitReview { event: PrReviewEvent::RequestChanges, body: "Fix the stale cursor.".into() },
        true,
    )
    .unwrap();
    assert!(submitted.done && submitted.summary.contains("request changes"));
    let after = h.github_pull_request(REPO.into(), 318).unwrap();
    assert!(after.pending.is_empty());
    assert_eq!(after.threads.len(), 2);
    assert_eq!(after.reviews.last().unwrap().verdict, PrVerdict::ChangesRequested);
    assert_eq!(h.github_pull_request(REPO.into(), 305).unwrap().comments.len(), 0, "another pull request is untouched");
}

#[test]
fn a_stale_head_an_unknown_thread_and_your_own_pull_request_are_refused() {
    let h = host();
    let stale = write(&h, 318, Some("old"), GithubWrite::Comment { body: "x".into() }, true).unwrap_err();
    assert!(stale.to_string().contains("new commits"), "{stale}");
    let gone =
        write(&h, 318, None, GithubWrite::ResolveThread { thread: "nope".into(), resolved: true }, true).unwrap_err();
    assert!(gone.to_string().contains("not on this pull request"));
    let own =
        write(&h, 305, None, GithubWrite::SubmitReview { event: PrReviewEvent::Approve, body: String::new() }, true)
            .unwrap_err();
    assert!(own.to_string().contains("your own"));
    assert!(write(&h, 318, None, GithubWrite::Comment { body: "  ".into() }, true).is_err());
    assert!(
        write(
            &h,
            318,
            None,
            GithubWrite::SubmitReview { event: PrReviewEvent::RequestChanges, body: String::new() },
            true
        )
        .is_err()
    );
    assert!(write(&h, 318, None, GithubWrite::DiscardPending, true).is_err());
    assert_eq!(h.github_pull_request(REPO.into(), 318).unwrap().comments.len(), 1);
}
