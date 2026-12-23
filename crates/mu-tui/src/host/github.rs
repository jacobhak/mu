//! GitHub for a client that holds no token: the host discovers it (`GH_TOKEN`, `GITHUB_TOKEN`, `gh auth token`)
//! and never sends it. A call reaches GitHub from this machine, as the desktop app's own panel does.
use super::local::Registry;
use super::pending;
use mu_front::host::github::{
    self, CheckLogArgs, DiffArgs, GITHUB_CHECK_LOG, GITHUB_PR, GITHUB_PR_DIFF, GITHUB_PR_SUMMARIES, GITHUB_PRS,
    GITHUB_STACK, GITHUB_STATUS, GITHUB_VIEWED, GITHUB_WRITE, NOT_SIGNED_IN, PrArgs, PrSummariesArgs, PrsArgs,
    StatusArgs, WriteArgs,
};
use mu_github::{Client, Token};
use std::path::Path;

pub(super) fn register(r: &mut Registry) {
    r.add(GITHUB_STATUS, |_, args| {
        pending(args, |a: StatusArgs| async move { Ok(status(a.cwd.as_deref().map(Path::new)).await) })
    });
    r.add(GITHUB_PRS, |_, args| pending(args, |a: PrsArgs| async move { github::prs(&client().await?, a).await }));
    r.add(GITHUB_PR, |_, args| pending(args, |a: PrArgs| async move { github::detail(&client().await?, a).await }));
    r.add(GITHUB_PR_SUMMARIES, |_, args| {
        pending(args, |a: PrSummariesArgs| async move {
            if a.links.is_empty() {
                return Ok(Vec::new());
            }
            github::summaries(&client().await?, a).await
        })
    });
    r.add(GITHUB_PR_DIFF, |_, args| {
        pending(args, |a: DiffArgs| async move { github::diff(&client().await?, a).await })
    });
    r.add(GITHUB_CHECK_LOG, |_, args| {
        pending(args, |a: CheckLogArgs| async move { github::check_log(&client().await?, a).await })
    });
    r.add(GITHUB_VIEWED, |_, args| pending(args, |a: PrArgs| async move { github::viewed(&client().await?, a).await }));
    r.add(GITHUB_STACK, |_, args| pending(args, |a: PrArgs| async move { github::stack(&client().await?, a).await }));
    r.add(GITHUB_WRITE, |_, args| {
        pending(args, |a: WriteArgs| async move {
            let a = a.validated()?;
            if !a.confirm {
                // The sentence needs no credential, so an unconfirmed call answers while signed out too.
                return Ok(github::WriteReply { done: false, summary: a.summary(), partial: false });
            }
            github::write(&client().await?, a).await
        })
    });
}

async fn client() -> Result<Client, String> {
    let token = Token::discover().await.ok_or(NOT_SIGNED_IN)?;
    Client::new(token).map_err(|e| e.to_string())
}

pub(super) async fn status(cwd: Option<&Path>) -> github::GithubStatus {
    github::status(Token::discover().await.is_some(), cwd).await
}
