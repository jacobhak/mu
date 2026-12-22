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

pub const PARKED_PLANS: &str = "parked_plans";
pub const PARKED_PLAN: &str = "parked_plan";
pub const PARKED_PLANS_WIRE: u32 = 46;
pub const PLAN_TEXT_LIMIT: usize = 64 << 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedPlanRow {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub updated: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedPlanList {
    pub rows: Vec<ParkedPlanRow>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParkedPlanArgs {
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedPlanDetail {
    pub row: ParkedPlanRow,
    pub content: String,
    pub note: String,
    pub stale: bool,
    pub git: bool,
}
