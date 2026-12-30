//! On-demand PR work. The receiver reports the result; `None` means the service has no GitHub client.
use super::PrService;
use mu_github::{
    AutoMerge, EditChoices, Error, MergeMethod, PrDetail, PrEdit, PrFiles, PrSummary, Repo, ReviewEvent, ReviewLine,
    StackMerge, StackStep, Thread, ViewedState,
};
use std::collections::HashMap;
use tokio::sync::oneshot::Receiver;

pub type Reply<T> = Option<Receiver<mu_github::Result<T>>>;

pub enum FileScope {
    Pull(u64),
    Commit(String),
    Compare { base: String, head: String },
}

pub fn files(service: &PrService, repo: Repo, scope: FileScope) -> Reply<PrFiles> {
    service.run(move |c| async move {
        match scope {
            FileScope::Pull(number) => c.pr_files(&repo, number).await,
            FileScope::Commit(sha) => c.commit_files(&repo, &sha).await,
            FileScope::Compare { base, head } => c.compare(&repo, &base, &head).await,
        }
    })
}

pub fn file_contents(service: &PrService, repo: Repo, path: String, git_ref: String) -> Reply<String> {
    service.run(move |c| async move { c.file_contents(&repo, &path, &git_ref).await })
}

pub fn check_run_log(service: &PrService, repo: Repo, job_id: u64) -> Reply<String> {
    service.run(move |c| async move { c.check_run_log(&repo, job_id).await })
}

pub fn search_prs(service: &PrService, query: String, limit: u32) -> Reply<Vec<PrSummary>> {
    service.run(move |c| async move { c.search_prs(&query, limit).await })
}

pub fn viewed_files(service: &PrService, repo: Repo, number: u64) -> Reply<HashMap<String, ViewedState>> {
    service.run(move |c| async move { c.viewed_files(&repo, number).await })
}

pub fn set_file_viewed(service: &PrService, id: String, path: String, viewed: bool) -> Reply<()> {
    service.run(move |c| async move { c.set_file_viewed(&id, &path, viewed).await })
}

pub fn detail(service: &PrService, repo: Repo, number: u64) -> Reply<PrDetail> {
    service.run(move |c| async move { c.pr_detail(&repo, number).await })
}

#[derive(Debug)]
pub enum ReviewWrite {
    Reply { thread: String, body: String },
    Resolve { thread: String, resolved: bool },
    Conversation(String),
    EditConversation { id: u64, body: String },
    Line { anchor: ReviewLine, body: String, head: String, pending: bool },
    File { path: String, body: String, head: String, pending: bool },
    EditPending { id: String, body: String },
    Submit { event: ReviewEvent, body: String },
}

impl ReviewWrite {
    pub fn toggle_resolution(thread: &Thread) -> Self {
        Self::Resolve { thread: thread.id.clone(), resolved: !thread.is_resolved }
    }
}

fn check_review_head(detail: &PrDetail, head: &str) -> mu_github::Result<()> {
    if detail.summary.head_sha != head {
        return Err(Error::Refused("The branch changed. Reopen Files Changed before commenting.".into()));
    }
    Ok(())
}

pub fn review_write(service: &PrService, repo: Repo, number: u64, write: ReviewWrite) -> Reply<PrDetail> {
    service.run(move |c| async move {
        match write {
            ReviewWrite::Reply { thread, body } => c.reply_to_thread(&thread, &body).await?,
            ReviewWrite::Resolve { thread, resolved } => c.set_thread_resolved(&thread, resolved).await?,
            ReviewWrite::Conversation(body) => c.add_conversation_comment(&repo, number, &body).await?,
            ReviewWrite::EditConversation { id, body } => c.update_conversation_comment(&repo, id, &body).await?,
            ReviewWrite::Line { anchor, body, head, pending } => {
                let detail = c.pr_detail(&repo, number).await?;
                check_review_head(&detail, &head)?;
                if pending {
                    c.add_pending_line(&detail, &anchor, &body).await?;
                } else {
                    c.add_single_line_comment(&detail, &anchor, &body).await?;
                }
            }
            ReviewWrite::File { path, body, head, pending } => {
                let detail = c.pr_detail(&repo, number).await?;
                check_review_head(&detail, &head)?;
                c.add_file_comment(&detail, &path, &body, pending).await?;
            }
            ReviewWrite::EditPending { id, body } => c.update_pending_comment(&id, &body).await?,
            ReviewWrite::Submit { event, body } => {
                let detail = c.pr_detail(&repo, number).await?;
                c.submit_review(&detail, event, &body).await?;
            }
        }
        c.pr_detail(&repo, number).await
    })
}

