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
    let list = |feed| h.github_pull_requests(feed, None, None, None).unwrap().rows;
    let mine = list(PrFeed::Authored);
    assert_eq!(mine.iter().map(|r| r.number).collect::<Vec<_>>(), [305, 321, 322]);
    let waiting = list(PrFeed::ReviewRequested);
    assert_eq!(
        (waiting[0].number, waiting[0].checks, waiting[0].review),
        (318, PrChecks::Failing, PrReviewState::ReviewRequired)
    );
    let page = |cursor| {
        h.github_pull_requests(PrFeed::Repository { repo: None }, Some("/work/orders".into()), None, cursor).unwrap()
    };
    let first = page(None);
    assert_eq!((first.repo.as_deref(), first.rows.len()), (Some(REPO), 3));
    let second = page(first.next_cursor);
    assert_eq!((second.rows.iter().map(|r| r.number).collect::<Vec<_>>(), second.next_cursor), (vec![322], None));
    assert_eq!(list(PrFeed::Search { query: "webhook".into() })[0].number, 305);
    assert!(h.github_pull_requests(PrFeed::Search { query: "a\nb".into() }, None, None, None).is_err());
}

fn link(host: &str, repo: &str, number: u64) -> PrLinkRow {
    PrLinkRow { repo: repo.into(), number, url: format!("https://{host}/{repo}/pull/{number}") }
}

#[test]
fn transcript_links_open_only_github_pull_requests() {
    let pr = link("github.com", REPO, 318);
    for suffix in ["", "/files", "?tab=checks", "#issuecomment-1"] {
        let url = format!("{}{suffix}", pr.url);
        assert_eq!(github_pr_link(url.clone()), Some(PrLinkRow { url, ..pr.clone() }));
    }
    for url in [
        "https://github.com/acme/orders/issues/318",
        "https://github.com.example/acme/orders/pull/318",
        "https://github.com/acme/orders/pull/318.patch",
        "https://github.com/acme/orders/pull/0",
    ] {
        assert_eq!(github_pr_link(url.into()), None);
    }
}

#[test]
fn linked_pull_requests_batch_valid_links_and_return_summaries_in_link_order() {
    let h = host();
    let orders = |number| link("github.com", REPO, number);
    let mut links = vec![orders(318)];
    links.extend((1000..).take(MAX_LINKS_PER_SESSION).map(orders));
    links.extend([
        link("github.com", "ACME/Orders", 318),
        link("enterprise.example", REPO, 321),
        PrLinkRow { number: 322, ..orders(318) },
        PrLinkRow { url: "not a PR link".into(), ..orders(322) },
        orders(i32::MAX as u64 + 1),
        orders(305),
    ]);
    let rows = h.github_pull_request_summaries(links).unwrap();
    assert_eq!(
        rows.iter().map(|r| (r.number, r.checks)).collect::<Vec<_>>(),
        [(318, PrChecks::Failing), (305, PrChecks::Passing)]
    );
    assert_eq!(rows[0], h.github_pull_request(REPO.into(), 318).unwrap().summary);
}

#[test]
fn reading_linked_summaries_does_not_send_unknown_calls_to_older_hosts() {
    let mut h = host();
    std::sync::Arc::get_mut(&mut h).unwrap().claim_wire(GITHUB_PR_SUMMARIES_WIRE - 1);
    assert!(h.github_pull_request_summaries(vec![]).unwrap().is_empty());
    let err = h.github_pull_request_summaries(vec![link("github.com", REPO, 318)]).unwrap_err();
    assert!(err.to_string().contains("Update mu on the host"), "{err}");
    assert_eq!(h.github_pull_request(REPO.into(), 318).unwrap().summary.number, 318);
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
    let diff = host().github_pull_request_diff(REPO.into(), 318, None).unwrap();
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
    assert_eq!(after.threads.len(), 3);
    assert_eq!(after.reviews.last().unwrap().verdict, PrVerdict::ChangesRequested);
    assert_eq!(h.github_pull_request(REPO.into(), 305).unwrap().comments.len(), 1, "another pull request is untouched");
}

#[test]
fn management_needs_a_newer_host_than_reading_does() {
    let mut h = host();
    std::sync::Arc::get_mut(&mut h).unwrap().claim_wire(48);
    let d = h.github_pull_request(REPO.into(), 305).unwrap();
    assert!(d.actions.merge_blocked.unwrap().contains("Update mu"));
    let needs_update = |r: Result<(), MobileError>| assert!(r.unwrap_err().to_string().contains("Update mu"));
    needs_update(h.github_stack(REPO.into(), 321).map(drop));
    needs_update(h.github_check_log(REPO.into(), 9001).map(drop));
    needs_update(h.github_viewed_files(REPO.into(), 318).map(drop));
    needs_update(h.github_pull_requests(PrFeed::Authored, None, None, Some("3".into())).map(drop));
    needs_update(
        h.github_pull_request_diff(REPO.into(), 318, Some(PrDiffScope::Commit { sha: "ab".into() })).map(drop),
    );
    needs_update(write(&h, 305, None, GithubWrite::Close, false).map(drop));
    h.github_pull_requests(PrFeed::Authored, None, None, None).unwrap();
    h.github_pull_request_diff(REPO.into(), 318, None).unwrap();
    write(&h, 305, None, GithubWrite::Comment { body: "x".into() }, false).unwrap();
}

