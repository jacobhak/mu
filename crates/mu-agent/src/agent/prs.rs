//! The session's GitHub side: the origin repository, and the PRs it is linked to (a `gh pr create` its shell ran, or
//! the `pr_link` tool). Both are kept in the session's PR file (`mu_session::session::prs`) and in the status.
use super::*;
use mu_base::prlink::{GithubRepo, LinkSource, PrTarget, created_prs};
use mu_session::session::prs;
use std::cell::RefCell;

/// What the repository was last read for: a new directory or branch is read again, nothing else.
pub(super) type RepoKey = Option<(PathBuf, Option<String>)>;

/// Reads the `origin` repository when `cwd` or `branch` differ from what `key` says it was read for.
/// Whether the repository changed.
pub(super) async fn refresh_repo(
    repo: &RefCell<Option<GithubRepo>>,
    key: &RefCell<RepoKey>,
    cwd: &Path,
    branch: Option<&str>,
) -> bool {
    let want = Some((cwd.to_path_buf(), branch.map(String::from)));
    if *key.borrow() == want {
        return false;
    }
    let now = mu_github::origin_repo(cwd).await.map(|r| GithubRepo { host: r.host, owner: r.owner, name: r.name });
    *key.borrow_mut() = want;
    std::mem::replace(&mut *repo.borrow_mut(), now.clone()) != now
}

impl Agent {
    pub(super) fn github_enabled(&self) -> bool {
        self.ports.providers.cfg().mu.github.enabled
    }

    /// Reads the origin repository if the directory or branch changed, and records it with the links.
    pub(super) async fn refresh_github(&mut self) {
        if self.github_enabled() {
            let branch = self.costs.git.borrow().as_ref().and_then(|g| g.branch.clone());
            refresh_repo(&self.costs.repo, &self.costs.repo_key, &self.cwd, branch.as_deref()).await;
        }
        self.sync_pr_meta();
    }

    /// Writes the repository into the session's PR file and takes the links from it.
    pub(super) fn sync_pr_meta(&self) {
        let links = match self.session.as_ref().filter(|_| !self.tools.mirror) {
            Some(s) => {
                if self.github_enabled() {
                    let _ = prs::set_repo(&s.path, self.costs.repo.borrow().clone());
                }
                prs::read(&s.path).links
            }
            None => Vec::new(),
        };
        *self.costs.pr_links.borrow_mut() = links;
    }

    /// Links (or unlinks) a PR; the status goes out again when that changed something.
    pub(super) fn record_pr(&mut self, target: &PrTarget, source: LinkSource, unlink: bool) {
        let Some(s) = self.session.as_ref().filter(|_| !self.tools.mirror) else { return };
        let changed = if unlink {
            prs::remove_link(&s.path, target)
        } else {
            prs::add_link(&s.path, target.link(source, mu_common::time::iso_ms()))
        };
        match changed {
            Ok(true) => {
                self.sync_pr_meta();
                self.emit_status();
            }
            Ok(false) => {}
            Err(e) => self.notice(format!("could not record the PR link: {e}")),
        }
    }

    /// A finished bash call: a `gh pr create` links the PR it printed.
    pub(super) fn note_created_prs(&mut self, command: &str, output: &str) {
        if !self.github_enabled() {
            return;
        }
        for t in created_prs(command, output) {
            self.record_pr(&t, LinkSource::Created, false);
        }
    }

