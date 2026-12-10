//! What the PR panel asks of GitHub. Each call runs on a thread of its own with the PR service's client
//! (`PrService::run`), never on the UI thread; the receiver gives the result, and `None` says there is no client (no
//! token). The calls that merge or close are named `merge`, `close` and `merge_stack` so that `gates/` can require a
//! `Confirmed` wherever one is made.
use mu_front::github::{PrService, Repo};
use mu_github::{MergeMethod, PrDetail, StackMerge, StackStep};
use tokio::sync::oneshot::Receiver;

/// A call's answer, which is an error when GitHub refused it or could not be reached.
pub type Reply<T> = Option<Receiver<mu_github::Result<T>>>;

pub fn detail(service: &PrService, repo: Repo, number: u64) -> Reply<PrDetail> {
    service.run(move |c| async move { c.pr_detail(&repo, number).await })
}

pub fn ready(service: &PrService, repo: Repo, number: u64) -> Reply<()> {
    service.run(move |c| async move { c.mark_ready(&repo, number).await })
}

pub fn rerun(service: &PrService, repo: Repo, head_sha: String) -> Reply<usize> {
    service.run(move |c| async move { c.rerun_failed_checks(&repo, &head_sha).await })
}

pub fn merge(
    service: &PrService,
    repo: Repo,
    number: u64,
    method: MergeMethod,
    head_sha: String,
    title: Option<String>,
) -> Reply<String> {
    service.run(move |c| async move { c.merge(&repo, number, method, &head_sha, title.as_deref()).await })
}

pub fn close(service: &PrService, repo: Repo, number: u64) -> Reply<()> {
    service.run(move |c| async move { c.close(&repo, number).await })
}

pub fn merge_stack(
    service: &PrService,
    repo: Repo,
    steps: Vec<StackStep>,
    method: MergeMethod,
    base: String,
) -> Option<Receiver<StackMerge>> {
    service.run(move |c| async move { c.merge_stack(&repo, &steps, method, &base).await })
}
