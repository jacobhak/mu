//! Turns the references in text (`#12`, `repo#12`, a PR URL, a commit) into links, for the ones that exist. Pure: what
//! is known about a reference comes from a `RefSource`, and a reference that is not (yet) known stays plain text.
use crate::style::Role;
use mu_github::{IssueState, PrState, RefKind as Parsed, Repo, UrlTarget, parse_references};
use std::ops::Range;
use std::path::PathBuf;

/// What a reference points at, with the state that gives it its glyph and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Pr(PrState),
    Issue(IssueState),
    Commit,
}

impl RefKind {
    pub fn role(self) -> Role {
        match self {
            Self::Pr(PrState::Open) | Self::Issue(IssueState::Open) => Role::Ok,
            Self::Pr(PrState::Draft) | Self::Issue(IssueState::NotPlanned) => Role::Faint,
            Self::Pr(PrState::Merged) | Self::Issue(IssueState::Completed) => Role::Merged,
            Self::Pr(PrState::Closed) => Role::Err,
            Self::Commit => Role::Link,
        }
    }

    pub fn glyph(self) -> char {
        match self {
            Self::Pr(PrState::Open) => '●',
            Self::Pr(PrState::Draft) => '◌',
            Self::Pr(PrState::Merged) => '◆',
            Self::Pr(PrState::Closed) => '✕',
            Self::Issue(IssueState::Open) => '○',
            Self::Issue(IssueState::Completed) => '✓',
            Self::Issue(IssueState::NotPlanned) => '⊘',
            Self::Commit => '◇',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefInfo {
    pub kind: RefKind,
    pub title: String,
    pub url: String,
}

/// What is known about one reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefState {
    /// Never asked for (the source may have just started asking).
    Unknown,
    Pending,
    Resolved(RefInfo),
    /// Asked for: there is no such PR, issue or commit.
    Missing,
}

/// A reference as a source knows it. Repos are lowercased, so spelling does not split the cache.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RefKey {
    /// A PR or an issue.
    Number { repo: Repo, n: u64 },
    /// A commit of the repository checked out in `dir`.
    Sha { dir: PathBuf, repo: Repo, sha: String },
}

fn lower(r: &Repo) -> Repo {
    Repo { host: r.host.to_ascii_lowercase(), owner: r.owner.to_ascii_lowercase(), name: r.name.to_ascii_lowercase() }
}

impl RefKey {
    pub fn number(repo: &Repo, n: u64) -> RefKey {
        RefKey::Number { repo: lower(repo), n }
    }

    pub fn sha(dir: PathBuf, repo: &Repo, sha: &str) -> RefKey {
        RefKey::Sha { dir, repo: lower(repo), sha: sha.to_ascii_lowercase() }
    }
}

/// What the linker needs to know about the session the text belongs to.
pub trait RefSource: Send + Sync {
    /// The session's repository (its origin remote).
    fn session_repo(&self) -> Option<Repo>;
    /// Repositories seen as session remotes: where `repo#12` may name something when the session's owner has no such repo.
    fn known_repos(&self) -> Vec<Repo>;
    /// The session's working directory, where commits are looked up.
    fn dir(&self) -> Option<PathBuf>;
    /// What is known of `key`; asking about an unknown key is how it gets resolved.
    fn lookup(&self, key: &RefKey) -> RefState;
}

/// A reference found in text that exists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefLink {
    /// Bytes of the text it covers.
    pub range: Range<usize>,
    pub info: RefInfo,
    /// Where it links to: the GitHub page, or the URL as written (a fragment is kept).
    pub link: String,
    /// What to show instead of the text (`#12` for a PR's URL); `None` keeps the text.
    pub display: Option<String>,
}

