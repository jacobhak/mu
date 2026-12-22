//! Optional programs and data on the host. A run acknowledges its start and pushes progress until it ends.

use mu_front::flow::dependencies::{guidance_text, plan_text, summary};
use mu_front::host::dependencies::{
    Action, DEPENDENCIES, DEPENDENCY_CANCEL, DEPENDENCY_PLAN, DEPENDENCY_RUN, DEPENDENCY_STEP, Dependency, Plan,
    PlanRequest, RunRequest, Source, State, Step,
};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[DEPENDENCIES, DEPENDENCY_PLAN, DEPENDENCY_RUN, DEPENDENCY_CANCEL];

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DependencyAction {
    Install,
    Update,
    Remove,
    Activate,
}

impl From<Action> for DependencyAction {
    fn from(action: Action) -> Self {
        match action {
            Action::Install => Self::Install,
            Action::Update => Self::Update,
            Action::Remove => Self::Remove,
            Action::Activate => Self::Activate,
        }
    }
}

impl From<DependencyAction> for Action {
    fn from(action: DependencyAction) -> Self {
        match action {
            DependencyAction::Install => Self::Install,
            DependencyAction::Update => Self::Update,
            DependencyAction::Remove => Self::Remove,
            DependencyAction::Activate => Self::Activate,
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct DependencyInfo {
    pub id: String,
    pub label: String,
    pub summary: String,
    pub purpose: String,
    pub path: Option<String>,
    pub detail: Option<String>,
    pub warning: bool,
    pub external: bool,
    pub actions: Vec<DependencyAction>,
    pub guidance: Vec<String>,
}

fn info(dep: Dependency) -> DependencyInfo {
    let summary = summary(&dep);
    DependencyInfo {
        id: dep.id,
        label: dep.label,
        purpose: dep.purpose,
        path: dep.path,
        detail: dep.detail.filter(|d| d != &summary),
        summary,
        warning: matches!(dep.state, State::Incompatible | State::Broken),
        external: dep.source == Source::External,
        actions: dep.actions.into_iter().map(DependencyAction::from).collect(),
        guidance: dep.guidance,
    }
}

#[derive(Clone, Debug, uniffi::Enum)]
pub enum DependencyPlan {
    Confirm { token: String, detail: String },
    Guidance { detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DependencyProgress {
    Output { line: String },
    Completed { summary: String },
    Failed { reason: String },
}

#[uniffi::export]
impl HostChannel {
    pub fn dependencies(&self) -> Result<Vec<DependencyInfo>, MobileError> {
        self.require_wire(37, "Dependencies")?;
        let deps: Vec<Dependency> = self.typed(DEPENDENCIES, &())?;
        Ok(deps.into_iter().map(info).collect())
    }

    pub fn dependency_plan(
        &self,
        id: String,
        label: String,
        action: DependencyAction,
    ) -> Result<DependencyPlan, MobileError> {
        let action = action.into();
        let plan: Plan = self.typed(DEPENDENCY_PLAN, &PlanRequest { id: id.clone(), action })?;
        if plan.id != id || plan.action != action {
            return Err(failed("The host answered with a plan for a different action"));
        }
        if plan.runnable {
            let detail = plan_text(&plan);
            Ok(DependencyPlan::Confirm { token: plan.plan, detail })
        } else {
            Ok(DependencyPlan::Guidance { detail: guidance_text(&label, &plan.facts.host, &plan.guidance) })
        }
    }

    /// Runs the exact confirmed plan on the channel that made it. Only the start is acknowledged here.
    pub fn dependency_run(&self, token: String) -> Result<(), MobileError> {
        self.typed(DEPENDENCY_RUN, &RunRequest { plan: token })
    }

    pub fn dependency_cancel(&self) -> Result<(), MobileError> {
        self.typed(DEPENDENCY_CANCEL, &())
    }

    /// No progress in this interval is not a failure; the host can be quiet while downloading.
    pub fn dependency_poll(&self, millis: u32) -> Result<Vec<DependencyProgress>, MobileError> {
        self.wait_pushed(millis)?
            .into_iter()
            .filter(|p| p.name == DEPENDENCY_STEP)
            .map(|p| {
                let step = serde_json::from_str(&p.data_json).map_err(|_| failed("Unexpected dependency step"))?;
                Ok(match step {
                    Step::Output(line) => DependencyProgress::Output { line },
                    Step::Done(Ok(summary)) => DependencyProgress::Completed { summary },
                    Step::Done(Err(reason)) => DependencyProgress::Failed { reason },
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;

    fn dependency(channel: &HostChannel, id: &str) -> DependencyInfo {
        channel.dependencies().unwrap().into_iter().find(|d| d.id == id).unwrap()
    }

    fn plan(channel: &HostChannel, id: &str, action: DependencyAction) -> (String, String) {
        let label = dependency(channel, id).label;
        match channel.dependency_plan(id.into(), label, action).unwrap() {
            DependencyPlan::Confirm { token, detail } => (token, detail),
            other => panic!("expected a runnable plan, got {other:?}"),
        }
    }

    fn run(channel: &HostChannel, token: String) {
        channel.dependency_run(token.clone()).unwrap();
        let mut steps = Vec::new();
        for _ in 0..4 {
            steps.extend(channel.dependency_poll(1_000).unwrap());
            if steps.iter().any(|s| matches!(s, DependencyProgress::Completed { .. })) {
                break;
            }
        }
        assert!(matches!(steps.as_slice(), [DependencyProgress::Output { .. }, DependencyProgress::Completed { .. }]));
        assert!(channel.dependency_run(token).unwrap_err().to_string().contains("unknown plan"));
    }

    #[test]
    fn dependency_check_plan_run_and_read_back_host_settings() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let channel = workspace.open_host_channel("sample".into()).unwrap();
        assert_eq!(dependency(&channel, "pi").actions, [DependencyAction::Install]);
        assert!(dependency(&channel, "omp").actions.contains(&DependencyAction::Update));
        let (update, _) = plan(&channel, "omp", DependencyAction::Update);
        run(&channel, update);
        assert_eq!(dependency(&channel, "omp").summary, "in use 2.0.0");

        let (old, _) = plan(&channel, "pi", DependencyAction::Install);
        let (install, detail) = plan(&channel, "pi", DependencyAction::Install);
        for fact in ["Host: Sample workspace", "Source:", "Pin:", "Destination:", "Verification:", "Size:"] {
            assert!(detail.contains(fact), "{detail}");
        }
        assert!(channel.dependency_run(old).unwrap_err().to_string().contains("unknown plan"));
        assert_eq!(dependency(&channel, "pi").summary, "not installed");
        run(&channel, install);
        assert!(dependency(&channel, "pi").summary.contains("not in use"));

        let (activate, detail) = plan(&channel, "pi", DependencyAction::Activate);
        assert!(detail.contains("Downloads nothing.") && detail.contains("gateway-pi"), "{detail}");
        run(&channel, activate);
        assert!(dependency(&channel, "pi").summary.starts_with("in use"));
        assert!(dependency(&channel, "omp").summary.contains("not in use"));

        channel.close();
        let channel = workspace.open_host_channel("sample".into()).unwrap();
        assert!(dependency(&channel, "pi").summary.starts_with("in use"));
        let (remove, _) = plan(&channel, "pi", DependencyAction::Remove);
        run(&channel, remove);
        assert_eq!(dependency(&channel, "pi").summary, "not installed");
    }

    #[test]
    fn external_guidance_never_offers_a_confirmable_plan() {
        let channel = MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap();
        let dep = dependency(&channel, "claude");
        assert!(dep.external);
        let plan = channel.dependency_plan(dep.id, dep.label, DependencyAction::Install).unwrap();
        assert!(matches!(plan, DependencyPlan::Guidance { detail }
            if detail.contains("never by mu") && detail.contains("Sample workspace")));
        assert_eq!(dependency(&channel, "claude").summary, "not installed");
        assert!(dependency(&channel, "mcp:docs").actions.is_empty());
        channel.dependency_cancel().unwrap();
    }
}
