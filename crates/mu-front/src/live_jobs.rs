//! Grouping and folding rules for active background commands and subagents, shared across front ends.
use mu_base::events::JobKind;
use std::collections::HashMap;

/// Fold key for the grouped active background commands row.
pub const BACKGROUND_JOBS_KEY: &str = "backgroundJobs";
/// Fold key for the grouped active subagents row.
pub const SUBAGENTS_KEY: &str = "subagents";
/// Prefix for individual live job fold keys, keeping them disjoint from group keys.
pub const JOB_KEY_PREFIX: &str = "live:";

/// Global transcript folding depth cycled by Ctrl+O.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FoldDepth {
    /// Groups collapsed, details collapsed (default).
    #[default]
    Compact,
    /// Work/Explore/Agent and live-job groups expanded; details still collapsed.
    Outline,
    /// Groups and details expanded.
    Expanded,
}

/// One active live job (command or subagent) fed into [`plan`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LiveJobInput {
    pub name: String,
    pub kind: JobKind,
    pub running: bool,
}

/// One visible row emitted for active live jobs after grouping and folding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LiveJobRow {
    Group { key: &'static str, kind: JobKind, title: String, running: usize, queued: usize, open: bool },
    Job { index: usize, key: String, kind: JobKind, group_key: Option<&'static str>, open: bool },
}

pub const fn group_key(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Bash => BACKGROUND_JOBS_KEY,
        JobKind::Subagent => SUBAGENTS_KEY,
    }
}

/// Disjoint fold key for an individual live job by name.
pub fn job_key(name: &str) -> String {
    format!("{JOB_KEY_PREFIX}{name}")
}

pub fn is_group_key(key: &str) -> bool {
    key == BACKGROUND_JOBS_KEY || key == SUBAGENTS_KEY
}

pub fn is_live_job_fold_key(key: &str) -> bool {
    is_group_key(key) || key.starts_with(JOB_KEY_PREFIX)
}

pub fn group_open(kind: JobKind, depth: FoldDepth, folds: &HashMap<String, bool>) -> bool {
    folds.get(group_key(kind)).copied().unwrap_or(depth != FoldDepth::Compact)
}

pub fn job_open(name: &str, depth: FoldDepth, folds: &HashMap<String, bool>) -> bool {
    folds.get(&job_key(name)).copied().unwrap_or(depth == FoldDepth::Expanded)
}

/// Drops explicit live-job fold overrides for jobs that are no longer active and groups with fewer than two jobs.
/// Non-live-job keys in `folds` are preserved untouched.
pub fn retain_folds(folds: &mut HashMap<String, bool>, jobs: &[LiveJobInput]) {
    let bash_count = jobs.iter().filter(|j| j.kind == JobKind::Bash).count();
    let subagent_count = jobs.len() - bash_count;
    folds.retain(|key, _| match key.as_str() {
        BACKGROUND_JOBS_KEY => bash_count >= 2,
        SUBAGENTS_KEY => subagent_count >= 2,
        other => match other.strip_prefix(JOB_KEY_PREFIX) {
            Some(name) => jobs.iter().any(|j| j.name == name),
            None => true,
        },
    });
}

fn group_title(label: &str, running: usize, queued: usize) -> String {
    let mut parts = Vec::with_capacity(3);
    parts.push(label.to_string());
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    if queued > 0 {
        parts.push(format!("{queued} queued"));
    }
    parts.join(" · ")
}

