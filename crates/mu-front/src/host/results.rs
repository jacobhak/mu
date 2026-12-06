//! A launched worker's result, from the jobs view (`d` shows the diff, `a` applies it with a three-way merge). The host
//! names the result by the ref and base its snapshot carried, so a client cannot reach any other ref. The host side
//! answers in mu-tui's `host/results.rs`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const RESULT_DIFF: &str = "result_diff";
pub const RESULT_APPLY: &str = "result_apply";

/// The job's directory, and the ref and base of its result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultArgs {
    pub cwd: PathBuf,
    pub r#ref: String,
    pub base: String,
}

/// What `result_apply` did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    pub files: usize,
    pub conflicts: Vec<String>,
}
