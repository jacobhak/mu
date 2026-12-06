//! The host files the UI edits: a plan under review, a memory file. The host answers only for a path it
//! handed out itself this session (see `crate::plans`).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const READ_FILE: &str = "read_file";
pub const WRITE_FILE: &str = "write_file";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadFile {
    pub path: PathBuf,
    /// A file that does not exist yet reads as empty (a memory file nothing was written to).
    #[serde(default)]
    pub missing_ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WriteFile {
    pub path: PathBuf,
    pub text: String,
}