/// Plans visible live-job rows: background commands first, then subagents.
/// A solo job of either kind appears directly without a group wrapper; two or more collapse under a group header.
pub fn plan(jobs: &[LiveJobInput], depth: FoldDepth, folds: &HashMap<String, bool>) -> Vec<LiveJobRow> {
    let mut out = Vec::new();
    for (kind, label) in [(JobKind::Bash, "Background jobs"), (JobKind::Subagent, "Subagents")] {
        let indices: Vec<usize> = jobs.iter().enumerate().filter(|(_, j)| j.kind == kind).map(|(i, _)| i).collect();
        match indices.as_slice() {
            [] => {}
            &[index] => {
                let job = &jobs[index];
                let key = job_key(&job.name);
                let open = job_open(&job.name, depth, folds);
                out.push(LiveJobRow::Job { index, key, kind, group_key: None, open });
            }
            many => {
                let key = group_key(kind);
                let running = many.iter().filter(|&&i| jobs[i].running).count();
                let queued = many.len() - running;
                let open = group_open(kind, depth, folds);
                let title = group_title(label, running, queued);
                out.push(LiveJobRow::Group { key, kind, title, running, queued, open });
                if open {
                    for &index in many {
                        let job = &jobs[index];
                        let item_key = job_key(&job.name);
                        let open = job_open(&job.name, depth, folds);
                        out.push(LiveJobRow::Job { index, key: item_key, kind, group_key: Some(key), open });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(name: &str, kind: JobKind, running: bool) -> LiveJobInput {
        LiveJobInput { name: name.into(), kind, running }
    }

    #[test]
    fn solo_jobs_skip_group_wrapper_and_fold_individually() {
        let jobs = [job("bg_1", JobKind::Bash, true), job("Worker", JobKind::Subagent, false)];
        let folds = HashMap::new();
        assert_eq!(
            plan(&jobs, FoldDepth::Compact, &folds),
            vec![
                LiveJobRow::Job {
                    index: 0,
                    key: "live:bg_1".into(),
                    kind: JobKind::Bash,
                    group_key: None,
                    open: false
                },
                LiveJobRow::Job {
                    index: 1,
                    key: "live:Worker".into(),
                    kind: JobKind::Subagent,
                    group_key: None,
                    open: false,
                },
            ]
        );
        assert_eq!(
            plan(&jobs, FoldDepth::Expanded, &folds),
            vec![
                LiveJobRow::Job { index: 0, key: "live:bg_1".into(), kind: JobKind::Bash, group_key: None, open: true },
                LiveJobRow::Job {
                    index: 1,
                    key: "live:Worker".into(),
                    kind: JobKind::Subagent,
                    group_key: None,
                    open: true,
                },
            ]
        );
    }

    #[test]
    fn multiple_subagents_group_and_follow_depth_and_overrides() {
        let jobs = [
            job("Runner", JobKind::Subagent, true),
            job("Medical", JobKind::Subagent, false),
            job("Swarm", JobKind::Subagent, false),
        ];
        let mut folds = HashMap::new();
        assert_eq!(
            plan(&jobs, FoldDepth::Compact, &folds),
            vec![LiveJobRow::Group {
                key: SUBAGENTS_KEY,
                kind: JobKind::Subagent,
                title: "Subagents · 1 running · 2 queued".into(),
                running: 1,
                queued: 2,
                open: false,
            }]
        );

        let outline = plan(&jobs, FoldDepth::Outline, &folds);
        assert_eq!(outline.len(), 4);
        assert!(matches!(&outline[0], LiveJobRow::Group { key: SUBAGENTS_KEY, open: true, .. }));
        assert!(
            outline[1..]
                .iter()
                .all(|row| matches!(row, LiveJobRow::Job { group_key: Some(SUBAGENTS_KEY), open: false, .. }))
        );

        folds.insert(SUBAGENTS_KEY.into(), true);
        folds.insert(job_key("Runner"), true);
        let manual = plan(&jobs, FoldDepth::Compact, &folds);
        assert_eq!(manual.len(), 4);
        assert!(matches!(&manual[1], LiveJobRow::Job { key, open: true, .. } if key == "live:Runner"));
        assert!(matches!(&manual[2], LiveJobRow::Job { key, open: false, .. } if key == "live:Medical"));
    }

    #[test]
    fn job_named_like_group_key_does_not_collide_with_group_fold() {
        let jobs = [job("subagents", JobKind::Subagent, true), job("backgroundJobs", JobKind::Subagent, false)];
        let mut folds = HashMap::from([(SUBAGENTS_KEY.into(), true)]);
        let rows = plan(&jobs, FoldDepth::Compact, &folds);
        assert_eq!(rows.len(), 3);
        assert!(matches!(&rows[0], LiveJobRow::Group { key: SUBAGENTS_KEY, open: true, .. }));
        assert!(matches!(&rows[1], LiveJobRow::Job { key, open: false, .. } if key == "live:subagents"));

        folds.insert(job_key("subagents"), true);
        let rows = plan(&jobs, FoldDepth::Compact, &folds);
        assert!(matches!(&rows[1], LiveJobRow::Job { key, open: true, .. } if key == "live:subagents"));

        // Dropping to a solo job named "subagents" drops the group override without losing the job's own fold.
        retain_folds(&mut folds, &jobs[..1]);
        assert!(!folds.contains_key(SUBAGENTS_KEY));
        assert_eq!(folds.get(&job_key("subagents")), Some(&true));
    }

    #[test]
    fn retain_folds_preserves_non_job_keys_and_drops_finished_jobs_and_collapsed_groups() {
        let mut folds = HashMap::from([
            ("t:call-1".into(), true),
            (BACKGROUND_JOBS_KEY.into(), true),
            (SUBAGENTS_KEY.into(), true),
            (job_key("bg_1"), true),
            (job_key("Worker"), true),
            (job_key("Gone"), true),
        ]);
        let jobs = [
            job("bg_1", JobKind::Bash, true),
            job("Worker", JobKind::Subagent, true),
            job("Swarm", JobKind::Subagent, false),
        ];
        retain_folds(&mut folds, &jobs);
        assert_eq!(folds.get("t:call-1"), Some(&true));
        assert!(!folds.contains_key(BACKGROUND_JOBS_KEY));
        assert!(folds.contains_key(SUBAGENTS_KEY));
        assert!(folds.contains_key(&job_key("bg_1")));
        assert!(folds.contains_key(&job_key("Worker")));
        assert!(!folds.contains_key(&job_key("Gone")));
    }
}
