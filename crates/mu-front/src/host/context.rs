//! The directories context files may `@`-import from beyond the project and mu's own: the imports that
//! were refused, the trusted list, and granting or revoking a directory. Each change reloads the host's
//! context, so the next load of the files sees it.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// `dirs`, or `None` for the directories of every import refused now -> `Trusted` (pending).
pub const CONTEXT_TRUST: &str = "context_trust";
/// `dir` -> whether it was listed (pending).
pub const CONTEXT_UNTRUST: &str = "context_untrust";
/// -> the trusted directories, as stored.
pub const CONTEXT_LIST: &str = "context_list";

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
}
