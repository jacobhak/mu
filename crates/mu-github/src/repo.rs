//! A GitHub repository and its parsing from `git remote get-url` output.
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

const REMOTE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Repo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl Repo {
    pub fn github(owner: &str, name: &str) -> Self {
        Self { host: "github.com".into(), owner: owner.into(), name: name.into() }
    }

    /// `owner/name`.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn is_github_com(&self) -> bool {
        self.host == "github.com"
    }

    /// Whether `owner` and `name` are the same repository, ignoring case.
    pub fn same_as(&self, other: &Repo) -> bool {
        self.host == other.host
            && self.owner.eq_ignore_ascii_case(&other.owner)
            && self.name.eq_ignore_ascii_case(&other.name)
    }
}

impl From<&mu_base::prlink::GithubRepo> for Repo {
    fn from(r: &mu_base::prlink::GithubRepo) -> Self {
        Self { host: r.host.clone(), owner: r.owner.clone(), name: r.name.clone() }
    }
}

impl From<&Repo> for mu_base::prlink::GithubRepo {
    fn from(r: &Repo) -> Self {
        Self { host: r.host.clone(), owner: r.owner.clone(), name: r.name.clone() }
    }
}

impl std::fmt::Display for Repo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Parses a remote URL: `https://`, `http://`, `git://`, `ssh://` or scp-like `git@host:owner/name.git`.
/// `None` for local paths and anything that is not `owner/name` on a host.
pub fn parse_remote_url(url: &str) -> Option<Repo> {
    let url = url.trim();
    if url.is_empty() || url.contains('\\') {
        return None;
    }
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "https" | "http" | "git" | "ssh" | "git+ssh" | "ssh+git") {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (hostport.split(':').next()?, path)
    } else {
        // scp-like: `[user@]host:path`, never a path starting with `/`.
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        (host, path)
    };
    let path = path.split(['?', '#']).next()?.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() || host.len() < 3 || !host.contains('.') {
        return None;
    }
    let ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !ok(owner) || !ok(name) {
        return None;
    }
    Some(Repo { host: host.to_ascii_lowercase(), owner: owner.into(), name: name.into() })
}

/// The repository behind `origin` in `cwd`; `None` when there is no such remote or it is not a hosted repo.
pub async fn origin_repo(cwd: &Path) -> Option<Repo> {
    let out = tokio::time::timeout(REMOTE_TIMEOUT, mu_base::git::git(cwd, &["remote", "get-url", "origin"], None))
        .await
        .ok()?
        .ok()?;
    parse_remote_url(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gh(o: &str, n: &str) -> Option<Repo> {
        Some(Repo::github(o, n))
    }

    #[test]
    fn parses_common_forms() {
        for url in [
            "https://github.com/acme/widget.git",
            "https://github.com/acme/widget",
            "https://github.com/acme/widget/",
            "https://user:pw@github.com/acme/widget.git\n",
            "http://github.com/acme/widget.git",
            "git@github.com:acme/widget.git",
            "github.com:acme/widget",
            "ssh://git@github.com/acme/widget.git",
            "ssh://git@github.com:22/acme/widget.git",
            "git://github.com/acme/widget.git",
            "https://GitHub.com/acme/widget.git",
        ] {
            assert_eq!(parse_remote_url(url), gh("acme", "widget"), "{url}");
        }
    }

    #[test]
    fn keeps_dots_and_dashes_in_names() {
        assert_eq!(parse_remote_url("git@github.com:a-b/c.d-e_f.git"), gh("a-b", "c.d-e_f"));
        assert_eq!(parse_remote_url("https://github.com/o/r.github.io.git"), gh("o", "r.github.io"));
    }

    #[test]
    fn host_is_kept_for_other_servers() {
        let r = parse_remote_url("git@ghe.example.com:team/app.git").unwrap();
        assert_eq!(r.host, "ghe.example.com");
        assert!(!r.is_github_com());
    }

    #[test]
    fn rejects_non_remotes() {
        for url in [
            "",
            "/home/me/repo",
            "../repo",
            "file:///srv/git/repo.git",
            "C:\\work\\repo",
            "https://github.com/onlyowner",
            "https://github.com/a/b/c",
            "https://github.com/a b/c",
            "ftp://github.com/a/b",
            "localhost:a/b",
        ] {
            assert_eq!(parse_remote_url(url), None, "{url}");
        }
    }

    #[test]
    fn same_as_ignores_case() {
        assert!(Repo::github("Acme", "Widget").same_as(&Repo::github("acme", "widget")));
        assert!(!Repo::github("acme", "widget").same_as(&Repo::github("acme", "other")));
    }
}
