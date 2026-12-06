//! What the review and files views of the desktop app read from the agent's machine: the working tree's changes
//! against the branch's base, and an outline of a directory.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const REVIEW_DIFF: &str = "review_diff";
pub const FILES_OUTLINE: &str = "files_outline";

/// The most files one answer carries, and the most lines of one file's diff.
pub const MAX_FILES: usize = 200;
pub const MAX_DIFF_LINES: usize = 4000;
/// The most lines of an outline.
pub const MAX_OUTLINE: usize = 400;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiffArgs {
    pub cwd: PathBuf,
}

/// The changes since the branch's base, or the uncommitted ones when the branch is the base.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Changes {
    /// What the changes are taken over: `Branch since main`, `Uncommitted changes`.
    pub scope: String,
    pub files: Vec<FileChange>,
    /// Files left out of `files` (past `MAX_FILES`).
    #[serde(default)]
    pub omitted: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub plus: usize,
    pub minus: usize,
    /// The file's unified diff, cut at `MAX_DIFF_LINES`.
    pub diff: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutlineArgs {
    pub cwd: PathBuf,
    /// How many levels under `cwd`.
    pub depth: usize,
}

/// One line of an outline: a folder or a file, `depth` levels under the root (0 is the root's own children).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutlineLine {
    pub name: String,
    pub depth: usize,
    pub dir: bool,
}
