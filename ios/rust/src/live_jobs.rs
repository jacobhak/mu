use mu_base::events::JobKind;
use mu_front::live_jobs::{self, FoldDepth, LiveJobInput, LiveJobRow};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum LiveJobFoldDepth {
    Compact,
    Outline,
    Expanded,
}

impl From<LiveJobFoldDepth> for FoldDepth {
    fn from(value: LiveJobFoldDepth) -> Self {
        match value {
            LiveJobFoldDepth::Compact => Self::Compact,
            LiveJobFoldDepth::Outline => Self::Outline,
            LiveJobFoldDepth::Expanded => Self::Expanded,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct LiveJobEntry {
    pub name: String,
    pub is_subagent: bool,
    pub running: bool,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct LiveJobPlanRow {
    pub is_group: bool,
    pub is_subagent: bool,
    pub key: String,
    pub title: String,
    pub job_index: u32,
    pub group_key: Option<String>,
    pub open: bool,
}

#[uniffi::export]
pub fn live_jobs_group_key(is_subagent: bool) -> String {
    live_jobs::group_key(if is_subagent { JobKind::Subagent } else { JobKind::Bash }).into()
}

#[uniffi::export]
pub fn live_job_key(name: String) -> String {
    live_jobs::job_key(&name)
}

#[uniffi::export]
pub fn retain_live_job_folds(folds: HashMap<String, bool>, jobs: Vec<LiveJobEntry>) -> HashMap<String, bool> {
    let inputs: Vec<LiveJobInput> = jobs
        .into_iter()
        .map(|job| LiveJobInput {
            name: job.name,
            kind: if job.is_subagent { JobKind::Subagent } else { JobKind::Bash },
            running: job.running,
        })
        .collect();
    let mut folds = folds;
    live_jobs::retain_folds(&mut folds, &inputs);
    folds
}

#[uniffi::export]
pub fn plan_live_jobs(
    jobs: Vec<LiveJobEntry>,
    depth: LiveJobFoldDepth,
    folds: HashMap<String, bool>,
) -> Vec<LiveJobPlanRow> {
    let inputs: Vec<LiveJobInput> = jobs
        .into_iter()
        .map(|job| LiveJobInput {
            name: job.name,
            kind: if job.is_subagent { JobKind::Subagent } else { JobKind::Bash },
            running: job.running,
        })
        .collect();
    live_jobs::plan(&inputs, depth.into(), &folds)
        .into_iter()
        .map(|row| match row {
            LiveJobRow::Group { key, kind, title, open, .. } => LiveJobPlanRow {
                is_group: true,
                is_subagent: kind == JobKind::Subagent,
                key: key.into(),
                title,
                job_index: 0,
                group_key: None,
                open,
            },
            LiveJobRow::Job { index, key, kind, group_key, open } => LiveJobPlanRow {
                is_group: false,
                is_subagent: kind == JobKind::Subagent,
                key,
                title: String::new(),
                job_index: index as u32,
                group_key: group_key.map(str::to_owned),
                open,
            },
        })
        .collect()
}