pub fn dismiss_review(service: &PrService, repo: Repo, number: u64, review: u64, message: String) -> Reply<PrDetail> {
    service.run(move |c| async move {
        c.dismiss_review(&repo, number, review, &message).await?;
        c.pr_detail(&repo, number).await
    })
}

pub fn discard_review(service: &PrService, repo: Repo, number: u64, id: String) -> Reply<PrDetail> {
    service.run(move |c| async move {
        c.discard_review(&id).await?;
        c.pr_detail(&repo, number).await
    })
}

pub fn delete_review_comment(service: &PrService, repo: Repo, number: u64, id: String) -> Reply<PrDetail> {
    service.run(move |c| async move {
        c.delete_pending_comment(&id).await?;
        c.pr_detail(&repo, number).await
    })
}

pub fn delete_conversation_comment(service: &PrService, repo: Repo, number: u64, id: u64) -> Reply<PrDetail> {
    service.run(move |c| async move {
        c.delete_conversation_comment(&repo, id).await?;
        c.pr_detail(&repo, number).await
    })
}

pub fn ready(service: &PrService, repo: Repo, number: u64) -> Reply<()> {
    service.run(move |c| async move { c.mark_ready(&repo, number).await })
}

pub fn rerun(service: &PrService, repo: Repo, head_sha: String) -> Reply<usize> {
    service.run(move |c| async move { c.rerun_failed_checks(&repo, &head_sha).await })
}

/// The exact head and options shown for a merge.
pub struct MergePlan {
    pub repo: Repo,
    pub number: u64,
    pub method: MergeMethod,
    pub sha: String,
    pub title: Option<String>,
    pub message: Option<String>,
    pub delete: Option<String>,
}

/// A failed branch deletion is reported separately from a failed merge.
pub fn merge(service: &PrService, plan: MergePlan) -> Reply<Option<Error>> {
    service.run(move |c| async move {
        c.merge_with_message(
            &plan.repo,
            plan.number,
            plan.method,
            &plan.sha,
            plan.title.as_deref(),
            plan.message.as_deref(),
        )
        .await?;
        Ok(match plan.delete {
            Some(branch) => c.delete_branch(&plan.repo, &branch, &plan.sha).await.err(),
            None => None,
        })
    })
}

pub fn delete_branch(service: &PrService, repo: Repo, branch: String, sha: String) -> Reply<()> {
    service.run(move |c| async move { c.delete_branch(&repo, &branch, &sha).await })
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

pub fn update_branch(service: &PrService, repo: Repo, number: u64, sha: String) -> Reply<()> {
    service.run(move |c| async move { c.update_branch(&repo, number, &sha).await })
}

pub fn reopen(service: &PrService, repo: Repo, number: u64) -> Reply<()> {
    service.run(move |c| async move { c.reopen(&repo, number).await })
}

pub fn draft(service: &PrService, id: String) -> Reply<()> {
    service.run(move |c| async move { c.convert_to_draft(&id).await })
}

pub fn enqueue(service: &PrService, id: String, sha: String) -> Reply<()> {
    service.run(move |c| async move { c.enqueue(&id, &sha).await })
}

pub fn set_auto_merge(service: &PrService, id: String, plan: Option<MergePlan>) -> Reply<()> {
    service.run(move |c| async move {
        c.set_auto_merge(
            &id,
            plan.as_ref().map(|p| AutoMerge {
                method: p.method,
                title: p.title.as_deref(),
                message: p.message.as_deref(),
                head_sha: &p.sha,
            }),
        )
        .await
    })
}

pub fn edit_choices(service: &PrService, repo: Repo) -> Reply<EditChoices> {
    service.run(move |c| async move { c.edit_choices(&repo).await })
}

pub fn edit_pr(service: &PrService, repo: Repo, number: u64, before: PrEdit, after: PrEdit) -> Reply<()> {
    service.run(move |c| async move { c.edit_pr(&repo, number, &before, &after).await })
}
