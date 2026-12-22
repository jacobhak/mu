//! The directories context files may `@`-import from beyond the project and mu's own: the imports that
//! were refused, the trusted list, and granting or revoking a directory. Each change reloads the host's
//! context, so the next load of the files sees it.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// `dirs`, or `None` for the directories of every import refused now -> `Trusted` (pending).
pub const CONTEXT_TRUST: &str = "context_trust";
/// `dir` -> whether it was listed (pending).
pub const CONTEXT_UNTRUST: &str = "context_untrust";
/// -> the trusted directories, as stored.
pub const CONTEXT_LIST: &str = "context_list";
/// -> the profile's trusted directories and this project's refused imports.
pub const CONTEXT_STATUS: &str = "context_status";
/// `Change` -> () (pending, controlling attach only).
pub const CONTEXT_CHANGE: &str = "context_change";
pub const CONTEXT_WIRE: u32 = 46;

pub fn mutation(call: &str) -> bool {
    matches!(call, CONTEXT_TRUST | CONTEXT_UNTRUST | CONTEXT_CHANGE)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustStatus {
    pub trusted: Vec<PathBuf>,
    pub refused: Vec<RefusedImport>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Grant(PathBuf),
    Revoke(PathBuf),
}

impl Change {
    pub fn reviewed_dir<'a>(&'a self, status: &TrustStatus) -> Result<&'a Path, String> {
        match self {
            Self::Grant(dir) if status.refused.iter().any(|r| r.dir == *dir) => Ok(dir),
            Self::Revoke(dir) if status.trusted.contains(dir) => Ok(dir),
            _ => Err("That directory is no longer listed. Refresh Context Trust and try again.".into()),
        }
    }
}

/// An `@`-import that was skipped because its file lies outside the allowed directories.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedImport {
    /// The context file that asked for it.
    pub importer: PathBuf,
    /// The imported file, symlinks resolved.
    pub path: PathBuf,
    /// The directory trusting would allow: the file's parent.
    pub dir: PathBuf,
}

/// The outcome of a grant.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Trusted {
    /// The canonical directories now trusted.
    pub dirs: Vec<PathBuf>,
    /// Imports the reloaded context still refuses.
    pub refused: Vec<RefusedImport>,
}

/// The directories of `refused`, each once, in order.
pub fn dirs_of(refused: &[RefusedImport]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for r in refused {
        if !dirs.contains(&r.dir) {
            dirs.push(r.dir.clone());
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_are_listed_once() {
        let r = |p: &str, d: &str| RefusedImport { importer: "/a".into(), path: p.into(), dir: d.into() };
        let got = dirs_of(&[r("/x/a", "/x"), r("/y/b", "/y"), r("/x/c", "/x")]);
        assert_eq!(got, [PathBuf::from("/x"), PathBuf::from("/y")]);
    }

    #[test]
    fn context_changes_require_current_host_rows() {
        let status = TrustStatus {
            trusted: vec!["/approved".into()],
            refused: vec![RefusedImport {
                importer: "/project/AGENTS.md".into(),
                path: "/notes/style.md".into(),
                dir: "/notes".into(),
            }],
        };
        assert_eq!(Change::Grant("/notes".into()).reviewed_dir(&status), Ok(Path::new("/notes")));
        assert_eq!(Change::Revoke("/approved".into()).reviewed_dir(&status), Ok(Path::new("/approved")));
        assert!(Change::Grant("/".into()).reviewed_dir(&status).is_err());
        assert!(Change::Grant("/approved".into()).reviewed_dir(&status).is_err());
        assert!(Change::Revoke("/notes".into()).reviewed_dir(&status).is_err());
    }
}