/// The references in `text` that resolved, in order. Code spans and existing links are the caller's to skip, as it
/// knows the markup; text of a fenced block or a markdown link is skipped here.
pub fn link_references(text: &str, src: &dyn RefSource) -> Vec<RefLink> {
    let spans = parse_references(text);
    if spans.is_empty() {
        return Vec::new();
    }
    let session = src.session_repo().filter(Repo::is_github_com);
    let dir = src.dir();
    let mut known: Option<Vec<Repo>> = None;
    let mut out = Vec::new();
    for s in spans {
        let written = &text[s.range.clone()];
        let found = match s.kind {
            Parsed::Number { repo: None, n } => {
                first_resolved(src, session.iter().map(|r| RefKey::number(r, n)).collect())
            }
            Parsed::Number { repo: Some(r), n } => {
                let keys = match (r.owner, &session) {
                    (Some(owner), _) => vec![RefKey::number(&Repo::github(&owner, &r.name), n)],
                    (None, session) => {
                        let known = known.get_or_insert_with(|| src.known_repos());
                        let mut cands: Vec<Repo> = Vec::new();
                        if let Some(sr) = session {
                            cands.push(Repo { name: r.name.clone(), ..sr.clone() });
                        }
                        for k in known.iter().filter(|k| k.is_github_com() && k.name.eq_ignore_ascii_case(&r.name)) {
                            if !cands.iter().any(|c| c.same_as(k)) {
                                cands.push(k.clone());
                            }
                        }
                        cands.iter().map(|c| RefKey::number(c, n)).collect()
                    }
                };
                first_resolved(src, keys)
            }
            Parsed::Url { owner, name, target } => {
                let repo = Repo::github(&owner, &name);
                let own = session.as_ref().is_some_and(|s| s.same_as(&repo));
                let (key, display) = match target {
                    UrlTarget::Pull(n) | UrlTarget::Issue(n) => {
                        let d = if own { format!("#{n}") } else { format!("{owner}/{name}#{n}") };
                        (Some(RefKey::number(&repo, n)), d)
                    }
                    UrlTarget::Commit(sha) => {
                        let d = sha.chars().take(7).collect::<String>();
                        (dir.clone().filter(|_| own).map(|d| RefKey::sha(d, &repo, &sha)), d)
                    }
                };
                first_resolved(src, key.into_iter().collect()).map(|mut f| {
                    f.1 = Some(display);
                    f.2 = written.to_string();
                    f
                })
            }
            Parsed::Sha(sha) => match (&session, &dir) {
                (Some(r), Some(d)) => first_resolved(src, vec![RefKey::sha(d.clone(), r, &sha)]),
                _ => None,
            },
        };
        if let Some((info, display, link)) = found {
            let link = if link.is_empty() { info.url.clone() } else { link };
            out.push(RefLink { range: s.range, info, link, display });
        }
    }
    out
}

type Found = (RefInfo, Option<String>, String);

