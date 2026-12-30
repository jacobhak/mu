//! The desktop's confirmation boundary for destructive PR actions.
use crate::ux::Confirmed;
use mu_front::github::{
    PrService, Repo,
    actions::{self, MergePlan},
};
use mu_github::{Error, MergeMethod, PrDetail, StackMerge, StackStep};
use tokio::sync::oneshot::Receiver;

pub(crate) use actions::{
    FileScope, Reply, ReviewWrite, check_run_log, detail, draft, edit_choices, edit_pr, enqueue, file_contents, files,
    ready, reopen, rerun, review_write, search_prs, set_auto_merge, set_file_viewed, update_branch, viewed_files,
};

pub(crate) fn dismiss_review(
    service: &PrService,
    repo: Repo,
    number: u64,
    review: u64,
    message: String,
    _: Confirmed,
) -> Reply<PrDetail> {
    actions::dismiss_review(service, repo, number, review, message)
}

pub(crate) fn discard_review(
    service: &PrService,
    repo: Repo,
    number: u64,
    id: String,
    _: Confirmed,
) -> Reply<PrDetail> {
    actions::discard_review(service, repo, number, id)
}

pub(crate) fn delete_review_comment(
    service: &PrService,
    repo: Repo,
    number: u64,
    id: String,
    _: Confirmed,
) -> Reply<PrDetail> {
    actions::delete_review_comment(service, repo, number, id)
}

pub(crate) fn delete_conversation_comment(
    service: &PrService,
    repo: Repo,
    number: u64,
    id: u64,
    _: Confirmed,
) -> Reply<PrDetail> {
    actions::delete_conversation_comment(service, repo, number, id)
}

pub(crate) fn merge(service: &PrService, plan: MergePlan, _: Confirmed) -> Reply<Option<Error>> {
    actions::merge(service, plan)
}

pub(crate) fn delete_branch(service: &PrService, repo: Repo, branch: String, sha: String, _: Confirmed) -> Reply<()> {
    actions::delete_branch(service, repo, branch, sha)
}

pub(crate) fn close(service: &PrService, repo: Repo, number: u64, _: Confirmed) -> Reply<()> {
    actions::close(service, repo, number)
}

pub(crate) fn merge_stack(
    service: &PrService,
    repo: Repo,
    steps: Vec<StackStep>,
    method: MergeMethod,
    base: String,
    _: Confirmed,
) -> Option<Receiver<StackMerge>> {
    actions::merge_stack(service, repo, steps, method, base)
}
