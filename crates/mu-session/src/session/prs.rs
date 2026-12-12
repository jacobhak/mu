//! The PRs a session is linked to, and its GitHub origin: a small file next to the session file
//! (`<session>.prs.json`), so a listing reads them without scanning the conversation. Only the process
//! that owns the session writes it, atomically; anyone may read it.
use mu_base::prlink::{GithubRepo, MAX_LINKS_PER_SESSION, PrLink, PrMeta, PrTarget};
use std::path::{Path, PathBuf};

/// Where the session's PR file lives. Not a `.jsonl` file, so session listings never take it for a session.
pub fn meta_path(session: &Path) -> PathBuf {
    session.with_extension("prs.json")
}

/// What the session records, or nothing when it records none (or the file is unreadable).
pub fn read(session: &Path) -> PrMeta {
    std::fs::read(meta_path(session)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn update(session: &Path, f: impl FnOnce(&mut PrMeta) -> bool) -> std::io::Result<bool> {
    let mut meta = read(session);
    if !f(&mut meta) {
        return Ok(false);
    }
    let bytes = serde_json::to_vec(&meta).map_err(std::io::Error::other)?;
    mu_common::fs::write_atomic_with(&meta_path(session), &bytes, 0o600)?;
    Ok(true)
}

/// Adds `link` unless the session already has that PR; past `MAX_LINKS_PER_SESSION` the oldest link goes. Whether it
/// was added.
pub fn add_link(session: &Path, link: PrLink) -> std::io::Result<bool> {
    update(session, |m| {
        if m.links.iter().any(|l| l.same_pr(&link)) {
            return false;
        }
        m.links.push(link);
        let over = m.links.len().saturating_sub(MAX_LINKS_PER_SESSION);
        m.links.drain(..over);
        true
    })
}

/// Removes the link to `target`. Whether there was one.
pub fn remove_link(session: &Path, target: &PrTarget) -> std::io::Result<bool> {
    let probe = target.link(mu_base::prlink::LinkSource::Tool, String::new());
    update(session, |m| {
        let before = m.links.len();
        m.links.retain(|l| !l.same_pr(&probe));
        m.links.len() != before
    })
}

/// Records the session's origin repository. Whether it changed.
pub fn set_repo(session: &Path, repo: Option<GithubRepo>) -> std::io::Result<bool> {
    update(session, |m| {
        if m.repo == repo {
            return false;
        }
        m.repo = repo;
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::file::SessionFile;
    use crate::session::list::{info, list_recent};
    use mu_base::message::Message;
    use mu_base::prlink::{LinkSource, parse_pr_target};
    use mu_testutil::home;

    fn link(s: &str, source: LinkSource) -> PrLink {
        parse_pr_target(s).unwrap().link(source, "2026-12-10T10:00:00.000Z".into())
    }

    #[test]
    fn links_round_trip_and_dedupe_by_pr() {
        home();
        let s = SessionFile::create(Path::new("/opt/prs"), None).unwrap();
        assert_eq!(read(&s.path), PrMeta::default());
        assert!(add_link(&s.path, link("acme/widget#1", LinkSource::Created)).unwrap());
        assert!(add_link(&s.path, link("acme/widget#2", LinkSource::Tool)).unwrap());
        assert!(!add_link(&s.path, link("Acme/Widget#1", LinkSource::Tool)).unwrap(), "same PR, other case and source");
        let m = read(&s.path);
        assert_eq!(m.links.iter().map(|l| l.number).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(m.links[0].source, LinkSource::Created);
        assert_eq!(m.links[0].url, "https://github.com/acme/widget/pull/1");

        let repo = GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "widget".into() };
        assert!(set_repo(&s.path, Some(repo.clone())).unwrap());
        assert!(!set_repo(&s.path, Some(repo.clone())).unwrap());
        assert_eq!(read(&s.path).repo, Some(repo));

        assert!(remove_link(&s.path, &parse_pr_target("acme/widget#1").unwrap()).unwrap());
        assert!(!remove_link(&s.path, &parse_pr_target("acme/widget#1").unwrap()).unwrap());
        assert_eq!(read(&s.path).links.len(), 1);
    }

    #[test]
    fn a_session_keeps_a_bounded_number_of_links_and_drops_the_oldest() {
        home();
        let s = SessionFile::create(Path::new("/opt/prs-cap"), None).unwrap();
        let extra = 5;
        for n in 1..=(MAX_LINKS_PER_SESSION + extra) {
            assert!(add_link(&s.path, link(&format!("acme/widget#{n}"), LinkSource::Tool)).unwrap());
        }
        let got = read(&s.path).links;
        assert_eq!(got.len(), MAX_LINKS_PER_SESSION);
        assert_eq!(got[0].number, extra as u64 + 1, "the oldest went");
        assert_eq!(got.last().unwrap().number, (MAX_LINKS_PER_SESSION + extra) as u64, "the newest stayed");
    }

    #[test]
    fn a_listing_reads_the_links_and_never_takes_the_file_for_a_session() {
        home();
        let cwd = Path::new("/opt/prs-list");
        let mut s = SessionFile::create(cwd, None).unwrap();
        s.message(&Message::user("hello"));
        add_link(&s.path, link("acme/widget#9", LinkSource::Created)).unwrap();
        let got = list_recent(cwd, Some(cwd), 10);
        assert_eq!(got.len(), 1, "the PR file is not a session");
        assert_eq!(got[0].prs.links.len(), 1);
        assert_eq!(info(&s.path).unwrap().prs.links[0].number, 9);
        // The conversation is not part of it.
        let loaded = crate::session::format::load(&s.path).unwrap();
        assert_eq!(loaded.messages.len(), 1);
    }

    #[test]
    fn a_torn_file_reads_as_no_links() {
        home();
        let s = SessionFile::create(Path::new("/opt/prs-torn"), None).unwrap();
        std::fs::write(meta_path(&s.path), b"{\"links\":[{\"host\"").unwrap();
        assert_eq!(read(&s.path), PrMeta::default());
    }
}