    /// The `pr_link` tool's result: its details name the PR.
    pub(super) fn apply_pr_link(&mut self, d: &Value) {
        let (Some(host), Some(owner), Some(name), Some(number)) =
            (d["host"].as_str(), d["owner"].as_str(), d["name"].as_str(), d["number"].as_u64())
        else {
            return;
        };
        let target = PrTarget { host: host.into(), owner: owner.into(), name: name.into(), number };
        self.record_pr(&target, LinkSource::Tool, d["unlink"].as_bool() == Some(true));
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::RunConfig;
    use crate::testing::{agent_in, assistant, drain, git_repo};
    use mu_base::config::Configs;
    use mu_base::events::{AgentEvent, StatusSnapshot};
    use mu_base::message::{Block, StopReason};
    use mu_base::prlink::LinkSource;
    use mu_session::session::prs;
    use mu_testutil::block_on_local as run;
    use serde_json::json;

    fn tool(id: &str, name: &str, arguments: serde_json::Value) -> Block {
        Block::ToolCall { id: id.into(), name: name.into(), arguments }
    }

    fn last_status(events: Vec<AgentEvent>) -> StatusSnapshot {
        events
            .into_iter()
            .rev()
            .find_map(|e| match e {
                AgentEvent::Status(s) => Some(s),
                _ => None,
            })
            .expect("a status event")
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let o = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    async fn refreshed(
        a: &mut crate::agent::Agent,
        rx: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>,
    ) -> StatusSnapshot {
        a.refresh_external().await;
        a.emit_status();
        last_status(drain(rx))
    }

    fn script(
        blocks: Vec<Block>,
    ) -> Vec<Result<mu_base::message::Message, mu_provider::provider::types::ProviderError>> {
        vec![Ok(assistant(blocks, StopReason::ToolUse)), Ok(assistant(vec![Block::text("done")], StopReason::Stop))]
    }

    #[test]
    fn a_gh_pr_create_in_bash_links_the_pr_once_and_the_status_says_so() {
        run(async {
            let dir = crate::testing::tmp_dir();
            let create =
                json!({"command": "gh() { echo https://github.com/acme/widget/pull/5; }; gh pr create --fill"});
            let blocks = vec![tool("c1", "bash", create.clone()), tool("c2", "bash", create)];
            let (mut a, mut rx) = agent_in(script(blocks), Configs::default(), RunConfig::default(), &dir);
            a.turn(Some("open a pr".to_string().into())).await;
            let path = a.session.as_ref().unwrap().path.clone();
            let links = prs::read(&path).links;
            assert_eq!(links.len(), 1, "two creates of the same PR are one link: {links:?}");
            assert_eq!((links[0].number, links[0].source), (5, LinkSource::Created));
            assert_eq!(links[0].url, "https://github.com/acme/widget/pull/5");
            let s = last_status(drain(&mut rx));
            assert_eq!(s.pr_links, links);
            assert_eq!(a.snapshot().pr_links, links);
        });
    }

    #[test]
    fn a_command_that_is_not_a_create_links_nothing() {
        run(async {
            let dir = crate::testing::tmp_dir();
            let view = json!({"command": "gh() { echo https://github.com/acme/widget/pull/5; }; gh pr view 5"});
            let (mut a, _rx) =
                agent_in(script(vec![tool("c1", "bash", view)]), Configs::default(), RunConfig::default(), &dir);
            a.turn(Some("look".to_string().into())).await;
            assert!(prs::read(&a.session.as_ref().unwrap().path).links.is_empty());
        });
    }

    #[test]
    fn the_pr_link_tool_links_and_unlinks() {
        run(async {
            let dir = crate::testing::tmp_dir();
            let blocks = vec![
                tool("l1", "pr_link", json!({"pr": "https://github.com/acme/widget/pull/7"})),
                tool("l2", "pr_link", json!({"pr": "acme/widget#8"})),
                tool("l3", "pr_link", json!({"pr": "acme/widget#7", "unlink": true})),
                tool("l4", "pr_link", json!({"pr": "nonsense"})),
            ];
            let (mut a, mut rx) = agent_in(script(blocks), Configs::default(), RunConfig::default(), &dir);
            assert!(a.tool_defs().iter().any(|d| d.name == "pr_link"));
            a.turn(Some("link".to_string().into())).await;
            let links = prs::read(&a.session.as_ref().unwrap().path).links;
            assert_eq!(links.iter().map(|l| (l.number, l.source)).collect::<Vec<_>>(), [(8, LinkSource::Tool)]);
            assert_eq!(last_status(drain(&mut rx)).pr_links, links);
            let r = crate::testing::results(&a);
            assert_eq!(r.iter().map(|(e, _)| *e).collect::<Vec<_>>(), [false, false, false, true], "{r:?}");
        });
    }

    #[test]
    fn the_github_switch_hides_the_tool_and_stops_linking() {
        run(async {
            let dir = crate::testing::tmp_dir();
            let mut cfg = Configs::default();
            cfg.mu.github.enabled = false;
            let create = json!({"command": "gh() { echo https://github.com/acme/widget/pull/5; }; gh pr create"});
            let (mut a, _rx) = agent_in(script(vec![tool("c1", "bash", create)]), cfg, RunConfig::default(), &dir);
            assert!(a.tool_defs().iter().all(|d| d.name != "pr_link"));
            a.turn(Some("open a pr".to_string().into())).await;
            assert!(prs::read(&a.session.as_ref().unwrap().path).links.is_empty());
        });
    }

    #[test]
    fn the_prompt_asks_for_drafts_only_when_the_config_says_so() {
        run(async {
            let dir = crate::testing::tmp_dir();
            let (a, _rx) = agent_in(vec![], Configs::default(), RunConfig::default(), &dir);
            assert!(!a.system().contains("as a draft"));
            let mut cfg = Configs::default();
            cfg.mu.github.draft = true;
            let (a, _rx) = agent_in(vec![], cfg, RunConfig::default(), &dir);
            assert!(a.system().contains("as a draft (`--draft`)"));
        });
    }

    #[test]
    fn the_origin_repo_is_read_at_start_and_again_only_when_the_branch_changes() {
        run(async {
            let repo = git_repo();
            git(&repo, &["remote", "add", "origin", "https://github.com/acme/widget.git"]);
            let reply = vec![Ok(assistant(vec![Block::text("ok")], StopReason::Stop))];
            let (mut a, mut rx) = agent_in(reply, Configs::default(), RunConfig::default(), &repo);
            let got = refreshed(&mut a, &mut rx).await.repo.expect("origin is on GitHub");
            assert_eq!((got.host.as_str(), got.owner.as_str(), got.name.as_str()), ("github.com", "acme", "widget"));

            git(&repo, &["remote", "set-url", "origin", "https://github.com/acme/other.git"]);
            assert_eq!(refreshed(&mut a, &mut rx).await.repo.unwrap().name, "widget", "same branch: not read again");

            git(&repo, &["checkout", "-q", "-b", "feature"]);
            assert_eq!(refreshed(&mut a, &mut rx).await.repo.unwrap().name, "other", "a new branch reads it again");

            // The session file keeps it for listings.
            a.turn(Some("hi".to_string().into())).await;
            let meta = prs::read(&a.session.as_ref().unwrap().path);
            assert_eq!(meta.repo.map(|r| r.name), Some("other".to_string()));
        });
    }
}