/// The first key that resolves, trying the next only when the one before is known not to exist.
fn first_resolved(src: &dyn RefSource, keys: Vec<RefKey>) -> Option<Found> {
    for k in keys {
        match src.lookup(&k) {
            RefState::Resolved(info) => return Some((info, None, String::new())),
            RefState::Missing => continue,
            RefState::Pending | RefState::Unknown => return None,
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// A source answering from a table; asking about a key it lacks counts as a request.
    #[derive(Default)]
    pub struct Table {
        pub session: Option<Repo>,
        pub known: Vec<Repo>,
        pub dir: Option<PathBuf>,
        pub states: HashMap<RefKey, RefState>,
        pub asked: Mutex<Vec<RefKey>>,
    }

    impl RefSource for Table {
        fn session_repo(&self) -> Option<Repo> {
            self.session.clone()
        }
        fn known_repos(&self) -> Vec<Repo> {
            self.known.clone()
        }
        fn dir(&self) -> Option<PathBuf> {
            self.dir.clone()
        }
        fn lookup(&self, key: &RefKey) -> RefState {
            self.asked.lock().unwrap().push(key.clone());
            self.states.get(key).cloned().unwrap_or(RefState::Pending)
        }
    }

    pub fn pr(state: PrState, url: &str) -> RefState {
        RefState::Resolved(RefInfo { kind: RefKind::Pr(state), title: "t".into(), url: url.into() })
    }

    fn table() -> Table {
        let mut t = Table { session: Some(Repo::github("acme", "mu")), ..Table::default() };
        t.states.insert(
            RefKey::number(&Repo::github("acme", "mu"), 7),
            pr(PrState::Open, "https://github.com/acme/mu/pull/7"),
        );
        t
    }

    fn links(text: &str, t: &Table) -> Vec<(String, String)> {
        link_references(text, t).into_iter().map(|l| (text[l.range].to_string(), l.link)).collect()
    }

    #[test]
    fn a_bare_number_resolves_in_the_session_repo() {
        let t = table();
        assert_eq!(links("see #7 now", &t), [("#7".to_string(), "https://github.com/acme/mu/pull/7".to_string())]);
    }

    #[test]
    fn unresolved_and_missing_references_stay_plain() {
        let mut t = table();
        t.states.insert(RefKey::number(&Repo::github("acme", "mu"), 8), RefState::Missing);
        assert!(links("#8 and #9", &t).is_empty());
        // #9 was asked for: that is how it gets resolved.
        assert!(t.asked.lock().unwrap().contains(&RefKey::number(&Repo::github("acme", "mu"), 9)));
    }

    #[test]
    fn repo_number_tries_the_session_owner_then_the_known_repos() {
        let mut t = table();
        t.known = vec![Repo::github("other", "lib"), Repo::github("third", "lib")];
        let session_lib = RefKey::number(&Repo::github("acme", "lib"), 3);
        let other_lib = RefKey::number(&Repo::github("other", "lib"), 3);
        t.states.insert(session_lib.clone(), RefState::Missing);
        t.states.insert(other_lib, pr(PrState::Merged, "https://github.com/other/lib/pull/3"));
        assert_eq!(links("lib#3", &t)[0].1, "https://github.com/other/lib/pull/3");
        // The session owner's repo wins when it has the number.
        t.states.insert(session_lib, pr(PrState::Open, "https://github.com/acme/lib/pull/3"));
        assert_eq!(links("lib#3", &t)[0].1, "https://github.com/acme/lib/pull/3");
        // While the first candidate is pending, the later ones are not asked.
        let mut t2 = table();
        t2.known = vec![Repo::github("other", "lib")];
        assert!(links("lib#4", &t2).is_empty());
        assert_eq!(t2.asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn owner_repo_number_needs_no_session() {
        let mut t = Table::default();
        t.states.insert(
            RefKey::number(&Repo::github("Foo", "Bar"), 2),
            pr(PrState::Closed, "https://github.com/Foo/Bar/pull/2"),
        );
        assert_eq!(links("Foo/Bar#2", &t).len(), 1);
    }

    #[test]
    fn a_url_shows_short_and_keeps_what_was_written() {
        let t = table();
        let text = "https://github.com/acme/mu/pull/7#issuecomment-1 ok";
        let l = link_references(text, &t);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].display.as_deref(), Some("#7"));
        assert_eq!(l[0].link, "https://github.com/acme/mu/pull/7#issuecomment-1");
    }

    #[test]
    fn code_and_existing_markdown_links_are_not_referenced() {
        let t = table();
        assert!(links("`#7` and [#7](https://x.test) and\n```\n#7\n```\n", &t).is_empty());
    }

    #[test]
    fn a_commit_needs_the_session_dir_and_exists_only_when_resolved() {
        let mut t = table();
        let sha = "abcdef1234567";
        assert!(links(sha, &t).is_empty(), "no directory, no lookup");
        assert!(t.asked.lock().unwrap().is_empty());
        t.dir = Some(PathBuf::from("/w"));
        let key = RefKey::sha(PathBuf::from("/w"), &Repo::github("acme", "mu"), sha);
        assert!(links(sha, &t).is_empty());
        t.states.insert(
            key,
            RefState::Resolved(RefInfo {
                kind: RefKind::Commit,
                title: String::new(),
                url: format!("https://github.com/acme/mu/commit/{sha}"),
            }),
        );
        assert_eq!(links(sha, &t).len(), 1);
    }
}
