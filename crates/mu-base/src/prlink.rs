//! Pull requests a session is linked to: the persisted record, what detects a `gh pr create` in a bash result, and
//! what parses the target of the `pr_link` tool. Pure; the session layer stores it and the front ends read it.

use serde::{Deserialize, Serialize};

/// A repository on a GitHub host. Same JSON shape as `mu_github::Repo`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GithubRepo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

/// How a link came about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LinkSource {
    /// Seen in the output of a `gh pr create` the session ran.
    Created,
    /// Recorded by the agent's `pr_link` tool.
    Tool,
}

/// The most PRs a session keeps linked: past it, the oldest link goes when a new one comes.
pub const MAX_LINKS_PER_SESSION: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrLink {
    pub host: String,
    pub owner: String,
    pub name: String,
    pub number: u64,
    pub url: String,
    pub source: LinkSource,
    /// ISO 8601, milliseconds.
    pub linked_at: String,
}

impl PrLink {
    /// What two links share when they name the same PR (GitHub names are case-insensitive).
    pub fn same_pr(&self, other: &PrLink) -> bool {
        self.number == other.number
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.name.eq_ignore_ascii_case(&other.name)
    }
}

/// What a session records about GitHub: its origin repository and its linked PRs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrMeta {
    #[serde(default)]
    pub repo: Option<GithubRepo>,
    #[serde(default)]
    pub links: Vec<PrLink>,
}

/// A PR named by a URL or `owner/repo#n`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrTarget {
    pub host: String,
    pub owner: String,
    pub name: String,
    pub number: u64,
}

impl PrTarget {
    pub fn url(&self) -> String {
        format!("https://{}/{}/{}/pull/{}", self.host, self.owner, self.name, self.number)
    }

    pub fn link(&self, source: LinkSource, linked_at: String) -> PrLink {
        PrLink {
            host: self.host.clone(),
            owner: self.owner.clone(),
            name: self.name.clone(),
            number: self.number,
            url: self.url(),
            source,
            linked_at,
        }
    }
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `https://host/owner/repo/pull/N` (a trailing path, query or fragment is ignored).
pub fn parse_pr_url(url: &str) -> Option<PrTarget> {
    let rest = url.strip_prefix("https://")?;
    let mut parts = rest.split('/');
    let host = parts
        .next()
        .filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.')))?;
    let (owner, name) = (parts.next().filter(|s| name_ok(s))?, parts.next().filter(|s| name_ok(s))?);
    if parts.next()? != "pull" {
        return None;
    }
    let digits: String = parts.next()?.chars().take_while(char::is_ascii_digit).collect();
    let number = digits.parse().ok().filter(|n| *n > 0)?;
    Some(PrTarget { host: host.to_ascii_lowercase(), owner: owner.into(), name: name.into(), number })
}

/// A PR URL, or `owner/repo#N` (on `github.com`).
pub fn parse_pr_target(s: &str) -> Option<PrTarget> {
    let s = s.trim();
    if let Some(t) = parse_pr_url(s) {
        return Some(t);
    }
    let (slug, n) = s.split_once('#')?;
    let (owner, name) = slug.split_once('/')?;
    if !name_ok(owner) || !name_ok(name) {
        return None;
    }
    let number = n.parse().ok().filter(|n| *n > 0)?;
    Some(PrTarget { host: "github.com".into(), owner: owner.into(), name: name.into(), number })
}

/// Whether `command` runs `gh pr create` (also behind `&&`, `;`, a pipe or a subshell).
pub fn is_pr_create(command: &str) -> bool {
    let spaced: String =
        command.chars().map(|c| if matches!(c, ';' | '&' | '|' | '(' | ')' | '`') { ' ' } else { c }).collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    words.windows(3).any(|w| w[0] == "gh" && w[1] == "pr" && w[2] == "create")
}

/// The PRs a finished bash call created: its URLs, when the command was `gh pr create`.
pub fn created_prs(command: &str, output: &str) -> Vec<PrTarget> {
    if !is_pr_create(command) {
        return Vec::new();
    }
    let mut out: Vec<PrTarget> = Vec::new();
    for (i, _) in output.match_indices("https://") {
        let word: String = output[i..]
            .chars()
            .take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '<' | '>' | ')' | ']'))
            .collect();
        if let Some(t) = parse_pr_url(&word)
            && !out.contains(&t)
        {
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/widget/pull/42";

    #[test]
    fn a_gh_pr_create_with_a_url_in_its_output_is_a_created_pr() {
        let out = format!("Creating pull request for feat into main in acme/widget\n\n{URL}\n");
        let got = created_prs("gh pr create --title t --body b", &out);
        assert_eq!(
            got,
            [PrTarget { host: "github.com".into(), owner: "acme".into(), name: "widget".into(), number: 42 }]
        );
        assert_eq!(got[0].url(), URL);
        for cmd in ["git push && gh pr create -f", "cd x; gh pr create", "(gh pr create)", "echo hi | gh pr create"] {
            assert_eq!(created_prs(cmd, &out).len(), 1, "{cmd}");
        }
    }

    #[test]
    fn other_commands_and_other_urls_create_nothing() {
        let out = format!("{URL}\n");
        for cmd in ["gh pr view 42", "gh pr list", "echo gh pr create-not", "gh issue create", "cat notes"] {
            assert!(created_prs(cmd, &out).is_empty(), "{cmd}");
        }
        for out in [
            "",
            "no url",
            "https://github.com/acme/widget/issues/3",
            "https://github.com/acme/widget/pull/",
            "https://github.com/acme/widget/pull/0",
        ] {
            assert!(created_prs("gh pr create", out).is_empty(), "{out}");
        }
    }

    #[test]
    fn urls_are_found_once_through_punctuation_and_a_ghe_host() {
        let out = format!("see ({URL}) and {URL}/files, https://ghe.example.com/o/r/pull/7.\n");
        let got = created_prs("gh pr create", &out);
        assert_eq!(
            got.iter().map(PrTarget::url).collect::<Vec<_>>(),
            [URL.to_string(), "https://ghe.example.com/o/r/pull/7".to_string()]
        );
    }

    #[test]
    fn a_target_is_a_url_or_owner_repo_number() {
        let want = PrTarget { host: "github.com".into(), owner: "acme".into(), name: "widget".into(), number: 42 };
        assert_eq!(parse_pr_target(URL), Some(want.clone()));
        assert_eq!(parse_pr_target(" acme/widget#42 "), Some(want));
        for bad in ["", "#42", "widget#42", "acme/widget#x", "acme/widget#0", "http://github.com/a/b/pull/1", "a b/c#1"]
        {
            assert_eq!(parse_pr_target(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_same_pr_ignores_case() {
        let a = parse_pr_target("Acme/Widget#1").unwrap().link(LinkSource::Tool, String::new());
        let b = parse_pr_target("acme/widget#1").unwrap().link(LinkSource::Created, String::new());
        assert!(a.same_pr(&b));
        assert!(!a.same_pr(&parse_pr_target("acme/widget#2").unwrap().link(LinkSource::Tool, String::new())));
    }
}