#[test]
fn a_pull_request_says_what_can_be_done_with_it() {
    let h = host();
    let ready = h.github_pull_request(REPO.into(), 305).unwrap();
    assert_eq!(
        (ready.actions.merge_blocked.as_deref(), ready.actions.default_method),
        (None, Some(PrMergeMethod::Squash))
    );
    assert_eq!(ready.actions.methods[0].title, "Retry flaky webhook delivery (#305)");
    assert!(ready.reviews[0].dismissible && ready.comments[0].editable && ready.comments[0].deletable);
    let blocked = h.github_pull_request(REPO.into(), 318).unwrap();
    assert_eq!(blocked.actions.merge_blocked.as_deref(), Some("Blocked: required reviews or checks"));
    assert_eq!(blocked.checks[0].job_id, Some(9001));
    assert_eq!(blocked.checks[1].job_id, None);
    let log = h.github_check_log(REPO.into(), 9001).unwrap();
    assert!(log.truncated && log.log.contains("page_after_insert"));
}

#[test]
fn a_diff_can_be_scoped_and_files_marked_viewed() {
    let h = host();
    let names = |scope| {
        let diff = h.github_pull_request_diff(REPO.into(), 318, scope).unwrap();
        diff.files.into_iter().map(|f| f.filename).collect::<Vec<_>>()
    };
    assert_eq!(names(Some(PrDiffScope::Commit { sha: "a1b2c3d4e5f6".into() })), ["tests/orders_page.rs"]);
    assert_eq!(names(None).len(), 3);
    let since = h.github_pull_request(REPO.into(), 318).unwrap();
    let base = since.last_review_commit.unwrap();
    let scope = PrDiffScope::Compare { base, head: since.summary.head_sha };
    assert_eq!(names(Some(scope)), ["tests/orders_page.rs"]);
    let viewed = |path: &str| {
        let files = h.github_viewed_files(REPO.into(), 318).unwrap();
        files.into_iter().find(|f| f.path == path).unwrap().state
    };
    assert_eq!(viewed("tests/orders_page.rs"), PrViewedState::Viewed);
    let write_viewed = GithubWrite::SetViewed { path: "src/orders/list.rs".into(), viewed: true };
    write(&h, 318, None, write_viewed, true).unwrap();
    assert_eq!(viewed("src/orders/list.rs"), PrViewedState::Viewed);
}

#[test]
fn managing_writes_show_after_a_refresh() {
    let h = host();
    let head = |n| h.github_pull_request(REPO.into(), n).unwrap().summary.head_sha;
    let act = |n, w| write(&h, n, Some(&head(n)), w, true).unwrap();
    act(305, GithubWrite::Edit { title: "Retry webhooks".into(), body: "b".into() });
    let blank = GithubWrite::Edit { title: " ".into(), body: "b".into() };
    assert!(write(&h, 305, None, blank, false).is_err());
    act(305, GithubWrite::EditComment { id: 2, body: "Backoff doubles each time.".into() });
    assert_eq!(h.github_pull_request(REPO.into(), 305).unwrap().comments[0].body, "Backoff doubles each time.");
    act(305, GithubWrite::DeleteComment { id: 2 });
    act(305, GithubWrite::DismissReview { review: 501, message: "outdated".into() });
    act(318, GithubWrite::RerunFailedChecks);
    let d = h.github_pull_request(REPO.into(), 305).unwrap();
    assert_eq!(
        (d.summary.title.as_str(), d.comments.len(), d.reviews[0].verdict),
        ("Retry webhooks", 0, PrVerdict::Dismissed)
    );
    assert_eq!(h.github_pull_request(REPO.into(), 318).unwrap().summary.checks, PrChecks::Pending);

    let merge = GithubWrite::Merge { method: PrMergeMethod::Squash, title: None, message: None, delete_branch: true };
    assert!(write(&h, 318, Some(&head(318)), merge.clone(), true).unwrap_err().to_string().contains("Blocked"));
    act(305, merge);
    let merged = h.github_pull_request(REPO.into(), 305).unwrap();
    assert_eq!(merged.summary.status, PrStatus::Merged);
    assert!(!merged.actions.can_delete_branch);
}

#[test]
fn a_closed_pull_request_can_be_reopened() {
    let h = host();
    let read = || h.github_pull_request(REPO.into(), 318).unwrap();
    write(&h, 318, None, GithubWrite::Close, true).unwrap();
    let closed = read();
    assert_eq!((closed.summary.status, closed.actions.can_reopen), (PrStatus::Closed, true));
    write(&h, 318, None, GithubWrite::Reopen, true).unwrap();
    assert_eq!(read().summary.status, PrStatus::Open);
}

#[test]
fn a_stack_merges_together() {
    let h = host();
    let stack = h.github_stack(REPO.into(), 322).unwrap();
    assert_eq!(stack.members.iter().map(|m| m.row.number).collect::<Vec<_>>(), [321, 322]);
    assert_eq!(stack.rebase_number, Some(321));
    assert!(stack.rebase_prompt.as_deref().unwrap().contains("Rebase the stack #321"));
    let steps: Vec<_> =
        stack.members.iter().map(|m| PrStackStep { number: m.row.number, head_sha: m.row.head_sha.clone() }).collect();
    let head = steps[1].head_sha.clone();
    let merge = GithubWrite::MergeStack { method: PrMergeMethod::Squash, base: stack.base, steps };
    assert!(write(&h, 322, Some(&head), merge.clone(), false).unwrap().summary.contains("#321, #322"));
    assert!(write(&h, 322, Some(&head), merge, true).unwrap().done);
    for n in [321, 322] {
        assert_eq!(h.github_pull_request(REPO.into(), n).unwrap().summary.status, PrStatus::Merged);
    }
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
