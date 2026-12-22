use std::time::{Duration, SystemTime};

use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_front::host::work_inspection::{ChildArgs, ChildRole, ChildRow, ChildTranscript};
use serde_json::Value;

const CHILD: &str = "scan-cache";
const PRIMARY: &str = "scout · demo/primary";
const FALLBACK: &str = "scout · demo/fallback";

pub(super) fn seed(cwd: &str) -> (SubagentStatus, SubagentStatus, String) {
    let started = SystemTime::now() - Duration::from_secs(130);
    let child = SubagentStatus {
        name: CHILD.into(),
        agent: "scout".into(),
        tools: 1,
        last: "read Cache.swift".into(),
        state: SubagentState::Running,
        kind: JobKind::Subagent,
        cwd: cwd.into(),
        task: "Inspect the cache.".into(),
        started,
        ended: None,
        delivered: false,
        note: None,
        session: None,
        model: Some(PRIMARY.into()),
        ports: vec![],
        call: None,
        result_line: None,
    };
    let command = SubagentStatus {
        name: "compile-checks".into(),
        agent: "bash".into(),
        tools: 0,
        last: "All 72 checks passed.".into(),
        kind: JobKind::Bash,
        cwd: cwd.into(),
        task: "cargo test --locked".into(),
        state: SubagentState::Done,
        started,
        ended: Some(started + Duration::from_secs(95)),
        delivered: true,
        note: Some("exit 0".into()),
        session: None,
        model: None,
        ports: vec![],
        call: None,
        result_line: None,
    };
    let mut output = (1..=72).map(|i| format!("Check {i:03}: passed\n")).collect::<String>();
    output.push_str("All 72 checks passed.");
    (child, command, output)
}

#[derive(Default)]
pub(super) struct WorkInspection {
    read: bool,
}

impl WorkInspection {
    pub(super) fn call(&mut self, jobs: &mut [SubagentStatus], args: &Value) -> Result<Value, String> {
        let args: ChildArgs = serde_json::from_value(args.clone()).map_err(|_| "Expected a job name and start time")?;
        let child = jobs
            .iter_mut()
            .find(|job| {
                job.kind == JobKind::Subagent
                    && job.name == CHILD
                    && job.name == args.name
                    && ChildArgs::started_ms(job.started) == Some(args.started_ms)
            })
            .ok_or("This subagent is no longer listed")?;
        // Refresh advances the simulated failover, published as a Jobs event independently of the read reply.
        if self.read && child.state.is_active() {
            child.model = Some(FALLBACK.into());
            child.last = "Validated cache invalidation".into();
            child.state = SubagentState::Done;
            child.ended = Some(SystemTime::now());
        }
        self.read = true;
        let mut rows = vec![
            ChildRow { role: ChildRole::User, text: child.task.clone() },
            ChildRow { role: ChildRole::Tool, text: "read".into() },
            ChildRow { role: ChildRole::Assistant, text: "I found the cache invalidation path.".into() },
        ];
        if child.state == SubagentState::Done {
            rows.push(ChildRow {
                role: ChildRole::Assistant,
                text: "Cache invalidation verified after failover.".into(),
            });
        }
        serde_json::to_value(ChildTranscript { available: true, truncated: false, rows }).map_err(|e| e.to_string())
    }
}
